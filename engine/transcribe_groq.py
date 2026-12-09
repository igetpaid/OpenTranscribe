"""Online file transcription via the Groq API (whisper-large-v3-turbo in the
cloud). Runs as a separate process, same JSON-line event protocol as
transcribe_file.py so the Rust side handles it identically:

  {"event": "progress", "phase": "loading_model", "model": "groq(online)"}
  {"event": "progress", "phase": "converting", "elapsed_s": 0}
  {"event": "progress", "phase": "transcribing", "elapsed_s": ..., "duration_s": ...}
  {"event": "done", "output": "/path/to/output.txt", "chars": 123, "language": "ru", "duration_s": ...}
  {"event": "error", "message": "..."}

Cancellation via --signal-file (stop uploading if present).
"""
import argparse
import base64
import io
import json
import os
import shutil
import subprocess
import sys
import threading
import time
import urllib.request
import urllib.error

try:
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
except Exception:
    pass

from translate import translate_text

GROQ_ENDPOINT = "https://api.groq.com/openai/v1/audio/transcriptions"
MAX_FILE_MB = 24
BROWSER_UA = ("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 "
              "(KHTML, like Gecko) Chrome/126.0 Safari/537.36")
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
    temp_wav = os.path.join(video_dir, f".OpenTranscribe_temp_groq_{video_name}_{os.getpid()}.wav")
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


def make_mp3(src, signal_file=None):
    """Recompress a large wav (16k mono) to mp3 so it fits the 25 MB upload cap."""
    ffmpeg = find_ffmpeg()
    if not ffmpeg:
        raise RuntimeError("ffmpeg not found. Install ffmpeg or add to PATH.")
    if is_cancelled(signal_file):
        raise RuntimeError("Cancelled")
    dur = get_audio_duration(src)
    bitrate = "64k" if dur <= 3600 else ("32k" if dur <= 7200 else "24k")
    tmp_dir = os.path.join(os.path.dirname(os.path.abspath(src)), ".OpenTranscribe_groq_mp3")
    os.makedirs(tmp_dir, exist_ok=True)
    dst = os.path.join(tmp_dir, f"groq_{os.getpid()}_{os.path.splitext(os.path.basename(src))[0]}.mp3")
    cmd = [ffmpeg, "-y", "-i", src, "-vn", "-ac", "1", "-ar", "16000", "-b:a", bitrate, dst]
    result = subprocess.run(cmd, capture_output=True, text=True, timeout=3600)
    if result.returncode != 0 or not os.path.isfile(dst):
        raise RuntimeError(f"ffmpeg mp3 conversion failed: {result.stderr[-300:] if result.stderr else '?'}")
    return dst


def call_groq(file_path, api_key, model, language, signal_file=None, prompt=None, temperature=None):
    boundary = base64.b16encode(os.urandom(8)).decode().lower()
    buf = io.BytesIO()

    def field(name, value):
        buf.write(("--%s\r\nContent-Disposition: form-data; name=\"%s\"\r\n\r\n%s\r\n"
                   % (boundary, name, value)).encode("utf-8"))

    field("model", model)
    field("response_format", "json")
    if language and language.strip():
        field("language", language.strip())
    if prompt and prompt.strip():
        field("prompt", prompt.strip()[:1500])
    if temperature is not None:
        field("temperature", temperature)
    buf.write(("--%s\r\nContent-Disposition: form-data; name=\"file\"; filename=\"%s\"\r\n"
               % (boundary, os.path.basename(file_path))).encode("utf-8"))
    buf.write(b"Content-Type: application/octet-stream\r\n\r\n")
    with open(file_path, "rb") as f:
        buf.write(f.read())
    buf.write(("\r\n--%s--\r\n" % boundary).encode("utf-8"))

    req = urllib.request.Request(
        GROQ_ENDPOINT,
        data=buf.getvalue(),
        headers={
            "Authorization": "Bearer %s" % api_key,
            "Content-Type": "multipart/form-data; boundary=%s" % boundary,
            "User-Agent": BROWSER_UA,
        },
        method="POST")
    try:
        with urllib.request.urlopen(req, timeout=600) as resp:
            chunks = []
            while True:
                if is_cancelled(signal_file):
                    raise RuntimeError("Cancelled")
                part = resp.read(65536)
                if not part:
                    break
                chunks.append(part)
            data = json.loads(b"".join(chunks).decode("utf-8"))
            return data.get("text", "")
    except urllib.error.HTTPError as e:
        detail = e.read().decode("utf-8", errors="replace")[:400]
        if e.code == 401:
            raise RuntimeError("Groq: неверный API-ключ (401). Проверьте ключ в Настройках → Groq.")
        if e.code == 403:
            raise RuntimeError("Groq: 403 Forbidden — сервис недоступен в вашей стране. Попробуйте включить VPN.")
        if e.code == 429:
            retry = e.headers.get("retry-after")
            msg = "Groq: исчерпан дневной лимит (429, ~8 часов аудио в сутки)."
            if retry:
                msg += f" Подождите ~{retry} сек."
            raise RuntimeError(msg)
        if e.code == 413:
            raise RuntimeError("Groq: файл слишком большой (413, лимит 25 МБ).")
        raise RuntimeError(f"Groq вернул ошибку {e.code}: {detail}")
    except urllib.error.URLError as e:
        reason = getattr(e, "reason", e)
        raise RuntimeError(
            f"Нет соединения с api.groq.com: {reason}. "
            "Доступ может быть заблокирован в вашей стране — попробуйте включить VPN.")


def dedup_path(output_dir, base_name, claimed=False):
    path = os.path.join(output_dir, base_name)
    # The UI created this exact empty placeholder already; a second dedup
    # check would write into `_2` and leave the placeholder empty.
    if claimed or not os.path.exists(path):
        return path
    counter = 2
    name, ext = os.path.splitext(base_name)
    while os.path.exists(os.path.join(output_dir, f"{name}_{counter}{ext}")):
        counter += 1
    return os.path.join(output_dir, f"{name}_{counter}{ext}")


def output_stem(custom, audio):
    """Custom name from the file row, or the source stem when it is empty.

    Only `.txt`/`.md` are our own extensions — `splitext()` would also cut a dot
    inside the name («… (hitmos.fm)» → «… (hitmos»), already resolved in Rust.
    """
    fallback = os.path.splitext(os.path.basename(audio))[0]
    value = (custom or "").strip()
    if not value:
        return fallback
    value = os.path.basename(value.replace("\\", "/"))
    low = value.lower()
    if low.endswith(".txt"):
        value = value[:-4]
    elif low.endswith(".md"):
        value = value[:-3]
    value = value.strip().strip(".")
    value = "".join("_" if c in '<>:"/\\|?*' else c for c in value).strip()
    return value or fallback


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--api-key", required=True)
    parser.add_argument("--groq-model", default="whisper-large-v3-turbo")
    parser.add_argument("--audio", required=True)
    parser.add_argument("--output-dir", required=True)
    parser.add_argument("--output-name", default="")
    parser.add_argument("--claimed-name", default="0")
    parser.add_argument("--format", default="txt", choices=["txt", "md", "srt", "vtt"])
    parser.add_argument("--language", default="")
    parser.add_argument("--prompt", default="")
    parser.add_argument("--temperature", default=None)
    parser.add_argument("--signal-file", default="")
    parser.add_argument("--translate", default="0", choices=["0", "1"])
    parser.add_argument("--translate-to", default="")
    parser.add_argument("--keep-original", default="0", choices=["0", "1"])
    parser.add_argument("--keep-temp-wav", default="0", choices=["0", "1"])
    args = parser.parse_args()

    if args.format in ("srt", "vtt"):
        # Groq returns text only. Inventing cue timings would be a silent lie.
        emit({"event": "error",
              "message": "Groq не возвращает временные метки — SRT/VTT недоступны. "
                         "Выберите локальную модель (GigaAM или Whisper)."})
        sys.exit(1)

    signal_file = args.signal_file or None
    file_t0 = time.time()
    temp_wav = None
    try:
        if is_cancelled(signal_file):
            emit({"event": "error", "message": "Cancelled before start"})
            sys.exit(1)

        emit({"event": "progress", "phase": "loading_model", "model": "groq(online)", "elapsed_s": 0})

        audio_path = args.audio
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
        size_mb = os.path.getsize(audio_path) / (1024 * 1024)
        upload_path = audio_path
        if size_mb > MAX_FILE_MB or duration_s > 7200:
            emit({"event": "progress", "phase": "converting", "elapsed_s": 0})
            conv_t0 = time.time()
            upload_path = make_mp3(audio_path, signal_file)
            emit({"event": "progress", "phase": "converting", "elapsed_s": round(time.time() - conv_t0, 1), "done": 1})

        emit({"event": "progress", "phase": "transcribing", "percent": 0, "elapsed_s": 0,
              "eta_s": 0, "duration_s": duration_s})
        tr_t0 = time.time()
        tr_stop = start_heartbeat(lambda: {
            "event": "progress", "phase": "transcribing",
            "elapsed_s": round(time.time() - tr_t0, 1),
            "duration_s": round(duration_s, 1),
        })
        text = call_groq(upload_path, args.api_key, args.groq_model, args.language, signal_file,
                         args.prompt, args.temperature)
        tr_stop.set()
        emit({"event": "progress", "phase": "transcribing",
              "elapsed_s": round(time.time() - tr_t0, 1), "duration_s": round(duration_s, 1),
              "percent": 100})

        asr_sec = round(time.time() - tr_t0, 1)
        translate_sec = 0.0

        language = args.language or "ru"
        source_text = text

        # Optional whole-text translation (same Google endpoint as local mode).
        translated = False
        if args.translate == "1" and args.translate_to and text.strip():
            emit({"event": "progress", "phase": "translating", "elapsed_s": 0})
            tr_t0 = time.time()
            tr_stop = start_heartbeat(lambda: {
                "event": "progress", "phase": "translating",
                "elapsed_s": round(time.time() - tr_t0, 1),
            })
            try:
                translated_text = translate_text(text.strip(), args.translate_to, language)
                translated_text = (translated_text or "").strip()
                if translated_text:
                    text = translated_text
                    translated = True
            except Exception:
                pass
            tr_stop.set()
            translate_sec = round(time.time() - tr_t0, 1)

        chars = len(text.strip())
        stem = output_stem(args.output_name, args.audio)
        ext_out = "md" if args.format == "md" else "txt"
        os.makedirs(args.output_dir, exist_ok=True)
        content_plain = f"# {stem}\n\n{text.strip()}" if ext_out == "md" else text.strip()

        claimed = args.claimed_name == "1"
        if translated:
            primary = dedup_path(args.output_dir, f"translated_{stem}.{ext_out}", claimed)
            with open(primary, "w", encoding="utf-8") as f:
                f.write(content_plain)
            if args.keep_original == "1" and source_text.strip() and source_text.strip() != text.strip():
                orig = f"# {stem}\n\n{source_text.strip()}" if ext_out == "md" else source_text.strip()
                with open(dedup_path(args.output_dir, f"{stem}.{ext_out}", claimed), "w", encoding="utf-8") as f:
                    f.write(orig)
            out_path = primary
        else:
            out_path = dedup_path(args.output_dir, f"{stem}.{ext_out}", claimed)
            with open(out_path, "w", encoding="utf-8") as f:
                f.write(content_plain)

        if args.keep_temp_wav == "1" and temp_wav and os.path.exists(temp_wav):
            keep = dedup_path(args.output_dir, f"{stem}.wav", claimed)
            try:
                shutil.copy2(temp_wav, keep)
            except OSError:
                pass

        emit({"event": "done", "output": out_path, "chars": chars, "language": language,
              "duration_s": round(time.time() - file_t0, 1),
              "asr_s": asr_sec,
              "translate_to": args.translate_to if translated else "",
              "translate_s": translate_sec})
    except Exception as e:
        emit({"event": "error", "message": f"{type(e).__name__}: {e}"})
        sys.exit(1)
    finally:
        if temp_wav and os.path.exists(temp_wav):
            try:
                os.remove(temp_wav)
            except OSError:
                pass
        if 'upload_path' in dir() and upload_path != args.audio and os.path.exists(upload_path):
            try:
                os.remove(upload_path)
            except OSError:
                pass


if __name__ == "__main__":
    main()