"""Shared Google-Translate helper used by engine.py (mic dictation) and
transcribe_file.py (file transcription).

Free endpoint (no API key), any ISO-639-1 target language. Requires internet.
"""
import json


def translate_text(text, target_lang, source_lang=None):
    """Translate `text` into `target_lang` using the free Google Translate
    endpoint (no API key). Target is any ISO-639-1 code the user picks.
    Returns the translated string. Requires internet."""
    import urllib.parse
    import urllib.request

    if not text or not text.strip():
        return ""
    params = {
        "client": "dict-chrome-ex",
        "sl": source_lang or "auto",
        "tl": target_lang,
        "dt": "t",
        "q": text,
    }
    url = "https://translate.googleapis.com/translate_a/single?" + urllib.parse.urlencode(params)
    req = urllib.request.Request(url, headers={"User-Agent": "Mozilla/5.0"})
    with urllib.request.urlopen(req, timeout=20) as resp:
        data = json.loads(resp.read().decode("utf-8", errors="replace"))
    # translate_a/single with dt=t always returns data[0] = list of chunks,
    # each chunk[0] = the translated fragment. Examples:
    #   [[["Hi.", "Прив.", null, null, 10], ["Bye.", "Пока.", ...]]]  -> data[0]
    #   ["text"] (translate_a/t shape) -> handle as fallback.
    if isinstance(data, list) and data and isinstance(data[0], list):
        parts = []
        for chunk in data[0]:
            if isinstance(chunk, list) and chunk and isinstance(chunk[0], str):
                parts.append(chunk[0])
        if parts:
            return "".join(parts)
        if data[0] and isinstance(data[0][0], str):
            return data[0][0]
    if isinstance(data, list) and data and isinstance(data[0], str):
        return data[0]
    return str(data)