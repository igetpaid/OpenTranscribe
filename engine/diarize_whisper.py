"""Whisper text + standalone speaker diarization for the «По голосам» tab.

Additive mode: the old Whisper file/stream paths and the Neo ASR diarization
path are untouched. This script:
  1. transcribes a 16 kHz mono WAV with faster-whisper, keeping word timings;
  2. runs the bundled `nemo-speech diarize` on the same WAV to get speaker
     intervals (JSON);
  3. assigns every word to a speaker by time overlap and writes turns.

Only the final text goes to stdout — the Rust caller treats it exactly like
the text produced by `nemo-speech transcribe`.
"""
import argparse
import json
import os
import subprocess
import sys
import time


def ensure_cuda_dll_directory():
    """Find the CUDA addon next to the bundled engine, as transcribe_file does."""
    if getattr(sys, "frozen", False):
        base = os.path.dirname(os.path.dirname(os.path.abspath(sys.executable)))
        cdir = os.path.join(base, "engine", "cuda")
    else:
        cdir = os.path.join(os.path.dirname(os.path.abspath(__file__)), "cuda")
    if os.path.isdir(cdir):
        os.environ["PATH"] = cdir + os.pathsep + os.environ.get("PATH", "")
        try:
            os.add_dll_directory(cdir)
        except Exception:
            pass


ensure_cuda_dll_directory()


def parse_temperature(value):
    if value is None or value == "":
        return [0.0, 0.2, 0.4, 0.6, 0.8, 1.0]
    parts = [p.strip() for p in str(value).split(",") if p.strip()]
    if parts:
        try:
            return [float(p) for p in parts]
        except ValueError:
            pass
    return [0.0, 0.2, 0.4, 0.6, 0.8, 1.0]


def build_initial_prompt(initial_prompt, hotwords, hotword_limit, hotword_weight):
    # Same default as engine.py / transcribe_file.py. This short prompt is
    # required: without it Whisper drops entire phrases and punctuation.
    sample = initial_prompt if initial_prompt and initial_prompt.strip() else "Привет. Здравствуйте! Hello, how are you?"
    words = [w.strip() for w in (hotwords or [])[:hotword_limit] if w.strip()]
    if words:
        glossary = ", ".join(w for w in words for _ in range(max(1, hotword_weight)))
        return "Glossary: {}. {}".format(glossary, sample)
    return sample


def speaker_for(a, b, turns):
    best = None
    best_ov = 0.0
    for t in turns:
        ov = min(b, t["end"]) - max(a, t["start"])
        if ov > best_ov:
            best_ov = ov
            best = t["speaker"]
    if best is not None:
        return best
    center = (a + b) / 2.0
    nearest = min(turns, key=lambda t: min(abs(center - t["start"]), abs(center - t["end"])))
    return nearest["speaker"]


def emit_meta(language, speakers, asr_s):
    """One machine-readable line before the text so Rust can show language,
    voice count and ASR time without another model or subprocess."""
    meta = {"language": language, "speakers": speakers, "asr_s": asr_s}
    sys.stdout.buffer.write(
        ("OPENTRANSCRIBE_META:" + json.dumps(meta, ensure_ascii=False) + "\n").encode("utf-8")
    )


def join_words(words):
    """Whisper emits punctuation and hyphens as separate word tokens.

    Joining everything with a space turns `когда` + `-то` into `когда -то`.
    Attach closing punctuation and hyphen parts to the previous token, and
    attach tokens after an opening bracket or a trailing hyphen to the next.
    """
    out = ""
    for raw in words:
        w = (raw or "").strip()
        if not w:
            continue
        if not out:
            out = w
        elif w[0] in "-,.!?:;%)]}»\"'…":
            out += w
        elif out[-1] in "-([{\"«":
            out += w
        else:
            out += " " + w
    return out


def group_words_segments(words, turns):
    """Speaker turns with real word timestamps, for SRT/VTT export."""
    segments = []
    cur_spk = None
    cur_words = []  # plain token strings, exactly as join_words expects
    cur_times = []  # (start, end) of the same tokens

    def flush():
        if cur_spk is not None and cur_words:
            text = join_words(cur_words)
            if text:
                segments.append({
                    "start": cur_times[0][0],
                    "end": cur_times[-1][1],
                    "text": text,
                    "speaker": str(cur_spk),
                })

    for w in words:
        spk = speaker_for(w["start"], w["end"], turns)
        if spk != cur_spk:
            flush()
            cur_spk = spk
            cur_words = []
            cur_times = []
        cur_words.append(w["text"])
        cur_times.append((w["start"], w["end"]))
    flush()
    return segments


def group_words(words, turns):
    # Text output stays byte-for-byte the same as before subtitle support.
    return "\n\n".join(
        "Speaker_{}: {}".format(s["speaker"], s["text"])
        for s in group_words_segments(words, turns)
    )


def emit_segments(segments):
    """Machine-readable cues read by Rust; text stays on plain stdout."""
    sys.stdout.buffer.write(
        ("OPENTRANSCRIBE_SEGMENTS:" + json.dumps(segments, ensure_ascii=False) + "\n").encode("utf-8")
    )


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--model-path", required=True)
    ap.add_argument("--audio", required=True)
    ap.add_argument("--device", default="auto")
    ap.add_argument("--compute-type", default="auto")
    ap.add_argument("--language", default="ru")
    ap.add_argument("--initial-prompt", default="")
    ap.add_argument("--hotwords", default="")
    ap.add_argument("--hotword-limit", type=int, default=100)
    ap.add_argument("--hotword-weight", type=int, default=1)
    ap.add_argument("--repetition-penalty", type=float, default=1.2)
    ap.add_argument("--no-speech-threshold", type=float, default=0.72)
    ap.add_argument("--log-prob-threshold", type=float, default=-1.0)
    ap.add_argument("--compression-ratio-threshold", type=float, default=2.4)
    ap.add_argument("--temperature", default="0.0")
    ap.add_argument("--condition-on-previous-text", default="0")
    ap.add_argument("--suppress-silence-hallucinations", default="1")
    ap.add_argument("--vad-enabled", default="1")
    ap.add_argument("--vad-min-silence-ms", type=int, default=500)
    ap.add_argument("--diar-exe", required=True)
    ap.add_argument("--diar-model", required=True)
    ap.add_argument("--nemo-device", default="cuda")
    args = ap.parse_args()

    if args.model_path.lower().startswith("groq"):
        raise RuntimeError(
            "Для режима «Whisper + голоса» выберите локальную Whisper-модель "
            "в Настройках → Распознавание (не Groq)."
        )

    from faster_whisper import WhisperModel

    t0 = time.time()
    model = WhisperModel(args.model_path, device=args.device, compute_type=args.compute_type)
    suppress = args.suppress_silence_hallucinations == "1"
    segments, info = model.transcribe(
        args.audio,
        language=args.language or None,
        task="transcribe",
        beam_size=5,
        vad_filter=args.vad_enabled == "1",
        vad_parameters=(
            {"min_silence_duration_ms": args.vad_min_silence_ms}
            if args.vad_enabled == "1" and args.vad_min_silence_ms
            else None
        ),
        initial_prompt=build_initial_prompt(
            args.initial_prompt,
            [w.strip() for w in args.hotwords.split(",") if w.strip()],
            args.hotword_limit,
            args.hotword_weight,
        ),
        condition_on_previous_text=args.condition_on_previous_text == "1",
        repetition_penalty=args.repetition_penalty,
        no_speech_threshold=args.no_speech_threshold,
        log_prob_threshold=args.log_prob_threshold,
        compression_ratio_threshold=args.compression_ratio_threshold,
        temperature=parse_temperature(args.temperature),
        word_timestamps=True,
        hallucination_silence_threshold=2.0 if suppress else None,
    )

    lang = getattr(info, "language", "") or args.language or ""
    words = []
    for seg in segments:
        for w in seg.words or []:
            text = (w.word or "").strip()
            if text:
                words.append({"text": text, "start": w.start, "end": w.end})
    asr_sec = round(time.time() - t0, 1)
    if not words:
        emit_meta(lang, 0, asr_sec)
        sys.stdout.buffer.write(b"\n")
        sys.stdout.buffer.flush()
        return

    cmd = [
        args.diar_exe,
        "diarize",
        args.audio,
        "--model",
        args.diar_model,
        "--device",
        args.nemo_device,
        "--format",
        "json",
    ]
    out = subprocess.run(
        cmd,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        creationflags=0x08000000,  # CREATE_NO_WINDOW — no console flash
    )
    if out.returncode != 0:
        raise RuntimeError((out.stderr or "nemo diarize failed").strip()[-1000:])

    # The CLI prints status lines before the JSON; take from the first '{'.
    raw = out.stdout or ""
    start = raw.find("{")
    if start < 0:
        raise RuntimeError("nemo diarize returned no JSON")
    diar = json.loads(raw[start:])
    turns = diar.get("segments") or []
    if not turns:
        raise RuntimeError("nemo diarize returned no speaker segments")
    # The text CLI numbers speakers from 1; its JSON output may number from 0.
    # Normalize here so «Спикер 1» in the UI always maps to the first name.
    try:
        ids = [int(t["speaker"]) for t in turns]
        if ids and min(ids) == 0:
            for turn, sid in zip(turns, ids):
                turn["speaker"] = sid + 1
    except (TypeError, ValueError):
        pass

    text = group_words(words, turns)
    emit_meta(lang, len({t["speaker"] for t in turns}), asr_sec)
    emit_segments(group_words_segments(words, turns))
    # Write bytes explicitly: on a Russian Windows code page sys.stdout would
    # re-encode Cyrillic and the Rust caller would receive mojibake.
    sys.stdout.buffer.write((text + "\n").encode("utf-8"))
    sys.stdout.buffer.flush()


if __name__ == "__main__":
    try:
        main()
    except Exception as e:
        sys.stderr.write("{}: {}\n".format(type(e).__name__, e))
        sys.exit(1)
