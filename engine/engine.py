"""Open Transcribe engine — faster-whisper sidecar.

Protocol: one JSON object per line on stdin (request), one JSON object per line
on stdout (response/event). Logs go to stderr only.

Requests:
  {"id": "...", "cmd": "ping"}
  {"id": "...", "cmd": "load",    "model_path": str, "device": "auto"|"cuda"|"cpu",
                                   "compute_type": "auto"|"float16"|"float32"|"int8"}
  {"id": "...", "cmd": "unload"}
  {"id": "...", "cmd": "transcribe", "audio_path": str, "language": str|null,
                                     "hotwords": [str], "vad_filter": bool,
                                     "initial_prompt": str|null, "beam_size": int,
                                     "task": "transcribe"|"translate"}
  {"id": "...", "cmd": "transcribe_pcm16", "pcm_base64": str, "sample_rate": int,
                                     "task": "transcribe"|"translate", ...}
  {"id": "...", "cmd": "translate_text", "text": str, "target_lang": str,
                                       "source_lang": str|None}
  {"id": "...", "cmd": "shutdown"}

  audio_path supports: wav, mp3, ogg, flac, m4a (audio) and
  mp4, mkv, avi, mov, webm, flv, wmv, m4v, mpg (video → auto-extract audio via ffmpeg).

Events (stdout):
  {"id": "...", "event": "pong", "version": str}
  {"id": "...", "event": "loaded", "device": str, "compute_type": str, "backend": str}
  {"id": "...", "event": "result", "text": str, "language": str, "language_probability": float,
                                   "segments": [{start,end,text}], "audio_duration": float,
                                   "process_ms": int, "rtf": float}
  {"id": "...", "event": "translated", "text": str, "source": str, "source_lang": str, "target_lang": str}
  {"id": "...", "event": "error", "message": str}
  {"id": "...", "event": "shutdown_ok"}
"""

import base64
import json
import os
import queue
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import wave


VIDEO_EXTENSIONS = {".mp4", ".mkv", ".avi", ".mov", ".webm", ".flv", ".wmv", ".m4v", ".mpg", ".mpeg", ".ts", ".mts"}

# Always-injected punctuation sample (same as the reference app). Whisper
# imitates the prompt's style, so without a sample the transcript comes out
# lowercase with no dots. Replaced by the user's own initial_prompt when set.
DEFAULT_PROMPT_SAMPLE = "Привет. Здравствуйте! Hello, how are you?"


def parse_temperature(value):
    """Accept a float, a list, or a comma-separated string of temperatures
    (a fallback ladder). Returns None when unset so the caller can fall back
    to the faster-whisper stock ladder."""
    if value is None or value == "":
        return None
    if isinstance(value, str):
        parts = [p.strip() for p in value.split(",") if p.strip()]
        if not parts:
            return None
        try:
            return [float(p) for p in parts]
        except ValueError:
            return None
    return value


def is_video_file(path):
    return os.path.splitext(path)[1].lower() in VIDEO_EXTENSIONS


from translate import translate_text


def _find_ffmpeg():
    """Locate ffmpeg binary: check PATH, then common bundled locations."""
    ff = shutil.which("ffmpeg")
    if ff:
        return ff
    along = os.path.join(os.path.dirname(os.path.abspath(__file__)), "ffmpeg.exe")
    if os.path.isfile(along):
        return along
    if getattr(sys, "frozen", False):
        base = os.path.dirname(sys.executable)
        for sub in ("", "engine", "engine/_internal"):
            candidate = os.path.join(base, sub, "ffmpeg.exe")
            if os.path.isfile(candidate):
                return candidate
    return None


def log(*args):
    print("[OpenTranscribe-engine]", *args, file=sys.stderr, flush=True)


def _program_root():
    """Directory that *contains* the engine folder.

    Bundled (PyInstaller onedir):  <root>\engine\OpenTranscribe-engine\OpenTranscribe-engine.exe
                                   -> <root>
    Dev (python engine.py):        <root>\engine\engine.py
                                   -> <root>\engine
    """
    if getattr(sys, "frozen", False):
        return os.path.dirname(os.path.dirname(os.path.abspath(sys.executable)))
    return os.path.dirname(os.path.abspath(__file__))


def cuda_dir():
    """CUDA addon dir, shared with the Rust side: <root>\engine\cuda."""
    if getattr(sys, "frozen", False):
        return os.path.join(_program_root(), "engine", "cuda")
    return os.path.join(_program_root(), "cuda")


def ensure_cuda_dll_directory():
    """Make Windows resolve cuBLAS/NVRTC from engine\cuda\ (auto-downloaded
    at first run). Must run before ctranslate2 is imported.
    ctranslate2 loads the CUDA DLLs by name (LoadLibrary) which honours PATH,
    so prepend the addon dir to PATH; add_dll_directory additionally helps for
    dependency-style loads.
    """
    cdir = cuda_dir()
    if os.path.isdir(cdir):
        os.environ["PATH"] = cdir + os.pathsep + os.environ.get("PATH", "")
        try:
            os.add_dll_directory(cdir)
        except Exception as e:
            log("add_dll_directory failed:", e)
        log("cuda addon dir added:", cdir)
        return True
    log("cuda addon dir not found, cpu-only:", cdir)
    return False


CUDA_DLLS = ("cublas64_12.dll", "cublasLt64_12.dll", "nvrtc64_120_0.dll", "nvrtc-builtins64_129.dll")


def cuda_addon_ready():
    cdir = cuda_dir()
    return all(os.path.isfile(os.path.join(cdir, d)) for d in CUDA_DLLS)


def build_initial_prompt(hotwords, initial_prompt, hotword_limit=100, hotword_weight=1):
    """Compose the initial prompt exactly like the reference app:
    - a punctuation sample is ALWAYS present (whisper imitates its style —
      otherwise the transcript comes out lowercase with no dots);
    - hot words go in as a Glossary block, repetition `hotword_weight` times
      each (whisper has no numeric weights — repetition biases emphasis).
    """
    final_ip = initial_prompt if initial_prompt and initial_prompt.strip() else DEFAULT_PROMPT_SAMPLE
    if hotwords:
        words = [w.strip() for w in hotwords[:hotword_limit] if w.strip()]
        if words:
            glossary = ", ".join(w for w in words for _ in range(max(1, hotword_weight)))
            return "Glossary: {}. {}".format(glossary, final_ip)
    return final_ip


class Engine:
    def __init__(self):
        self.model = None
        self.model_path = None
        self.device = None
        self.compute_type = None
        self.lock = threading.Lock()
        self._emit = lambda obj: None

    def resolve_device(self, device):
        if device == "cuda" and not cuda_addon_ready():
            raise RuntimeError(
                "CUDA components are not installed (engine\\cuda is empty). "
                "Restart the app to download them, or switch Device to Auto/CPU."
            )
        if device == "auto":
            if cuda_addon_ready():
                try:
                    import ctranslate2
                    if ctranslate2.get_cuda_device_count() > 0:
                        return "cuda"
                except Exception as e:
                    log("cuda check failed:", e)
            else:
                log("cuda addon missing -> cpu")
            return "cpu"
        return device

    def resolve_compute_type(self, device, compute_type):
        if compute_type == "auto":
            return "float16" if device == "cuda" else "float32"
        return compute_type

    def load(self, model_path, device, compute_type):
        from faster_whisper import WhisperModel
        device = self.resolve_device(device)
        compute_type = self.resolve_compute_type(device, compute_type)
        log("loading model", model_path, "device=", device, "compute_type=", compute_type)
        t0 = time.time()

        # Pre-download model with progress reporting if it's a HF id (not a local path).
        if not os.path.isdir(model_path):
            self._download_model(model_path)

        model = WhisperModel(model_path, device=device, compute_type=compute_type)
        with self.lock:
            self.model = model
            self.model_path = model_path
            self.device = device
            self.compute_type = compute_type
        log("model loaded in", round(time.time() - t0, 2), "s")
        return {"device": device, "compute_type": compute_type,
                "backend": "cuda" if device == "cuda" else "cpu"}

    def _download_model(self, model_id, cancel_file=None):
        """Download model via huggingface_hub, emitting progress events.
        If `cancel_file` is given, aborts as soon as the file appears
        (Bolton's Cancel button)."""
        from huggingface_hub import snapshot_download
        from tqdm import tqdm as _base_tqdm

        last_pct = [-1]
        engine_self = self

        class _ProgressBar(_base_tqdm):
            def display(self, *args, **kwargs):
                if cancel_file and os.path.exists(cancel_file):
                    raise RuntimeError("Cancelled")
                super().display(*args, **kwargs)
                total = self.total or 0
                if total > 0:
                    pct = int(self.n * 100 / total)
                    if pct != last_pct[0] and pct % 5 == 0:
                        last_pct[0] = pct
                        engine_self._emit({
                            "event": "model_progress",
                            "percent": pct,
                            "downloaded": self.n,
                            "total": total,
                        })

        try:
            log("downloading model", model_id)
            snapshot_download(model_id, local_files_only=False, tqdm_class=_ProgressBar)
            log("download complete:", model_id)
        except RuntimeError as e:
            if str(e) == "Cancelled":
                log("download cancelled")
            raise
        except Exception as e:
            log("download failed:", e)
            raise

    def unload(self):
        with self.lock:
            self.model = None
            self.model_path = None
            self.device = None
            self.compute_type = None
        # Drop the CTranslate2 model NOW (refcount) instead of waiting for the
        # next allocation — otherwise VRAM stays occupied after "Clear VRAM".
        import gc
        gc.collect()
        return {}

    def _build_initial_prompt(self, hotwords, initial_prompt, hotword_limit=100, hotword_weight=1):
        return build_initial_prompt(hotwords, initial_prompt, hotword_limit, hotword_weight)

    def _transcribe(self, audio, language, hotwords, vad_filter, initial_prompt, beam_size, task="transcribe",
                    condition_on_previous_text=True, repetition_penalty=1.0, no_speech_threshold=0.6,
                    log_prob_threshold=-1.0, compression_ratio_threshold=2.4, temperature=None,
                    suppress_silence_hallucinations=False,
                    vad_min_silence_ms=500, hotword_limit=100, hotword_weight=1):
        with self.lock:
            model = self.model
        if model is None:
            raise RuntimeError("model is not loaded")
        t0 = time.time()
        temperature = parse_temperature(temperature)
        if temperature is None:
            temperature = [0.0, 0.2, 0.4, 0.6, 0.8, 1.0]
        vad_params = {"min_silence_duration_ms": int(vad_min_silence_ms)} if vad_filter and vad_min_silence_ms else None
        segments_iter, info = model.transcribe(
            audio,
            language=language or None,
            vad_filter=vad_filter,
            vad_parameters=vad_params,
            initial_prompt=self._build_initial_prompt(hotwords, initial_prompt, hotword_limit, hotword_weight),
            beam_size=beam_size,
            condition_on_previous_text=condition_on_previous_text,
            repetition_penalty=repetition_penalty,
            no_speech_threshold=no_speech_threshold,
            log_prob_threshold=log_prob_threshold,
            compression_ratio_threshold=compression_ratio_threshold,
            temperature=temperature,
            word_timestamps=bool(suppress_silence_hallucinations),
            hallucination_silence_threshold=2.0 if suppress_silence_hallucinations else None,
            task=task,
        )
        segments = []
        text_parts = []
        for seg in segments_iter:
            segments.append({"start": round(seg.start, 3), "end": round(seg.end, 3), "text": seg.text.strip()})
            text_parts.append(seg.text.strip())
        process_ms = int((time.time() - t0) * 1000)
        text = " ".join(p for p in text_parts if p).strip()
        audio_duration = getattr(info, "duration", 0.0) or 0.0
        rtf = round(process_ms / 1000.0 / audio_duration, 3) if audio_duration > 0 else 0.0
        return {
            "text": text,
            "language": info.language,
            "language_probability": round(float(info.language_probability), 4),
            "segments": segments,
            "audio_duration": audio_duration,
            "process_ms": process_ms,
            "rtf": rtf,
        }

    def _video_to_audio(self, video_path):
        """Extract audio from video using ffmpeg. Returns path to temp WAV file."""
        ffmpeg = _find_ffmpeg()
        if not ffmpeg:
            raise RuntimeError(
                "ffmpeg not found. Install ffmpeg or add it to PATH.\n"
                "Video transcription requires ffmpeg to extract audio."
            )
        video_dir = os.path.dirname(os.path.abspath(video_path))
        video_name = os.path.splitext(os.path.basename(video_path))[0]
        temp_wav = os.path.join(video_dir, f".OpenTranscribe_temp_{video_name}_{os.getpid()}.wav")
        log(f"extracting audio from video: {video_path} -> {temp_wav}")
        t0 = time.time()
        cmd = [
            ffmpeg, "-y", "-i", video_path,
            "-vn",               # no video
            "-acodec", "pcm_s16le",  # 16-bit PCM
            "-ar", "16000",      # 16 kHz (whisper native rate)
            "-ac", "1",          # mono
            temp_wav,
        ]
        result = subprocess.run(cmd, capture_output=True, text=True, timeout=3600)
        if result.returncode != 0:
            if os.path.exists(temp_wav):
                os.remove(temp_wav)
            raise RuntimeError(f"ffmpeg failed: {result.stderr[-500:] if result.stderr else 'unknown error'}")
        log(f"ffmpeg done in {round(time.time() - t0, 1)}s")
        return temp_wav

    def transcribe_file(self, audio_path, task="transcribe", **kw):
        if is_video_file(audio_path):
            temp_wav = self._video_to_audio(audio_path)
            try:
                return self._transcribe(temp_wav, task=task, **kw)
            finally:
                try:
                    os.remove(temp_wav)
                except OSError:
                    pass
        return self._transcribe(audio_path, task=task, **kw)

    def transcribe_pcm16(self, pcm_base64, sample_rate, task="transcribe", **kw):
        pcm = base64.b64decode(pcm_base64)
        import tempfile
        fd, path = tempfile.mkstemp(suffix=".wav")
        os.close(fd)
        try:
            with wave.open(path, "wb") as w:
                w.setnchannels(1)
                w.setsampwidth(2)
                w.setframerate(sample_rate)
                w.writeframes(pcm)
            return self._transcribe(path, task=task, **kw)
        finally:
            try:
                os.remove(path)
            except OSError:
                pass


def main():
    # Standalone file-transcription modes. They run inside the bundled engine
    # (no external Python on the user's PC), reusing the exact same scripts.
    if "--transcribe-file" in sys.argv:
        sys.argv.remove("--transcribe-file")
        import transcribe_file
        transcribe_file.main()
        return
    if "--transcribe-groq" in sys.argv:
        sys.argv.remove("--transcribe-groq")
        import transcribe_groq
        transcribe_groq.main()
        return
    if "--transcribe-gigaam" in sys.argv:
        sys.argv.remove("--transcribe-gigaam")
        import transcribe_gigaam
        transcribe_gigaam.main()
        return
    if "--diarize-whisper" in sys.argv:
        sys.argv.remove("--diarize-whisper")
        import diarize_whisper
        diarize_whisper.main()
        return
    if "--diarize-gigaam" in sys.argv:
        sys.argv.remove("--diarize-gigaam")
        import diarize_gigaam
        diarize_gigaam.main()
        return

    ensure_cuda_dll_directory()
    engine = Engine()
    stdin = sys.stdin.buffer
    stdout = sys.stdout.buffer

    def emit(obj):
        stdout.write(json.dumps(obj, ensure_ascii=False).encode("utf-8") + b"\n")
        stdout.flush()

    engine._emit = emit
    log("engine ready, pid", os.getpid(), "cuda_addon_ready=", cuda_addon_ready())

    # Single-threaded on purpose: CUDA initialization (cuBLAS/cuDNN) hangs when
    # done from a background thread on Windows, so all heavy work runs here in
    # the main thread. Requests are processed sequentially.
    for raw in stdin:
        line = raw.decode("utf-8", errors="replace").strip()
        if not line:
            continue
        try:
            req = json.loads(line)
        except json.JSONDecodeError as e:
            emit({"id": None, "event": "error", "message": "bad json: " + str(e)})
            continue
        rid = req.get("id")
        cmd = req.get("cmd")
        try:
            if cmd == "ping":
                emit({"id": rid, "event": "pong", "version": "1.0.0"})
            elif cmd == "load":
                res = engine.load(req["model_path"], req.get("device", "auto"), req.get("compute_type", "auto"))
                emit({"id": rid, "event": "loaded", **res})
            elif cmd == "unload":
                engine.unload()
                emit({"id": rid, "event": "unloaded"})
            elif cmd == "download_model":
                # Download only (no load) so standalone file transcription can
                # fetch a model WITH progress instead of silently stalling.
                # Accepts a HF repo id or a local dir; local dir = no-op.
                model_path = req.get("model_path", "")
                cancel_file = req.get("cancel_file") or ""
                if os.path.isdir(model_path):
                    emit({"id": rid, "event": "downloaded", "already": True})
                else:
                    try:
                        engine._download_model(model_path, cancel_file)
                        emit({"id": rid, "event": "downloaded", "already": False})
                    except Exception as e:
                        emit({"id": rid, "event": "error", "message": str(e)})
            elif cmd == "transcribe":
                res = engine.transcribe_file(
                    req["audio_path"],
                    language=req.get("language"),
                    hotwords=req.get("hotwords", []),
                    vad_filter=req.get("vad_filter", True),
                    vad_min_silence_ms=req.get("vad_min_silence_ms"),
                    hotword_limit=req.get("hotword_limit", 100),
                    hotword_weight=req.get("hotword_weight", 1),
                    initial_prompt=req.get("initial_prompt"),
                    beam_size=req.get("beam_size", 5),
                    condition_on_previous_text=req.get("condition_on_previous_text", True),
                    repetition_penalty=req.get("repetition_penalty", 1.0),
                    no_speech_threshold=req.get("no_speech_threshold", 0.6),
                    log_prob_threshold=req.get("log_prob_threshold", -1.0),
                    compression_ratio_threshold=req.get("compression_ratio_threshold", 2.4),
                    temperature=req.get("temperature"),
                    suppress_silence_hallucinations=req.get("suppress_silence_hallucinations", False),
                    task=req.get("task", "transcribe"),
                )
                emit({"id": rid, "event": "result", **res})
            elif cmd == "transcribe_pcm16":
                res = engine.transcribe_pcm16(
                    req["pcm_base64"],
                    sample_rate=req.get("sample_rate", 16000),
                    language=req.get("language"),
                    hotwords=req.get("hotwords", []),
                    vad_filter=req.get("vad_filter", True),
                    vad_min_silence_ms=req.get("vad_min_silence_ms"),
                    hotword_limit=req.get("hotword_limit", 100),
                    hotword_weight=req.get("hotword_weight", 1),
                    initial_prompt=req.get("initial_prompt"),
                    beam_size=req.get("beam_size", 5),
                    condition_on_previous_text=req.get("condition_on_previous_text", True),
                    repetition_penalty=req.get("repetition_penalty", 1.0),
                    no_speech_threshold=req.get("no_speech_threshold", 0.6),
                    log_prob_threshold=req.get("log_prob_threshold", -1.0),
                    compression_ratio_threshold=req.get("compression_ratio_threshold", 2.4),
                    temperature=req.get("temperature"),
                    suppress_silence_hallucinations=req.get("suppress_silence_hallucinations", False),
                    task=req.get("task", "transcribe"),
                )
                emit({"id": rid, "event": "result", **res})
            elif cmd == "translate_text":
                source = req.get("text", "")
                target = req.get("target_lang", "en")
                source_lang = req.get("source_lang")
                try:
                    translated = translate_text(source, target, source_lang)
                    emit({"id": rid, "event": "translated", "text": translated, "source": source,
                          "source_lang": source_lang or "", "target_lang": target})
                except Exception as e:
                    log("translate_text error:", repr(e))
                    emit({"id": rid, "event": "error", "message": f"Ошибка перевода: {e}"})
            elif cmd == "shutdown":
                emit({"id": rid, "event": "shutdown_ok"})
                break
            else:
                emit({"id": rid, "event": "error", "message": "unknown command: " + str(cmd)})
        except Exception as e:
            log("error processing", cmd, ":", repr(e))
            emit({"id": rid, "event": "error", "message": f"{type(e).__name__}: {e}"})

    log("engine exiting")
    sys.exit(0)


if __name__ == "__main__":
    main()
