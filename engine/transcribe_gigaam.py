"""Solo file transcription via GigaAM-v3 (transcribe.cpp GGUF).

Emits the same JSON-line events as transcribe_file.py so the desktop UI can
reuse the same progress/done/error handling.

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
import re
import wave
from pathlib import Path

try:
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
except Exception:
    pass

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from subtitles import SUBTITLE_FORMATS, render as render_subtitles
from translate import translate_text


def _program_dir() -> Path:
    if getattr(sys, "frozen", False):
        return Path(sys.executable).resolve().parent
    return Path(__file__).resolve().parent


def _find_runtime_dll() -> Path | None:
    root = _program_dir() / "modules" / "runtime"
    if not root.is_dir():
        return None
    candidates = sorted(
        root.glob("transcribe-native-*/transcribe.dll"),
        key=lambda p: p.stat().st_mtime,
        reverse=True,
    )
    return candidates[0] if candidates else None


_dll = _find_runtime_dll()
if _dll is not None:
    os.environ["TRANSCRIBE_LIBRARY"] = str(_dll)

VIDEO_EXTENSIONS = {".mp4", ".mkv", ".avi", ".mov", ".webm", ".flv", ".wmv", ".m4v", ".mpg", ".mpeg", ".ts", ".mts"}
_stdout_lock = threading.Lock()


def emit(obj):
    line = json.dumps(obj, ensure_ascii=False) + "\n"
    with _stdout_lock:
        sys.stdout.write(line)
        sys.stdout.flush()


def start_heartbeat(make_obj):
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
    ffprobe = shutil.which("ffprobe")
    if not ffprobe:
        return 0.0
    try:
        result = subprocess.run(
            [ffprobe, "-v", "quiet", "-show_entries", "format=duration",
             "-of", "csv=p=0", audio_path],
            capture_output=True, text=True, timeout=30,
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
    proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    while proc.poll() is None:
        if is_cancelled(signal_file):
            proc.kill()
            try:
                os.remove(temp_wav)
            except OSError:
                pass
            raise RuntimeError("Cancelled")
        time.sleep(0.2)
    if proc.returncode != 0 or not os.path.isfile(temp_wav):
        raise RuntimeError("ffmpeg failed to convert video to audio")
    return temp_wav


def load_wav(path: Path):
    import numpy as np
    with wave.open(str(path), "rb") as wf:
        if wf.getsampwidth() != 2 or wf.getnchannels() != 1:
            raise RuntimeError("expected 16-bit mono PCM WAV")
        sr = wf.getframerate()
        pcm = np.frombuffer(wf.readframes(wf.getnframes()), dtype=np.int16)
    audio = (pcm.astype(np.float32) / 32768.0).reshape(-1)
    return audio, sr


def pick_output_path(out_dir: Path, stem: str, ext: str, claimed: bool) -> Path:
    candidate = out_dir / f"{stem}.{ext}"
    if claimed or not candidate.exists():
        return candidate
    i = 2
    while True:
        p = out_dir / f"{stem}_{i}.{ext}"
        if not p.exists():
            return p
        i += 1


def tokens_to_segments(tokens) -> list[dict]:
    """Group GigaAM token timestamps into readable subtitle cues.

    Tokens are word pieces with `▁` as a word boundary and `t0_ms`/`t1_ms`
    timestamps. A cue ends on sentence punctuation, a long pause, or after
    8 seconds so that a cue never becomes an entire paragraph.
    """
    segments: list[dict] = []
    current: dict | None = None

    def flush():
        nonlocal current
        if current is None:
            return
        raw = "".join(current.pop("pieces"))
        text = raw.replace("▁", " ")
        text = re.sub(r"\s+([,.!?;:])", r"\1", text)
        text = re.sub(r"\s+", " ", text).strip()
        if text and current["end"] > current["start"]:
            current["text"] = text
            segments.append(current)
        current = None

    for token in tokens or []:
        piece = getattr(token, "text", "") or ""
        if not piece.strip():
            continue
        t0 = float(getattr(token, "t0_ms", 0) or 0) / 1000.0
        t1 = float(getattr(token, "t1_ms", 0) or 0) / 1000.0
        if t1 <= t0:
            continue
        if current is not None and (
            t0 - current["end"] > 0.7 or current["end"] - current["start"] > 8.0
        ):
            flush()
        if current is None:
            current = {"start": t0, "end": t1, "pieces": []}
        current["end"] = t1
        current["pieces"].append(piece)
        if piece.rstrip()[-1:] in ".!?…":
            flush()
    flush()
    return segments


def tokens_to_words(tokens) -> list[dict]:
    """Real word timings from GigaAM subword tokens.

    `▁` marks the next word boundary; a word ends where the following word's
    first token begins. No timing is interpolated or guessed.
    """
    words: list[dict] = []
    buf = ""
    start = None
    end = None
    for token in tokens or []:
        piece = getattr(token, "text", "") or ""
        t0 = float(getattr(token, "t0_ms", 0) or 0) / 1000.0
        t1 = float(getattr(token, "t1_ms", 0) or 0) / 1000.0
        if t1 <= t0:
            continue
        begins = "▁" in piece
        clean = piece.replace("▁", "")
        if begins and buf.strip() and start is not None:
            words.append({"word": buf.strip(), "start": start, "end": t0})
            buf = ""
            start = None
        if clean:
            if start is None:
                start = t0
            buf += clean
            end = t1
    if buf.strip() and start is not None:
        words.append({"word": buf.strip(), "start": start, "end": end if end is not None else start})
    return words


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--model", default="gigaam-v3")
    ap.add_argument("--model-path", required=True)
    ap.add_argument("--audio", required=True)
    ap.add_argument("--output-dir", required=True)
    ap.add_argument("--output-name", default="")
    ap.add_argument("--claimed-name", default="0")
    ap.add_argument("--format", default="txt", choices=["txt", "md", *SUBTITLE_FORMATS])
    ap.add_argument("--language", default="")
    ap.add_argument("--signal-file", default="")
    ap.add_argument("--task", default="transcribe")
    ap.add_argument("--translate", default="0")
    ap.add_argument("--translate-to", default="")
    ap.add_argument("--keep-original", default="0")
    ap.add_argument("--keep-temp-wav", default="0")
    # accepted for CLI compatibility with transcribe_file.py callers
    ap.add_argument("--device", default="auto")
    ap.add_argument("--compute-type", default="auto")
    ap.add_argument("--hotwords", default="")
    ap.add_argument("--initial-prompt", default="")
    ap.add_argument("--repetition-penalty", type=float, default=1.0)
    ap.add_argument("--no-speech-threshold", type=float, default=0.6)
    ap.add_argument("--log-prob-threshold", type=float, default=-1.0)
    ap.add_argument("--compression-ratio-threshold", type=float, default=2.4)
    ap.add_argument("--temperature", default="0.0")
    ap.add_argument("--condition-on-previous-text", default="0")
    ap.add_argument("--suppress-silence-hallucinations", default="1")
    ap.add_argument("--vad-enabled", default="1")
    ap.add_argument("--vad-min-silence-ms", type=int, default=500)
    ap.add_argument("--hotword-limit", type=int, default=100)
    ap.add_argument("--hotword-weight", type=int, default=1)
    args = ap.parse_args()

    signal_file = args.signal_file or None
    file_t0 = time.time()
    temp_wav = None
    try:
        if is_cancelled(signal_file):
            emit({"event": "error", "message": "Cancelled before start"})
            return

        emit({"event": "progress", "phase": "loading_model", "model": args.model, "elapsed_s": 0})
        hb = start_heartbeat(lambda: {
            "event": "progress", "phase": "loading_model", "model": args.model,
            "elapsed_s": round(time.time() - file_t0, 1),
        })

        import transcribe_cpp  # local runtime; env is set by caller

        model = transcribe_cpp.Model(args.model_path, backend="auto")
        session = model.session()
        hb.set()

        if is_cancelled(signal_file):
            session.close(); model.close()
            emit({"event": "error", "message": "Cancelled after model load"})
            return

        audio_path = args.audio
        ext = os.path.splitext(audio_path)[1].lower()
        if ext in VIDEO_EXTENSIONS:
            emit({"event": "progress", "phase": "converting", "elapsed_s": 0})
            temp_wav = video_to_audio(audio_path, signal_file)
        elif ext != ".wav":
            # convert any non-wav audio to 16k mono wav for transcribe.cpp
            emit({"event": "progress", "phase": "converting", "elapsed_s": 0})
            ffmpeg = find_ffmpeg()
            if not ffmpeg:
                raise RuntimeError("ffmpeg not found for audio conversion")
            out = os.path.join(os.path.dirname(audio_path), f".OpenTranscribe_temp_{os.getpid()}.wav")
            cmd = [ffmpeg, "-y", "-i", audio_path, "-vn", "-acodec", "pcm_s16le", "-ar", "16000", "-ac", "1", out]
            r = subprocess.run(cmd, capture_output=True)
            if r.returncode != 0 or not os.path.isfile(out):
                raise RuntimeError("ffmpeg failed to convert audio")
            temp_wav = out
        transcribe_path = temp_wav or audio_path

        duration_s = get_audio_duration(transcribe_path)
        emit({"event": "progress", "phase": "transcribing", "percent": 0, "elapsed_s": 0,
              "eta_s": 0, "duration_s": duration_s})

        if is_cancelled(signal_file):
            session.close(); model.close()
            emit({"event": "error", "message": "Cancelled before transcription"})
            return

        pcm, _sr = load_wav(Path(transcribe_path))
        t0 = time.time()
        hb2 = start_heartbeat(lambda: {
            "event": "progress", "phase": "transcribing",
            "percent": 0, "elapsed_s": round(time.time() - t0, 1),
            "eta_s": 0, "duration_s": round(duration_s, 1),
        })
        lang = args.language if args.language and args.language != "auto" else "ru"
        result = session.run(pcm, language=lang, timestamps="token")
        hb2.set()
        asr_sec = round(time.time() - t0, 1)

        tokens = getattr(result, "tokens", None) or []
        text = (getattr(result, "text", "") or "").strip()
        if not text:
            # fallback: join token texts
            text = "".join(getattr(t, "text", "") for t in tokens).strip()
        subtitle = args.format in SUBTITLE_FORMATS
        segments = tokens_to_segments(tokens)

        session.close(); model.close()

        if subtitle and not segments:
            emit({"event": "error",
                  "message": "у модели нет временных меток — SRT/VTT недоступны"})
            return

        translate_sec = 0.0
        translated = ""
        if args.translate == "1" and args.translate_to and text:
            tr_t0 = time.time()
            try:
                translated = translate_text(text, args.translate_to, lang)
            except Exception:
                translated = ""
            translate_sec = round(time.time() - tr_t0, 1)

        out_segments = segments
        if subtitle and translated:
            out_segments = []
            for cue in segments:
                item = dict(cue)
                try:
                    done = translate_text(item["text"], args.translate_to, lang)
                    if done and done.strip():
                        item["text"] = done.strip()
                except Exception:
                    pass  # keep the original cue text
                out_segments.append(item)

        out_dir = Path(args.output_dir)
        out_dir.mkdir(parents=True, exist_ok=True)
        stem = args.output_name or Path(args.audio).stem
        ext = args.format if subtitle else ("md" if args.format == "md" else "txt")
        out_path = pick_output_path(out_dir, stem, ext, args.claimed_name == "1")
        body = render_subtitles(out_segments, args.format) if subtitle else (translated or text)
        if args.format == "md":
            body = body + "\n"
        out_path.write_text(body, encoding="utf-8")

        emit({
            "event": "done", "output": str(out_path), "chars": len(text),
            "language": lang, "duration_s": round(time.time() - file_t0, 1),
            "asr_s": asr_sec,
            "translate_to": args.translate_to if translated else "",
            "translate_s": translate_sec,
            "format": ext,
            "segments": out_segments,
            "words": tokens_to_words(tokens),
        })
    except Exception as e:
        emit({"event": "error", "message": str(e)})
    finally:
        if temp_wav and os.path.exists(temp_wav) and args.keep_temp_wav != "1":
            try:
                os.remove(temp_wav)
            except OSError:
                pass


if __name__ == "__main__":
    main()
