"""Standalone file transcription script — runs as a separate process.

Emits JSON-line events to stdout:
  {"event": "progress", "phase": "loading_model"}
  {"event": "progress", "phase": "transcribing", "percent": 0, "elapsed_s": 0, "eta_s": 0, "duration_s": 0}
  {"event": "progress", "phase": "transcribing", "percent": 12.3, "elapsed_s": 83, "eta_s": 592, "duration_s": 3900}
  {"event": "done", "output": "/path/to/output.txt", "chars": 123, "language": "ru"}
  {"event": "error", "message": "..."}

Cancellation: if --signal-file path exists, stop and exit.
"""
import argparse
import json
import os
import shutil
import subprocess
import sys
import threading
import time

# Force UTF-8 stdout: under the app (pip==pipe) Python may default to cp1251 on
# a Russian Windows, and Rust reads UTF-8. A done line with a Cyrillic output
# path in cp1251 would otherwise be undecodable and the event lost.
try:
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
except Exception:
    pass

from subtitles import SUBTITLE_FORMATS, render as render_subtitles
from translate import translate_text

VIDEO_EXTENSIONS = {".mp4", ".mkv", ".avi", ".mov", ".webm", ".flv", ".wmv", ".m4v", ".mpg", ".mpeg", ".ts", ".mts"}

CUDA_DLLS = ("cublas64_12.dll", "cublasLt64_12.dll", "nvrtc64_120_0.dll", "nvrtc-builtins64_129.dll")


def cuda_dir():
    if getattr(sys, "frozen", False):
        base = os.path.dirname(os.path.dirname(os.path.abspath(sys.executable)))
        return os.path.join(base, "engine", "cuda")
    return os.path.join(os.path.dirname(os.path.abspath(__file__)), "cuda")


def cuda_addon_ready():
    cdir = cuda_dir()
    return all(os.path.isfile(os.path.join(cdir, d)) for d in CUDA_DLLS)


def ensure_cuda_dll_directory():
    cdir = cuda_dir()
    if os.path.isdir(cdir):
        os.environ["PATH"] = cdir + os.pathsep + os.environ.get("PATH", "")
        try:
            os.add_dll_directory(cdir)
        except Exception:
            pass

ensure_cuda_dll_directory()

_stdout_lock = threading.Lock()


def emit(obj):
    line = json.dumps(obj, ensure_ascii=False) + "\n"
    with _stdout_lock:
        sys.stdout.write(line)
        sys.stdout.flush()


def start_heartbeat(make_obj):
    """Emit `make_obj()` every second until stopped — gives the UI a live,
    changing indicator (elapsed time etc.) during long silent phases."""
    import threading

    stop = threading.Event()

    def run():
        while not stop.wait(1.0):
            try:
                emit(make_obj())
            except Exception:
                pass

    threading.Thread(target=run, daemon=True).start()
    return stop

def is_cancelled(signal_file):
    return signal_file and os.path.exists(signal_file)

def find_ffmpeg():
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

def get_audio_duration(audio_path):
    """Get duration in seconds via ffprobe. Returns 0.0 on failure."""
    ffprobe = shutil.which("ffprobe")
    if not ffprobe:
        return 0.0
    try:
        result = subprocess.run(
            [ffprobe, "-v", "quiet", "-show_entries", "format=duration",
             "-of", "csv=p=0", audio_path],
            capture_output=True, text=True, timeout=30
        )
        return float(result.stdout.strip()) if result.stdout.strip() else 0.0
    except Exception:
        return 0.0

def video_to_audio(video_path, signal_file=None):
    ffmpeg = find_ffmpeg()
    if not ffmpeg:
        raise RuntimeError("ffmpeg not found. Install ffmpeg or add to PATH.")
    if is_cancelled(signal_file):
        raise RuntimeError("Cancelled")
    video_dir = os.path.dirname(os.path.abspath(video_path))
    video_name = os.path.splitext(os.path.basename(video_path))[0]
    temp_wav = os.path.join(video_dir, f".OpenTranscribe_temp_{video_name}_{os.getpid()}.wav")
    cmd = [
        ffmpeg, "-y", "-i", video_path,
        "-vn", "-acodec", "pcm_s16le", "-ar", "16000", "-ac", "1",
        temp_wav,
    ]
    result = subprocess.run(cmd, capture_output=True, text=True, timeout=3600)
    if result.returncode != 0:
        if os.path.exists(temp_wav):
            os.remove(temp_wav)
        raise RuntimeError(f"ffmpeg failed: {result.stderr[-500:] if result.stderr else 'unknown'}")
    return temp_wav

# Always-injected punctuation sample (same as the reference app). Whisper
# imitates the prompt's style, so without a sample the transcript comes out
# lowercase with no dots. Replaced by --initial-prompt when set.
DEFAULT_PROMPT_SAMPLE = "Привет. Здравствуйте! Hello, how are you?"

def build_initial_prompt(hotwords, initial_prompt, hotword_limit=100, hotword_weight=1):
    """Compose the initial prompt exactly like the reference app: a punctuation
    sample is ALWAYS present, hot words go in as a Glossary block (repeated
    `hotword_weight` times each — repetition biases the model's emphasis)."""
    final_ip = initial_prompt if initial_prompt and initial_prompt.strip() else DEFAULT_PROMPT_SAMPLE
    if hotwords:
        words = [w.strip() for w in hotwords[:hotword_limit] if w.strip()]
        if words:
            glossary = ", ".join(w for w in words for _ in range(max(1, hotword_weight)))
            return "Glossary: {}. {}".format(glossary, final_ip)
    return final_ip


def parse_temperature(value):
    """Comma-separated fallback ladder (stock faster-whisper) or a single value."""
    if value is None or value == "":
        return [0.0, 0.2, 0.4, 0.6, 0.8, 1.0]
    if isinstance(value, str):
        parts = [p.strip() for p in value.split(",") if p.strip()]
        if parts:
            try:
                return [float(p) for p in parts]
            except ValueError:
                pass
    return [0.0, 0.2, 0.4, 0.6, 0.8, 1.0]


def output_stem(custom, audio):
    """Custom name from the file row, or the source stem when it is empty.

    Only our own result extensions are removed. `splitext()` here would also
    eat a dot inside the name («… (hitmos.fm)» → «… (hitmos»), which already
    happened once in the Rust resolver.
    """
    fallback = os.path.splitext(os.path.basename(audio))[0]
    value = (custom or "").strip()
    if not value:
        return fallback
    value = os.path.basename(value.replace("\\", "/"))
    low = value.lower()
    for ext in (".txt", ".md", ".srt", ".vtt"):
        if low.endswith(ext):
            value = value[:-len(ext)]
            break
    value = value.strip().strip(".")
    value = "".join("_" if c in '<>:"/\\|?*' else c for c in value).strip()
    return value or fallback


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--model", required=True)
    parser.add_argument("--model-path", required=True)
    parser.add_argument("--audio", required=True)
    parser.add_argument("--output-dir", required=True)
    parser.add_argument("--output-name", default="")
    parser.add_argument("--claimed-name", default="0")
    parser.add_argument("--format", default="txt", choices=["txt", "md", *SUBTITLE_FORMATS])
    parser.add_argument("--device", default="auto")
    parser.add_argument("--compute-type", default="auto")
    parser.add_argument("--language", default="")
    parser.add_argument("--hotwords", default="")
    parser.add_argument("--initial-prompt", default="")
    parser.add_argument("--signal-file", default="")
    parser.add_argument("--task", default="transcribe", choices=["transcribe", "translate"])
    parser.add_argument("--repetition-penalty", type=float, default=1.0)
    parser.add_argument("--no-speech-threshold", type=float, default=0.6)
    parser.add_argument("--log-prob-threshold", type=float, default=-1.0)
    parser.add_argument("--compression-ratio-threshold", type=float, default=2.4)
    parser.add_argument("--temperature", default=None)
    parser.add_argument("--condition-on-previous-text", default="1", choices=["0", "1"])
    parser.add_argument("--translate", default="0", choices=["0", "1"])
    parser.add_argument("--translate-to", default="")
    parser.add_argument("--keep-original", default="0", choices=["0", "1"])
    parser.add_argument("--keep-temp-wav", default="0", choices=["0", "1"])
    parser.add_argument("--suppress-silence-hallucinations", default="1", choices=["0", "1"])
    # OpenAI `verbose_json` with timestamp_granularities[]=word asks for real
    # word timings. Default stays off so ordinary transcription is unchanged.
    parser.add_argument("--word-timestamps", default="0", choices=["0", "1"])
    parser.add_argument("--vad-enabled", default="1", choices=["0", "1"])
    parser.add_argument("--vad-min-silence-ms", type=int, default=500)
    parser.add_argument("--hotword-limit", type=int, default=100)
    parser.add_argument("--hotword-weight", type=int, default=1)
    args = parser.parse_args()

    signal_file = args.signal_file or None
    file_t0 = time.time()
    try:
        if is_cancelled(signal_file):
            emit({"event": "error", "message": "Cancelled before start"})
            sys.exit(1)

        emit({"event": "progress", "phase": "loading_model", "model": args.model, "elapsed_s": 0})

        device = args.device
        compute_type = args.compute_type
        # Without the CUDA addon, ctranslate2 still sees the GPU driver and
        # reports a CUDA device, then fails loading cublas64_12.dll. Only
        # attempt CUDA when all required addon DLLs are actually present.
        if device == "auto":
            if cuda_addon_ready():
                try:
                    import ctranslate2
                    if ctranslate2.get_cuda_device_count() > 0:
                        device = "cuda"
                    else:
                        device = "cpu"
                except Exception:
                    device = "cpu"
            else:
                device = "cpu"
        elif device == "cuda" and not cuda_addon_ready():
            raise RuntimeError(
                "CUDA components are not installed (engine\\cuda). Switch Device to Auto/CPU "
                "or install the CUDA addon in Settings."
            )
        if compute_type == "auto":
            compute_type = "float16" if device == "cuda" else "float32"

        if is_cancelled(signal_file):
            emit({"event": "error", "message": "Cancelled during model load"})
            sys.exit(1)

        # Heartbeat while the model loads so the user sees live elapsed time
        # (loading a fresh non-turbo model can take 20-40 s).
        load_t0 = time.time()
        load_stop = start_heartbeat(lambda: {
            "event": "progress", "phase": "loading_model",
            "elapsed_s": round(time.time() - load_t0, 1),
            "model": args.model, "device": device, "compute": compute_type,
        })
        from faster_whisper import WhisperModel
        model = WhisperModel(args.model_path, device=device, compute_type=compute_type)
        load_stop.set()
        emit({"event": "progress", "phase": "loading_model", "model": args.model,
              "device": device, "compute": compute_type, "elapsed_s": round(time.time() - load_t0, 1), "done": 1})

        if is_cancelled(signal_file):
            emit({"event": "error", "message": "Cancelled after model load"})
            sys.exit(1)

        audio_path = args.audio
        temp_wav = None
        ext = os.path.splitext(audio_path)[1].lower()
        if ext in VIDEO_EXTENSIONS:
            emit({"event": "progress", "phase": "converting", "elapsed_s": 0})
            conv_t0 = time.time()
            conv_stop = start_heartbeat(lambda: {
                "event": "progress", "phase": "converting",
                "elapsed_s": round(time.time() - conv_t0, 1),
            })
            temp_wav = video_to_audio(audio_path, signal_file)
            conv_stop.set()
            emit({"event": "progress", "phase": "converting", "elapsed_s": round(time.time() - conv_t0, 1), "done": 1})
            audio_path = temp_wav

        duration_s = get_audio_duration(audio_path)

        emit({"event": "progress", "phase": "transcribing", "percent": 0, "elapsed_s": 0,
              "eta_s": 0, "duration_s": duration_s})

        hotwords = [w.strip() for w in args.hotwords.split(",") if w.strip()] if args.hotwords else []
        lang = args.language or None
        ip = build_initial_prompt(hotwords, args.initial_prompt, args.hotword_limit, args.hotword_weight)

        segments_iter, info = model.transcribe(
            audio_path,
            language=lang,
            vad_filter=args.vad_enabled == "1",
            vad_parameters={"min_silence_duration_ms": int(args.vad_min_silence_ms)} if args.vad_enabled == "1" else None,
            initial_prompt=ip,
            beam_size=5,
            condition_on_previous_text=args.condition_on_previous_text == "1",
            repetition_penalty=args.repetition_penalty,
            no_speech_threshold=args.no_speech_threshold,
            log_prob_threshold=args.log_prob_threshold,
            compression_ratio_threshold=args.compression_ratio_threshold,
            temperature=parse_temperature(args.temperature),
            word_timestamps=(
                args.suppress_silence_hallucinations == "1" or args.word_timestamps == "1"
            ),
            hallucination_silence_threshold=2.0 if args.suppress_silence_hallucinations == "1" else None,
            task=args.task,
        )

        text_parts = []
        sub_segments = []
        sub_words = []
        last_emit_time = time.time()
        last_position_s = 0.0
        # Heartbeat across the WHOLE transcribing phase: the first segment can
        # take 20-40+ s on big models while ctranslate2 decodes, and without a
        # heartbeat the UI would sit on a static "Распознавание…". Also lets
        # Cancellation abort even mid-segment (the decode itself can't be
        # interrupted, so we hard-exit).
        t0 = time.time()
        trans_pct = [0.0]
        trans_stop = threading.Event()

        def _transcribe_heartbeat():
            while not trans_stop.wait(1.0):
                if is_cancelled(signal_file):
                    emit({"event": "error", "message": "Cancelled during transcription"})
                    os._exit(1)
                emit({"event": "progress", "phase": "transcribing",
                      "percent": trans_pct[0], "elapsed_s": round(time.time() - t0, 1),
                      "eta_s": 0, "duration_s": round(duration_s, 1),
                      "position_s": round(last_position_s, 1)})

        threading.Thread(target=_transcribe_heartbeat, daemon=True).start()

        for seg in segments_iter:
            if is_cancelled(signal_file):
                emit({"event": "error", "message": "Cancelled during transcription"})
                sys.exit(1)
            text_parts.append(seg.text.strip())
            sub_segments.append({"start": seg.start, "end": seg.end, "text": seg.text.strip()})
            for word in getattr(seg, "words", None) or ():
                w_start = getattr(word, "start", None)
                w_end = getattr(word, "end", None)
                w_text = str(getattr(word, "word", "") or "").strip()
                if w_text and w_start is not None and w_end is not None:
                    sub_words.append({"word": w_text, "start": w_start, "end": w_end})
            last_position_s = seg.end

            now = time.time()
            if now - last_emit_time >= 1.0:
                elapsed = now - t0
                percent = min(100.0, (last_position_s / duration_s * 100)) if duration_s > 0 else 0
                eta = max(0.0, (elapsed / percent * (100 - percent))) if percent > 0 else 0
                trans_pct[0] = percent
                emit({"event": "progress", "phase": "transcribing",
                      "percent": round(percent, 1), "elapsed_s": round(elapsed, 1),
                      "eta_s": round(eta, 1), "duration_s": round(duration_s, 1),
                      "position_s": round(last_position_s, 1)})
                last_emit_time = now

        trans_stop.set()

        asr_sec = round(time.time() - t0, 1)
        translate_sec = 0.0

        text = " ".join(p for p in text_parts if p).strip()
        language = info.language
        source_text = text

        # Optional whole-text translation (Google endpoint, needs internet).
        translated = False
        if args.translate == "1" and args.translate_to and text:
            tr_t0 = time.time()
            emit({"event": "progress", "phase": "translating", "elapsed_s": 0})
            tr_stop = start_heartbeat(lambda: {
                "event": "progress", "phase": "translating",
                "elapsed_s": round(time.time() - tr_t0, 1),
            })
            try:
                translated_text = translate_text(text, args.translate_to, language)
                translated_text = (translated_text or "").strip()
                if translated_text:
                    text = translated_text
                    translated = True
            except Exception as ex:
                pass  # fall back to the original text
            tr_stop.set()
            translate_sec = round(time.time() - tr_t0, 1)

        # Subtitles need per-cue translation: translating the whole text and
        # reusing source timings would put translated words at the wrong time.
        subtitle = args.format in SUBTITLE_FORMATS
        source_segments = [dict(s) for s in sub_segments]
        out_segments = sub_segments
        if subtitle and translated:
            out_segments = []
            for cue in sub_segments:
                item = dict(cue)
                try:
                    done = translate_text(item["text"], args.translate_to, language)
                    if done and done.strip():
                        item["text"] = done.strip()
                except Exception:
                    pass  # keep the original cue text
                out_segments.append(item)

        chars = len(text)
        stem = output_stem(args.output_name, args.audio)
        ext_out = args.format if subtitle else ("md" if args.format == "md" else "txt")
        os.makedirs(args.output_dir, exist_ok=True)

        def dedup_path(base_name):
            path = os.path.join(args.output_dir, base_name)
            # The UI already created this exact empty placeholder and claimed
            # the name. Deduplicating again would write into `_2` and leave the
            # placeholder empty.
            if args.claimed_name == "1" or not os.path.exists(path):
                return path
            counter = 2
            name, ext = os.path.splitext(base_name)
            while os.path.exists(os.path.join(args.output_dir, f"{name}_{counter}{ext}")):
                counter += 1
            return os.path.join(args.output_dir, f"{name}_{counter}{ext}")

        def write_text_file(path, content):
            with open(path, "w", encoding="utf-8") as f:
                f.write(content)
            return path

        content_plain = (
            render_subtitles(out_segments, args.format) if subtitle
            else (f"# {stem}\n\n{text}" if ext_out == "md" else text)
        )

        if translated:
            # Primary result: the translated file.
            primary = dedup_path(f"translated_{stem}.{ext_out}")
            write_text_file(primary, content_plain)
            # Optionally keep the untranslated original in its own file.
            orig_content = (
                render_subtitles(source_segments, args.format) if subtitle
                else (f"# {stem}\n\n{source_text}" if ext_out == "md" else source_text)
            )
            if args.keep_original == "1" and source_text.strip() and source_text.strip() != text.strip():
                write_text_file(dedup_path(f"{stem}.{ext_out}"), orig_content)
            out_path = primary
        else:
            out_path = write_text_file(dedup_path(f"{stem}.{ext_out}"), content_plain)

        # Optionally keep the extracted audio next to the result.
        if args.keep_temp_wav == "1" and temp_wav and os.path.exists(temp_wav):
            keep_path = dedup_path(f"{stem}.wav")
            try:
                shutil.copy2(temp_wav, keep_path)
            except OSError as ex:
                pass

        emit({"event": "done", "output": out_path, "chars": chars, "language": language or "",
              "duration_s": round(time.time() - file_t0, 1),
              "asr_s": asr_sec,
              "translate_to": args.translate_to if translated else "",
              "translate_s": translate_sec,
              "format": ext_out,
              "segments": out_segments,
              "words": sub_words})
    except Exception as e:
        emit({"event": "error", "message": f"{type(e).__name__}: {e}"})
        sys.exit(1)
    finally:
        if 'temp_wav' in dir() and temp_wav and os.path.exists(temp_wav):
            try:
                os.remove(temp_wav)
            except OSError:
                pass

if __name__ == "__main__":
    main()
