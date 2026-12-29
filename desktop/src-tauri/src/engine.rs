use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

fn log(msg: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(crate::settings::debug_log_path())
    {
        let _ = writeln!(
            f,
            "{} {msg}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0)
        );
    }
}

/// Long-running faster-whisper sidecar. Requests are serialized by the caller
/// (an external Mutex in AppState), matching the engine's single-threaded loop.
/// A background reader thread feeds responses into a channel so call() can
/// enforce a timeout instead of blocking forever on a dead engine.
pub struct EngineClient {
    _child: Child,
    stdin: ChildStdin,
    rx: Receiver<(u64, Result<Value, String>)>,
    notify_rx: Receiver<Value>,
    next_id: u64,
    timeout: Duration,
}

impl EngineClient {
    /// Resolve and spawn the engine process.
    /// 1) bundled `engine/OpenTranscribe-engine.exe` next to the current exe (production)
    /// 2) settings.engine_python + settings.engine_script (development)
    pub fn spawn(
        python: Option<&str>,
        script: Option<&str>,
        model_storage_dir: Option<&str>,
    ) -> Result<EngineClient, String> {
        // On a fresh install `_internal` is unpacked in the background; wait
        // here (on the engine-spawn worker) before launching the engine exe.
        crate::engine_runtime::wait_ready(Duration::from_secs(180))?;
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()));
        // Bundled engine: `engine\OpenTranscribe-engine.exe` next to the exe, or
        // the PyInstaller output inside `engine\dist\OpenTranscribe-engine\`.
        // The legacy boltun-engine paths are kept as a fallback for existing builds.
        let bundled = exe_dir.as_ref().and_then(|d| {
            [
                d.join("engine").join("OpenTranscribe-engine.exe"),
                d.join("engine")
                    .join("dist")
                    .join("OpenTranscribe-engine")
                    .join("OpenTranscribe-engine.exe"),
                d.join("engine").join("boltun-engine.exe"),
                d.join("engine")
                    .join("dist")
                    .join("boltun-engine")
                    .join("boltun-engine.exe"),
            ]
            .into_iter()
            .find(|p| p.exists())
        });

        let mut cmd = if let Some(p) = bundled {
            let mut c = Command::new(&p);
            c.current_dir(p.parent().unwrap());
            c
        } else if let (Some(py), Some(sc)) = (python, script) {
            let mut c = Command::new(py);
            c.arg(sc);
            c.current_dir(
                std::path::Path::new(sc)
                    .parent()
                    .map(|d| d.to_path_buf())
                    .unwrap_or_else(|| std::env::current_dir().unwrap_or_default()),
            );
            c
        } else {
            return Err(
                "Engine not found: no bundled engine exe and no engine_python/engine_script configured"
                    .into(),
            );
        };

        // Route model downloads to the storage dir if configured.
        if let Some(dir) = model_storage_dir {
            cmd.env("HF_HUB_CACHE", std::path::Path::new(dir).join("hub"))
                .env("HF_HOME", dir);
        }

        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        // Never show a console window for the engine on Windows.
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }

        let mut child = cmd.spawn().map_err(|e| format!("engine spawn: {e}"))?;
        let stdin = child.stdin.take().ok_or("engine stdin")?;
        let stdout = child.stdout.take().ok_or("engine stdout")?;
        let (notify_tx, notify_rx) = mpsc::channel();
        let rx = Self::spawn_reader(stdout, notify_tx);
        log("engine spawned");
        Ok(EngineClient {
            _child: child,
            stdin,
            rx,
            notify_rx,
            next_id: 0,
            timeout: Duration::from_secs(60),
        })
    }

    fn spawn_reader(stdout: ChildStdout, notify_tx: mpsc::Sender<Value>) -> Receiver<(u64, Result<Value, String>)> {
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                let line = match line {
                    Ok(l) => l,
                    Err(e) => {
                        let _ = tx.send((0, Err(format!("engine dead: read error {e}"))));
                        break;
                    }
                };
                match serde_json::from_str::<Value>(&line) {
                    Ok(v) => {
                        let id = v.get("id").and_then(Value::as_u64).unwrap_or(0);
                        if v.get("event").and_then(Value::as_str) == Some("error") {
                            let msg = v["message"]
                                .as_str()
                                .unwrap_or("engine error")
                                .to_string();
                            let _ = tx.send((id, Err(format!("engine error: {msg}"))));
                        } else if id == 0 {
                            // Unsolicited event (no request id) — forward to notify channel.
                            let _ = notify_tx.send(v);
                        } else {
                            let _ = tx.send((id, Ok(v)));
                        }
                    }
                    Err(e) => {
                        let _ = tx.send((0, Err(format!("engine bad json: {e}"))));
                    }
                }
            }
            let _ = tx.send((0, Err("engine dead: stdout closed".into())));
        });
        rx
    }

    pub fn set_timeout(&mut self, t: Duration) {
        self.timeout = t;
    }

    pub fn call(&mut self, req: &mut Value) -> Result<Value, String> {
        self.call_with_timeout(req, self.timeout)
    }

    pub fn call_with_timeout(&mut self, req: &mut Value, timeout: Duration) -> Result<Value, String> {
        self.next_id += 1;
        let rid = self.next_id;
        req["id"] = json!(rid);
        let line = serde_json::to_string(req).map_err(|e| e.to_string())?;
        self.stdin
            .write_all(line.as_bytes())
            .map_err(|e| format!("engine write: {e}"))?;
        self.stdin.write_all(b"\n").map_err(|e| e.to_string())?;
        self.stdin.flush().map_err(|e| e.to_string())?;

        let t0 = Instant::now();
        loop {
            let left = timeout.saturating_sub(t0.elapsed());
            let msg = self.rx.recv_timeout(left).map_err(|_| {
                format!(
                    "engine timeout after {}ms (request id={})",
                    t0.elapsed().as_millis(),
                    rid
                )
            })?;
            let (id, res) = msg;
            if id == rid {
                log(&format!(
                    "engine_call id={} done in {}ms ({}",
                    rid,
                    t0.elapsed().as_millis(),
                    if res.is_ok() { "ok" } else { "err" }
                ));
                return res;
            }
        }
    }

    pub fn take_notify_rx(&mut self) -> Option<mpsc::Receiver<Value>> {
        // We can't actually move out of self, so swap with an unused channel.
        let (_dummy_tx, dummy_rx) = mpsc::channel();
        let rx = std::mem::replace(&mut self.notify_rx, dummy_rx);
        // dummy_rx is returned if nobody called take_notify_rx
        Some(rx)
    }

    pub fn shutdown(&mut self) {
        let _ = self.call(&mut json!({"cmd": "shutdown"}));
    }
}
