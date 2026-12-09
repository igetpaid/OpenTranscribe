"""Subtitle formatting shared by the Open Transcribe engines.

Only real model timestamps are used: an engine that has no timing data must
refuse to produce SRT/VTT instead of inventing it.

Formats follow the common subset of SubRip and WebVTT:
  SRT: 00:00:01,234 --> 00:00:03,500
  VTT: 00:01.234 --> 00:03.500   (also accepts HH:MM:SS.mmm on output)
"""

from __future__ import annotations

import math

__all__ = ["normalize_segments", "format_srt", "format_vtt", "SUBTITLE_FORMATS"]

SUBTITLE_FORMATS = ("srt", "vtt")


def _number(value, default=None):
    try:
        out = float(value)
    except (TypeError, ValueError):
        return default
    if not math.isfinite(out):
        return default
    return out


def normalize_segments(raw):
    """Keep only cues with a valid, ordered time interval and non-empty text.

    Timestamps are seconds. `speaker`, when present, is kept as a string and is
    used by callers that need speaker labels; the shared formatter never invents
    one.
    """
    out = []
    for item in raw or []:
        if not isinstance(item, dict):
            continue
        start = _number(item.get("start"))
        end = _number(item.get("end"))
        text = str(item.get("text") or "").replace("\r", " ").replace("\n", " ").strip()
        if start is None or end is None or start < 0 or end <= start or not text:
            continue
        cue = {"start": start, "end": end, "text": text}
        speaker = item.get("speaker")
        if speaker is not None and str(speaker).strip():
            cue["speaker"] = str(speaker).strip()
        out.append(cue)
    return out


def _stamp(seconds, sep):
    seconds = max(0.0, float(seconds))
    hours = int(seconds // 3600)
    minutes = int((seconds % 3600) // 60)
    secs = int(seconds % 60)
    millis = int(round((seconds - math.floor(seconds)) * 1000))
    if millis == 1000:
        secs += 1
        millis = 0
        if secs == 60:
            secs = 0
            minutes += 1
            if minutes == 60:
                minutes = 0
                hours += 1
    return f"{hours:02d}:{minutes:02d}:{secs:02d}{sep}{millis:03d}"


def _cue_text(cue):
    text = cue["text"]
    speaker = cue.get("speaker")
    return f"{speaker}: {text}" if speaker else text


def format_srt(raw):
    """SubRip body, ending with a blank line (empty string when no cues)."""
    cues = normalize_segments(raw)
    if not cues:
        return ""
    blocks = []
    for index, cue in enumerate(cues, 1):
        blocks.append(
            f"{index}\n{_stamp(cue['start'], ',')} --> {_stamp(cue['end'], ',')}\n{_cue_text(cue)}\n"
        )
    return "\n".join(blocks) + "\n"


def format_vtt(raw):
    """WebVTT body, ending with a blank line (empty string when no cues)."""
    cues = normalize_segments(raw)
    if not cues:
        return ""
    blocks = ["WEBVTT\n"]
    for cue in cues:
        blocks.append(
            f"{_stamp(cue['start'], '.')} --> {_stamp(cue['end'], '.')}\n{_cue_text(cue)}\n"
        )
    return "\n".join(blocks) + "\n"


def render(raw, fmt):
    if fmt == "srt":
        return format_srt(raw)
    if fmt == "vtt":
        return format_vtt(raw)
    raise ValueError(f"unsupported subtitle format: {fmt}")
