"""Post-deploy engine sanity check: must respond to ping AND to the
download_model command (the stale engine that broke file transcription for
two days answered 'unknown command: download_model'; any regressions are
caught here so Build.bat fails loudly instead of silently shipping a broken
engine)."""

import json
import subprocess
import sys

exe, local_dir = sys.argv[1], sys.argv[2]


def call(cmd):
    p = subprocess.Popen(
        [exe],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
        encoding="utf-8",
    )
    p.stdin.write(json.dumps(cmd) + "\n")
    p.stdin.flush()
    line = p.stdout.readline()
    p.stdin.write(json.dumps({"id": "-1", "cmd": "shutdown"}) + "\n")
    p.stdin.flush()
    p.wait(timeout=30)
    try:
        return json.loads(line or "{}")
    except Exception:
        return {"event": "unparseable"}


ping = call({"id": "1", "cmd": "ping"})
dm = call({"id": "2", "cmd": "download_model", "model_path": local_dir})
print("verify_engine: ping=%s download_model=%s" % (ping.get("event"), dm.get("event")))
ok = ping.get("event") == "pong" and dm.get("event") == "downloaded"
sys.exit(0 if ok else 1)