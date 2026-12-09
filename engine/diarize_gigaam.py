"""GigaAM-v3 ASR + Sortformer v2.1 diarization for the «По голосам» tab.

The engine script is called by `OpenTranscribe-engine.exe --diarize-gigaam`. It reads a
16 kHz mono WAV and prints one OPENTRANSCRIBE_META line followed by speaker-labelled
text — exactly the shape `diarize_whisper.py` already uses, so the Rust side
reuses its progress/translation/output code unchanged.

The native runtime is a downloaded module (never bundled into the exe). Its
location is passed to transcribe.cpp through TRANSCRIBE_LIBRARY before import.
"""
from __future__ import annotations

import argparse
import array
import json
import os
import re
import sys
import time
import wave
from pathlib import Path

# ── Native runtime: must be selected before transcribe_cpp is imported ──────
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

import transcribe_cpp  # noqa: E402  (env above must be set first)


def load_wav(path: Path) -> array.array:
    with wave.open(str(path), "rb") as w:
        if w.getframerate() != 16000 or w.getnchannels() != 1:
            raise RuntimeError("нужен 16 kHz mono WAV")
        frames = w.readframes(w.getnframes())
    pcm16 = array.array("h")
    pcm16.frombytes(frames)
    if sys.byteorder == "big":
        pcm16.byteswap()
    return array.array("f", (s / 32768.0 for s in pcm16))


def speaker_for(t_ms: int, turns, previous: int | None) -> int:
    hits = [t for t in turns if t.t0_ms <= t_ms <= t.t1_ms]
    if not hits:
        hits = sorted(
            turns,
            key=lambda t: min(abs(t_ms - t.t0_ms), abs(t_ms - t.t1_ms)),
        )[:1]
    if previous is not None:
        same = [t for t in hits if t.speaker_id == previous]
        if same:
            return previous
    return hits[0].speaker_id


def merge_segments(tokens, turns) -> list[dict]:
    """Speaker turns with real token timestamps, for SRT/VTT export.

    The text and the speaker-boundary correction are identical to `merge`;
    only the timing fields are added.
    """
    segments: list[dict] = []
    current: int | None = None
    buf: list[str] = []
    start_ms = 0
    end_ms = 0

    def flush() -> None:
        text = "".join(buf).replace("▁", " ")
        text = re.sub(r"\s+([,.!?;:])", r"\1", text)
        text = re.sub(r"\s+", " ", text).strip()
        if text and end_ms > start_ms:
            segments.append({
                "start": start_ms / 1000.0,
                "end": end_ms / 1000.0,
                "text": text,
                "speaker": str(current),
            })

    for tok in tokens:
        mid = (tok.t0_ms + tok.t1_ms) // 2
        spk = speaker_for(mid, turns, current)
        if spk != current:
            flush()
            current = spk
            buf = []
            start_ms = tok.t0_ms
        end_ms = tok.t1_ms
        piece = tok.text
        if piece.startswith("▁") and buf and not "".join(buf).endswith((" ", "▁")):
            buf.append(" ")
        buf.append(piece)
    flush()

    # Same boundary fix as the text-only path, applied to cue text.
    fixed: list[dict] = []
    for seg in segments:
        text = seg["text"]
        if fixed and text[:1] in ",.!?;:":
            parts = fixed[-1]["text"].rsplit(" ", 1)
            if len(parts) == 2 and len(parts[1]) > 1:
                fixed[-1]["text"] = parts[0].rstrip()
                text = parts[1] + text
        item = dict(seg)
        item["text"] = text
        fixed.append(item)
    return fixed


def merge(tokens, turns) -> list[str]:
    # Plain-text output must stay byte-for-byte the same as before subtitles.
    return [f"Speaker {s['speaker']}: {s['text']}" for s in merge_segments(tokens, turns)]


def emit_segments(segments) -> None:
    sys.stdout.buffer.write(
        ("OPENTRANSCRIBE_SEGMENTS:" + json.dumps(segments, ensure_ascii=False) + "\n").encode("utf-8")
    )


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--audio", required=True)
    ap.add_argument("--asr-model", required=True)
    ap.add_argument("--diar-model", required=True)
    ap.add_argument("--language", default="ru")
    args = ap.parse_args()

    t0 = time.time()
    pcm = load_wav(Path(args.audio))
    lang = args.language or "ru"

    with transcribe_cpp.Model(args.asr_model, backend="auto") as model:
        with model.session() as session:
            result = session.run(pcm, language=lang, timestamps="token")

    with transcribe_cpp.Model(args.diar_model, backend="auto") as model:
        with model.diarize_session() as session:
            turns = sorted(
                session.run(
                    pcm,
                    family=transcribe_cpp.SortformerDiarizeOptions(
                        preset="very_high_latency"
                    ),
                ),
                key=lambda t: t.t0_ms,
            )

    lines = merge(result.tokens, turns)
    speakers = len({t.speaker_id for t in turns})
    meta = {"language": lang, "speakers": speakers, "asr_s": round(time.time() - t0, 1)}
    sys.stdout.buffer.write(
        ("OPENTRANSCRIBE_META:" + json.dumps(meta, ensure_ascii=False) + "\n").encode("utf-8")
    )
    emit_segments(merge_segments(result.tokens, turns))
    sys.stdout.buffer.write(("\n\n".join(lines) + "\n").encode("utf-8"))
    sys.stdout.buffer.flush()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
