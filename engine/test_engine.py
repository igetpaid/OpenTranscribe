import json
import subprocess
import sys

import os

_DIR = os.path.dirname(os.path.abspath(__file__))
ENGINE = os.path.join(_DIR, "engine.py")
PY = os.path.join(_DIR, ".venv", "Scripts", "python.exe")
MODEL = r"D:\AI_Programs\Faster Whisper\models\turbo"
WAV = os.path.join(_DIR, "test_tone.wav")

proc = subprocess.Popen(
    [PY, ENGINE],
    stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
    cwd=_DIR,
)

import struct, wave, base64
w = wave.open(WAV, "rb")
assert w.getframerate() == 16000 and w.getnchannels() == 1 and w.getsampwidth() == 2
pcm = w.readframes(w.getnframes())
w.close()
pcm_b64 = base64.b64encode(pcm).decode()


def call(req, timeout=180):
    proc.stdin.write((json.dumps(req) + "\n").encode())
    proc.stdin.flush()
    deadline = time.time() + timeout
    while time.time() < deadline:
        line = proc.stdout.readline()
        if not line:
            break
        obj = json.loads(line)
        if obj.get("id") == req["id"]:
            return obj
    return {"event": "timeout"}


import time

ok = True
for step, req in [
    ("ping", {"id": "1", "cmd": "ping"}),
    ("load", {"id": "2", "cmd": "load", "model_path": MODEL, "device": "auto", "compute_type": "auto"}),
    ("transcribe file", {"id": "3", "cmd": "transcribe", "audio_path": WAV, "language": None, "hotwords": [], "vad_filter": True}),
    ("transcribe pcm16", {"id": "4", "cmd": "transcribe_pcm16", "pcm_base64": pcm_b64, "sample_rate": 16000, "language": None, "vad_filter": True}),
]:
    t0 = time.time()
    res = call(req)
    dt = time.time() - t0
    print(f"[{step}] event={res.get('event')} time={round(dt,2)}s")
    if res.get("event") == "error":
        print("   error:", res.get("message"))
        ok = False
    elif res.get("event") == "result":
        print("   text:", repr(res["text"]), "lang:", res["language"], "dur:", res["audio_duration"], "ms:", res["process_ms"], "rtf:", res["rtf"])
    elif res.get("event") == "loaded":
        print("   device:", res.get("device"), "compute_type:", res.get("compute_type"))

call({"id": "9", "cmd": "shutdown"})
proc.wait(timeout=10)
print("ALL OK" if ok else "FAILED")
sys.exit(0 if ok else 1)
