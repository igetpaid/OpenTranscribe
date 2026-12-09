use crate::audio::{self, CaptureState};
use crate::engine::EngineClient;
use crate::history::{HistoryEntry, HistoryStore, now_unix};
use crate::models;
use crate::settings::{self, Settings};
use base64::Engine as _;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Instant;
use tauri::{AppHandle, Emitter, Manager};

pub struct ActiveRecording {
    pub capture: Arc<Mutex<CaptureState>>,
    pub stop: Arc<AtomicBool>,
    pub mode: String,
    pub trigger: String,
    pub count: u64,
    pub started_at: Instant,
}

/// A running "Live" session: continuous mic capture with streaming text output.
pub struct ActiveLive {
    pub capture: Arc<Mutex<CaptureState>>,
    pub stop: Arc<AtomicBool>,
    pub mic: String,
    /// Explicit values from the local API. `None` keeps the app settings.
    pub pause_sec: Option<f64>,
    pub paragraph: Option<bool>,
    pub language: String,
}

/// Live microphone level monitor used by the Mic settings tab. Independent of
/// both recording and transcription. The monitor thread holds its own clones of
/// capture/stop; the struct only needs `stop` to cancel it.
pub struct MicMonitor {
    pub stop: Arc<AtomicBool>,
}

#[derive(Clone, Debug)]
pub struct LoadedModel {
    pub model_path: String,
    pub device: String,
    pub compute_type: String,
}

#[derive(Clone, Debug)]
pub struct GpuInfo {
    pub name: String,
    pub vendor: String,
    pub vram_mb: u64,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct SystemInfo {
    pub gpu_name: String,
    pub gpu_vendor: String,
    pub vram_mb: u64,
    pub ram_mb: u64,
}

impl GpuInfo {
    pub fn cpu() -> GpuInfo {
        GpuInfo { name: "CPU".into(), vendor: "CPU".into(), vram_mb: 0 }
    }
    pub fn is_nvidia(&self) -> bool {
        self.vendor == "NVIDIA"
    }
    /// Display label, e.g. "NVIDIA GeForce RTX 2060 SUPER (8 ГБ)".
    pub fn label(&self) -> String {
        if self.vram_mb > 0 {
            format!("{} ({} ГБ)", self.name, self.vram_mb / 1024)
        } else {
            self.name.clone()
        }
    }
}

pub fn detect_system_info() -> SystemInfo {
    let gpu = detect_gpu();
    let ram_mb = detect_ram_mb();
    SystemInfo {
        gpu_name: gpu.name,
        gpu_vendor: gpu.vendor,
        vram_mb: gpu.vram_mb,
        ram_mb,
    }
}

fn detect_ram_mb() -> u64 {
    #[cfg(windows)]
    {
        #[repr(C)]
        #[allow(non_snake_case)]
        struct MEMORYSTATUSEX {
            dwLength: u32,
            dwMemoryLoad: u32,
            ullTotalPhys: u64,
            ullAvailPhys: u64,
            ullTotalPageFile: u64,
            ullAvailPageFile: u64,
            ullTotalVirtual: u64,
            ullAvailVirtual: u64,
            ullAvailExtendedVirtual: u64,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GlobalMemoryStatusEx(lpBuffer: *mut MEMORYSTATUSEX) -> i32;
        }
        unsafe {
            let mut ms: MEMORYSTATUSEX = std::mem::zeroed();
            ms.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
            if GlobalMemoryStatusEx(&mut ms) != 0 {
                return ms.ullTotalPhys / 1048576;
            }
        }
    }
    0
}

pub struct AppState {
    pub settings: Mutex<Settings>,
    pub history: Mutex<HistoryStore>,
    pub engine: Mutex<Option<EngineClient>>,
    pub loaded: Mutex<Option<LoadedModel>>,
    pub recording: Mutex<Option<ActiveRecording>>,
    pub live: Mutex<Option<ActiveLive>>,
    /// Separate Nemotron Live session — the old Whisper path stays untouched.
    pub neo_live: Mutex<Option<crate::neo::ActiveNeoLive>>,
    /// Text accumulated by the current live session (also used to hydrate a
    /// popped-out window).
    pub live_text: Mutex<String>,
    /// While a live session runs without dictation, global hotkeys are ignored.
    pub live_block_hotkeys: AtomicBool,
    /// Set by «Clear text» so the running recognition thread also drops the
    /// transcript it has accumulated internally.
    pub live_reset: AtomicBool,
    pub mic_monitor: Mutex<Option<MicMonitor>>,
    pub session_id: u64,
    pub session_count: Mutex<u64>,
    pub gpu: Mutex<GpuInfo>,
    pub loading_model: AtomicBool,
    pub next_id: AtomicU64,
    /// Channel for unsolicited engine events (model_progress etc.)
    pub engine_notify_rx: Mutex<Option<mpsc::Receiver<Value>>>,
    /// Active file transcription subprocess (for cancellation).
    pub transcription_cancel: Mutex<Option<std::path::PathBuf>>,
    /// Resolved Python path used by the engine (shared with transcribe_file.py).
    pub python_path: Mutex<Option<std::path::PathBuf>>,
    /// When true, global shortcuts are ignored (hotkey capture in settings UI).
    pub capture_mode: AtomicBool,
}

impl AppState {
    pub fn new() -> Arc<AppState> {
        settings::migrate_from_legacy();
        let session_id = now_unix();
        Arc::new(AppState {
            settings: Mutex::new(settings::load_settings()),
            history: Mutex::new(HistoryStore::load()),
            engine: Mutex::new(None),
            loaded: Mutex::new(None),
            recording: Mutex::new(None),
            live: Mutex::new(None),
            neo_live: Mutex::new(None),
            live_text: Mutex::new(String::new()),
            live_block_hotkeys: AtomicBool::new(false),
            live_reset: AtomicBool::new(false),
            mic_monitor: Mutex::new(None),
            session_id,
            session_count: Mutex::new(0),
            gpu: Mutex::new(detect_gpu()),
            loading_model: AtomicBool::new(false),
            next_id: AtomicU64::new(0),
            engine_notify_rx: Mutex::new(None),
            transcription_cancel: Mutex::new(None),
            python_path: Mutex::new(None),
            capture_mode: AtomicBool::new(false),
        })
    }

    pub fn new_id(&self) -> String {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        format!(
            "{}_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_micros())
                .unwrap_or(0),
            id
        )
    }

    pub fn is_recording(&self) -> bool {
        self.recording.lock().unwrap().is_some()
    }

    /// Run a closure with exclusive access to the engine, spawning it on demand.
    /// If the engine dies or times out mid-call, respawn it once and retry.
    pub fn engine_call<F, R>(&self, f: F) -> Result<R, String>
    where
        F: FnMut(&mut EngineClient) -> Result<R, String>,
    {
        self.engine_call_inner(std::time::Duration::from_secs(60), f)
    }

    /// Variant with a long timeout — used for the first model load, when the
    /// engine has to download the weights from HuggingFace (hf_xet) first.
    pub fn engine_call_long<F, R>(&self, f: F) -> Result<R, String>
    where
        F: FnMut(&mut EngineClient) -> Result<R, String>,
    {
        self.engine_call_inner(std::time::Duration::from_secs(30 * 60), f)
    }

    fn engine_call_inner<F, R>(&self, timeout: std::time::Duration, mut f: F) -> Result<R, String>
    where
        F: FnMut(&mut EngineClient) -> Result<R, String>,
    {
        let mut guard = self.engine.lock().unwrap();
        if guard.is_none() {
            self.spawn_engine(&mut guard)?;
        }
        guard.as_mut().unwrap().set_timeout(timeout);
        let first = f(guard.as_mut().unwrap());
        if let Err(e) = &first {
            if Self::engine_dead(e) {
                dbg(&format!("engine_call: engine dead ({e}), respawning"));
                *guard = None;
                self.loaded.lock().unwrap().take();
                self.spawn_engine(&mut guard)?;
                guard.as_mut().unwrap().set_timeout(timeout);
                return f(guard.as_mut().unwrap());
            }
        }
        first
    }

    fn engine_dead(msg: &str) -> bool {
        ["engine dead", "engine timeout", "engine write", "engine spawn"]
            .iter()
            .any(|k| msg.contains(k))
    }

    fn spawn_engine(&self, guard: &mut Option<EngineClient>) -> Result<(), String> {
        let (py, sc, storage) = {
            let s = self.settings.lock().unwrap();
            (
                s.engine_python.clone(),
                s.engine_script.clone(),
                s.effective_model_storage_dir(),
            )
        };
        let mut client = EngineClient::spawn(py.as_deref(), sc.as_deref(), storage.as_deref())?;
        // Extract the notification channel and store it on AppState.
        if let Some(rx) = client.take_notify_rx() {
            *self.engine_notify_rx.lock().unwrap() = Some(rx);
        }
        // Save the Python path used by the engine for transcribe_file.py sync.
        if let Some(ref p) = py {
            *self.python_path.lock().unwrap() = Some(std::path::PathBuf::from(p));
        }
        *guard = Some(client);
        Ok(())
    }

    /// Make sure the configured model is loaded; returns display name on success.
    pub fn ensure_loaded(&self) -> Result<String, String> {
        let model = self.settings.lock().unwrap().model.clone();
        self.ensure_loaded_for(&model)
    }

    /// Like `ensure_loaded`, but for an explicit model name (used by realtime
    /// recognition, which may use a different model than the final one).
    pub fn ensure_loaded_for(&self, model: &str) -> Result<String, String> {
        let (model, storage, device, compute_type) = {
            let s = self.settings.lock().unwrap();
            (
                model.to_string(),
                s.effective_model_storage_dir(),
                s.device.clone(),
                s.compute_type.clone(),
            )
        };
        // Online transcription needs no local model.
        if models::is_groq(&model) {
            return Ok(model);
        }
        let model_path = models::resolve_model_path(&model, storage.as_deref());
        let dev = if device == "auto" { "auto" } else { device.as_str() };
        let ct = if compute_type == "auto" {
            "auto"
        } else {
            compute_type.as_str()
        };

        let mut loaded = self.loaded.lock().unwrap();
        let need_load = match &*loaded {
            Some(l) => l.model_path != model_path || l.device != device || l.compute_type != compute_type,
            None => true,
        };
        if need_load {
            self.loading_model.store(true, Ordering::SeqCst);
            let res = self.engine_call_long(|e| {
                e.call(&mut json!({
                    "cmd": "load",
                    "model_path": model_path,
                    "device": dev,
                    "compute_type": ct,
                }))
            });
            self.loading_model.store(false, Ordering::SeqCst);
            res?;
            *loaded = Some(LoadedModel {
                model_path: model_path.clone(),
                device: dev.to_string(),
                compute_type: ct.to_string(),
            });
        }
        Ok(model)
    }
}

/// GPU detection from the Windows display-adapter registry keys
/// (HKLM\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-...}\0000..) —
/// no nvidia-smi dependency. Picks the best adapter: NVIDIA > AMD > Intel,
/// then by VRAM size.
pub fn detect_gpu() -> GpuInfo {
    #[cfg(windows)]
    {
        registry_gpu()
    }
    #[cfg(not(windows))]
    {
        GpuInfo::cpu()
    }
}

#[cfg(windows)]
fn registry_gpu() -> GpuInfo {
    use windows_sys::Win32::System::Registry::*;

    const GPU_CLASS: &str =
        r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";

    fn vendor_from_id(mdid: &str) -> String {
        let m = mdid.to_lowercase();
        if m.contains("ven_10de") {
            "NVIDIA".into()
        } else if m.contains("ven_1002") {
            "AMD".into()
        } else if m.contains("ven_8086") {
            "Intel".into()
        } else if m.contains("ven_1414") {
            "CPU".into()
        } else {
            "unknown".into()
        }
    }

    fn rank(v: &str) -> i32 {
        match v {
            "NVIDIA" => 3,
            "AMD" => 2,
            "Intel" => 1,
            _ => 0,
        }
    }

    unsafe fn query_string(hk: HKEY, value: &str) -> Option<String> {
        let v_w: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
        let mut size: u32 = 0;
        let mut ty: u32 = 0;
        if RegQueryValueExW(
            hk,
            v_w.as_ptr(),
            std::ptr::null_mut(),
            &mut ty,
            std::ptr::null_mut(),
            &mut size,
        ) != 0
            || size == 0
        {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        if RegQueryValueExW(
            hk,
            v_w.as_ptr(),
            std::ptr::null_mut(),
            &mut ty,
            buf.as_mut_ptr(),
            &mut size,
        ) != 0
        {
            return None;
        }
        let u16s: Vec<u16> = buf
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        Some(
            String::from_utf16_lossy(&u16s)
                .trim_end_matches('\0')
                .to_string(),
        )
    }

    unsafe fn query_u64(hk: HKEY, value: &str) -> u64 {
        let v_w: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
        let mut size: u32 = 0;
        let mut ty: u32 = 0;
        if RegQueryValueExW(
            hk,
            v_w.as_ptr(),
            std::ptr::null_mut(),
            &mut ty,
            std::ptr::null_mut(),
            &mut size,
        ) != 0
            || size < 8
        {
            return 0;
        }
        let mut buf = vec![0u8; size as usize];
        if RegQueryValueExW(
            hk,
            v_w.as_ptr(),
            std::ptr::null_mut(),
            &mut ty,
            buf.as_mut_ptr(),
            &mut size,
        ) != 0
        {
            return 0;
        }
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&buf[..8]);
        u64::from_le_bytes(bytes)
    }

    fn read_adapter(parent: HKEY, sub: &str) -> Option<GpuInfo> {
        unsafe {
            let sub_w: Vec<u16> = sub.encode_utf16().chain(Some(0)).collect();
            let mut hk: HKEY = std::ptr::null_mut();
            if RegOpenKeyExW(parent, sub_w.as_ptr(), 0, KEY_READ, &mut hk) != 0 || hk.is_null() {
                return None;
            }
            let name = query_string(hk, "DriverDesc").unwrap_or_default();
            let mdid = query_string(hk, "MatchingDeviceId").unwrap_or_default();
            let vram = query_u64(hk, "HardwareInformation.qwMemorySize");
            RegCloseKey(hk);
            let name = name.trim().to_string();
            if name.is_empty() || name.contains("Basic Display") || name.contains("Microsoft") {
                return None;
            }
            Some(GpuInfo {
                name,
                vendor: vendor_from_id(&mdid),
                vram_mb: vram / 1048576,
            })
        }
    }

    unsafe {
        let key_w: Vec<u16> = GPU_CLASS.encode_utf16().chain(Some(0)).collect();
        let mut root: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, key_w.as_ptr(), 0, KEY_READ, &mut root) != 0
            || root.is_null()
        {
            return GpuInfo::cpu();
        }
        let mut best: Option<GpuInfo> = None;
        let mut i: u32 = 0;
        loop {
            let mut name = [0u16; 256];
            let mut name_len = name.len() as u32;
            let rc = RegEnumKeyExW(
                root,
                i,
                name.as_mut_ptr(),
                &mut name_len,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            if rc != 0 {
                break;
            }
            i += 1;
            let sub = String::from_utf16_lossy(&name[..name_len as usize]);
            if let Some(info) = read_adapter(root, &sub) {
                let better = match &best {
                    None => true,
                    Some(b) => {
                        let ra = rank(&info.vendor);
                        let rb = rank(&b.vendor);
                        if ra != rb {
                            ra > rb
                        } else {
                            info.vram_mb > b.vram_mb
                        }
                    }
                };
                if better {
                    best = Some(info);
                }
            }
        }
        RegCloseKey(root);
        best.unwrap_or_else(GpuInfo::cpu)
    }
}

pub fn emit(app: &AppHandle, event: &str, payload: Value) {
    let _ = app.emit(event, payload);
}

/// Place the overlay window at the bottom-center of `mon`.
fn position_overlay_on(app: &AppHandle, mon: &tauri::Monitor) {
    if let Some(w) = app.get_webview_window("overlay") {
        let pos = mon.position();
        let sz = mon.size();
        let ww = w.outer_size().ok().unwrap_or_default();
        let x = pos.x as i32 + (sz.width as i32 - ww.width as i32) / 2;
        let y = pos.y as i32 + sz.height as i32 - ww.height as i32 - 60;
        let _ = w.set_position(tauri::LogicalPosition::new(x, y));
    }
}

/// Monitor to show the overlay on: the one under the cursor (the monitor the
/// user is actually working on) falling back to the primary monitor.
fn overlay_target_monitor(app: &AppHandle) -> Option<tauri::Monitor> {
    if let Ok(pos) = app.cursor_position() {
        if let Ok(Some(mon)) = app.monitor_from_point(pos.x, pos.y) {
            return Some(mon);
        }
    }
    app.primary_monitor().ok().flatten()
}

/// Move the overlay to the monitor under the cursor (used in "follow_cursor"
/// mode while recording). `last` remembers the monitor we're currently on so
/// we only reposition when it actually changes.
pub fn follow_overlay(app: &AppHandle, last: &mut Option<(i32, i32)>) {
    let follow = {
        let st = app.state::<Arc<AppState>>();
        let s = st.settings.lock().unwrap();
        s.overlay_position == "follow_cursor"
    };
    if !follow {
        return;
    }
    let mon = match overlay_target_monitor(app) {
        Some(m) => m,
        None => return,
    };
    let pos = mon.position();
    let key = (pos.x, pos.y);
    if *last == Some(key) {
        return;
    }
    position_overlay_on(app, &mon);
    *last = Some(key);
}

pub fn show_overlay(app: &AppHandle, show: bool) {
    let show = show
        && {
            let st = app.state::<Arc<AppState>>();
            let v = st.settings.lock().unwrap().show_overlay;
            v
        };
    if let Some(w) = app.get_webview_window("overlay") {
        if show {
            // The overlay is a purely visual layer: clicks, selection and the
            // cursor must pass straight through to the window underneath.
            let _ = w.set_ignore_cursor_events(true);
            if let Some(mon) = overlay_target_monitor(app) {
                position_overlay_on(app, &mon);
            }
            let _ = w.show();
            let _ = w.set_always_on_top(true);
        } else {
            let _ = w.hide();
        }
    }
}

pub fn start_recording(app: &AppHandle, mode: &str, trigger: &str) -> Result<(), String> {
    let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();
    {
        let mut rec = state.recording.lock().unwrap();
        if rec.is_some() {
            return Ok(());
        }
        let capture = Arc::new(Mutex::new(CaptureState::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let mut count = state.session_count.lock().unwrap();
        *count += 1;
        let c = *count;
        *rec = Some(ActiveRecording {
            capture: capture.clone(),
            stop: stop.clone(),
            mode: mode.to_string(),
            trigger: trigger.to_string(),
            count: c,
            started_at: Instant::now(),
        });
    }

    emit(app, "recording-state", json!({"recording": true, "mode": mode, "trigger": trigger}));
    emit(app, "engine-state", json!({"state": "listening"}));
    show_overlay(app, true);

    let app2 = app.clone();
    let state2 = state.clone();
    std::thread::spawn(move || recording_thread(state2, app2));
    Ok(())
}

/// Signal the recording thread to stop; finalization happens async there.
/// The UI state flips to "transcribing" IMMEDIATELY (synchronously in the
/// command thread) so the button/overlay don't keep showing "start speaking"
/// for the seconds the recording thread may still be busy in an engine call.
pub fn stop_recording(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    let rec = state.recording.lock().unwrap();
    if let Some(r) = &*rec {
        r.stop.store(true, Ordering::SeqCst);
        // Freeze the buffer at the moment of cancel: whatever was captured
        // AFTER the cancel click (the mic keeps feeding a bit while an interim
        // engine call finishes) must not appear in the final transcript.
        let mut cap = r.capture.lock().unwrap();
        cap.frozen_len = Some(cap.pcm16.len());
    }
    if rec.is_some() {
        let (mode, trigger) = match &*rec {
            Some(r) => (r.mode.clone(), r.trigger.clone()),
            None => return,
        };
        drop(rec);
        emit(app, "recording-state", json!({"recording": false, "mode": mode, "trigger": trigger}));
        emit(app, "engine-state", json!({"state": "transcribing"}));
    }
}

// ── Live tab: continuous recognition with streaming text output ────────

pub fn live_state(state: &Arc<AppState>) -> Value {
    let active = state.live.lock().unwrap().is_some();
    json!({
        "active": active,
        "text": state.live_text.lock().unwrap().clone(),
    })
}

pub fn start_live(app: &AppHandle, mic: String, keep_dictation: bool) -> Result<(), String> {
    let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();
    {
        let mut live = state.live.lock().unwrap();
        if live.is_some() {
            return Ok(());
        }
        if state.is_recording() {
            return Err("Сначала остановите обычную запись с микрофона".into());
        }
        let capture = Arc::new(Mutex::new(CaptureState::default()));
        let stop = Arc::new(AtomicBool::new(false));
        *live = Some(ActiveLive {
            capture: capture.clone(),
            stop: stop.clone(),
            mic: mic.clone(),
            pause_sec: None,
            paragraph: None,
            language: String::new(),
        });
        state.live_text.lock().unwrap().clear();
        state.live_reset.store(false, Ordering::SeqCst);
        // When dictation is disabled, hotkeys must not steal the model mid-session.
        state.live_block_hotkeys.store(!keep_dictation, Ordering::SeqCst);
    }
    emit(app, "live-state", json!({"active": true, "phase": "starting"}));
    let app2 = app.clone();
    let state2 = state.clone();
    std::thread::spawn(move || live_thread(state2, app2, mic, keep_dictation, None, String::new()));
    Ok(())
}

/// Old Whisper Live path with the model and language chosen in the Live tab.
/// The original `start_live` above is untouched: it passes no override and so
/// keeps using realtime_model / transcribe_model exactly as before.
pub fn start_live_selected(
    app: &AppHandle,
    mic: String,
    keep_dictation: bool,
    model: String,
    language: String,
) -> Result<(), String> {
    let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();
    {
        let mut live = state.live.lock().unwrap();
        if live.is_some() {
            return Ok(());
        }
        if state.is_recording() {
            return Err("Сначала остановите обычную запись с микрофона".into());
        }
        let capture = Arc::new(Mutex::new(CaptureState::default()));
        let stop = Arc::new(AtomicBool::new(false));
        *live = Some(ActiveLive {
            capture: capture.clone(),
            stop: stop.clone(),
            mic: mic.clone(),
            pause_sec: None,
            paragraph: None,
            language: language.clone(),
        });
        state.live_text.lock().unwrap().clear();
        state.live_reset.store(false, Ordering::SeqCst);
        state.live_block_hotkeys.store(!keep_dictation, Ordering::SeqCst);
    }
    emit(app, "live-state", json!({"active": true, "phase": "starting"}));
    let app2 = app.clone();
    let state2 = state.clone();
    std::thread::spawn(move || live_thread(state2, app2, mic, keep_dictation, Some(model), language));
    Ok(())
}

/// Full-parameter Whisper Live start used by the local API. Existing UI
/// commands keep calling `start_live` / `start_live_selected` unchanged.
pub fn start_live_api(
    app: &AppHandle,
    mic: String,
    keep_dictation: bool,
    model: String,
    language: String,
    pause_sec: Option<f64>,
    paragraph: Option<bool>,
) -> Result<(), String> {
    let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();
    {
        let mut live = state.live.lock().unwrap();
        if live.is_some() {
            return Ok(());
        }
        if state.is_recording() {
            return Err("Сначала остановите обычную запись с микрофона".into());
        }
        let capture = Arc::new(Mutex::new(CaptureState::default()));
        let stop = Arc::new(AtomicBool::new(false));
        *live = Some(ActiveLive {
            capture: capture.clone(),
            stop: stop.clone(),
            mic: mic.clone(),
            pause_sec,
            paragraph,
            language: language.clone(),
        });
        state.live_text.lock().unwrap().clear();
        state.live_reset.store(false, Ordering::SeqCst);
        state.live_block_hotkeys.store(!keep_dictation, Ordering::SeqCst);
    }
    emit(app, "live-state", json!({"active": true, "phase": "starting"}));
    let app2 = app.clone();
    let state2 = state.clone();
    std::thread::spawn(move || live_thread(state2, app2, mic, keep_dictation, Some(model), language));
    Ok(())
}

/// Clear the authoritative transcript. Without this, the recognition thread
/// would keep its own `full` buffer and restore the cleared text on the next
/// phrase. Safe to call while the session is running or stopped.
pub fn clear_live_text(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    state.live_text.lock().unwrap().clear();
    state.live_reset.store(true, Ordering::SeqCst);
    emit(app, "live-text", json!({"text": "", "delta": ""}));
    emit(app, "live-state", json!({"text": ""}));
}

pub fn stop_live(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    if let Some(live) = state.live.lock().unwrap().as_ref() {
        live.stop.store(true, Ordering::SeqCst);
    }
    state.live_block_hotkeys.store(false, Ordering::SeqCst);
    emit(app, "live-state", json!({"active": false, "phase": "stopping"}));
}

/// Append one finished phrase to the live transcript. Phrases are separated
/// by a space, or by a blank line when a pause created a new paragraph.
pub(crate) fn append_live_sentence(
    app: &AppHandle,
    state: &Arc<AppState>,
    full: &mut String,
    text: &str,
    hard_break: bool,
) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    // Honour «Clear text» even if it happened after this chunk was captured.
    if state.live_reset.swap(false, Ordering::SeqCst) {
        full.clear();
    }
    if !full.is_empty() {
        if hard_break {
            if !full.ends_with("\n\n") {
                full.push_str("\n\n");
            }
        } else if !full.ends_with(' ') && !full.ends_with('\n') {
            full.push(' ');
        }
    }
    full.push_str(text);
    *state.live_text.lock().unwrap() = full.clone();
    emit(app, "live-text", json!({"text": full.clone(), "delta": text}));
}

/// One recognition pass over a short PCM tail, using the model chosen for the
/// live session (file model when dictation must stay available, mic model
/// otherwise). Transcribes only — translation is a separate final step.
fn run_live_chunk(
    state: &Arc<AppState>,
    pcm: &[i16],
    model: &str,
    language: &str,
) -> Result<String, String> {
    if model.trim().is_empty() || models::is_groq(model) {
        return Ok(String::new());
    }
    state.ensure_loaded_for(model)?;
    let bytes: Vec<u8> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    let (hotwords, initial_prompt, rec) = {
        let s = state.settings.lock().unwrap();
        (s.hotwords.clone(), s.initial_prompt.clone(), s.recognition_json())
    };
    let ip = if initial_prompt.trim().is_empty() {
        Value::Null
    } else {
        json!(initial_prompt)
    };
    state.engine_call(|e| {
        let mut payload = json!({
            "cmd": "transcribe_pcm16",
            "pcm_base64": b64,
            "sample_rate": 16000,
            "language": if language.is_empty() { Value::Null } else { json!(language) },
            "hotwords": hotwords,
            "initial_prompt": ip,
            "vad_filter": rec["vad_enabled"].as_bool().unwrap_or(true),
            "task": "transcribe",
        });
        for (k, v) in rec.as_object().unwrap_or(&serde_json::Map::new()) {
            payload[k] = v.clone();
        }
        // Live chunks are independent: conditioning on a previous chunk makes
        // Whisper repeat the tail of the previous phrase. Short/noisy chunks
        // also invite Whisper's classic hallucinations, so be stricter here.
        payload["condition_on_previous_text"] = json!(false);
        payload["no_speech_threshold"] = json!(0.8);
        payload["compression_ratio_threshold"] = json!(2.0);
        let res = e.call(&mut payload)?;
        if res.get("event").and_then(Value::as_str) == Some("error") {
            return Err(res["message"].as_str().unwrap_or("engine error").to_string());
        }
        Ok(res["text"].as_str().unwrap_or("").trim().to_string())
    })
}

/// Near-silent Whisper chunks sometimes produce kana or emoji (e.g. «うーん…»).
/// Russian/English speech always contains Latin or Cyrillic letters, so a chunk
/// with none of them is a hallucination and must never reach the transcript.
fn plausible_live_text(text: &str) -> bool {
    text.chars()
        .filter(|c| {
            c.is_alphabetic()
                && (c.is_ascii_alphabetic() || ('\u{0400}'..='\u{04ff}').contains(c))
        })
        .count()
        >= 2
}

/// Take everything captured since the last recognition pass and transcribe it.
/// Chunks NEVER overlap: this is what removes the "every phrase is duplicated"
/// bug of the earlier sliding-window approach.
fn live_transcribe_pending(
    state: &Arc<AppState>,
    capture: &Arc<Mutex<CaptureState>>,
    consumed: &mut usize,
    model: &str,
    language: &str,
) -> Result<Option<String>, String> {
    let mut chunk = {
        let mut c = capture.lock().unwrap();
        let end = c.pcm16.len();
        if *consumed >= end {
            return Ok(None);
        }
        let v = c.pcm16[*consumed..end].to_vec();
        c.pcm16.clear();
        *consumed = 0;
        v
    };
    // Below ~1 s Whisper has no context and invents text; never feed it such
    // a short buffer (this is where the stray Japanese characters came from).
    if chunk.len() < 16_000 {
        return Ok(None);
    }
    audio::trim_trailing_silence(&mut chunk);
    if chunk.len() < 12_000 {
        return Ok(None);
    }
    audio::normalize_pcm16(&mut chunk);
    let text = run_live_chunk(state, &chunk, model, language)?;
    Ok(if plausible_live_text(&text) { Some(text) } else { None })
}

fn live_thread(
    state: Arc<AppState>,
    app: AppHandle,
    source: String,
    keep_dictation: bool,
    model_override: Option<String>,
    language_override: String,
) {
    let (capture, stop, pause_override, paragraph_override, active_language) = {
        let live = state.live.lock().unwrap();
        let l = live.as_ref().unwrap();
        (
            l.capture.clone(),
            l.stop.clone(),
            l.pause_sec,
            l.paragraph,
            l.language.clone(),
        )
    };

    let system = source == "__system__";
    let both = source == "__both__";
    let mic_name = if system { "" } else { source.as_str() };

    // `__system__` = WASAPI loopback (everything the PC plays), `__both__` =
    // microphone + loopback into the same 16 kHz mono buffer.
    let recorder = if system {
        None
    } else {
        match audio::start_recorder(
            if mic_name.is_empty() { None } else { Some(mic_name) },
            capture.clone(),
        ) {
            Ok(r) => Some(r),
            Err(e) => {
                let error = format!("микрофон недоступен: {e}");
                state.live.lock().unwrap().take();
                state.live_block_hotkeys.store(false, Ordering::SeqCst);
                emit(&app, "live-state", json!({"active": false, "phase": "error", "error": error}));
                return;
            }
        }
    };
    let loopback = if system || both {
        match crate::audio_loopback::start_loopback(capture.clone()) {
            Ok(g) => Some(g),
            Err(e) => {
                drop(recorder);
                state.live.lock().unwrap().take();
                state.live_block_hotkeys.store(false, Ordering::SeqCst);
                emit(&app, "live-state", json!({"active": false, "phase": "error", "error": e}));
                return;
            }
        }
    } else {
        None
    };

    let (model, pause_sec, paragraph, rec_language) = {
        let s = state.settings.lock().unwrap();
        (
            model_override.unwrap_or_else(|| {
                if keep_dictation { s.transcribe_model.clone() } else { s.realtime_model.clone() }
            }),
            pause_override.unwrap_or(s.live_pause_sec).max(0.2),
            paragraph_override.unwrap_or(s.live_paragraph),
            if language_override.trim().is_empty() {
                active_language
            } else {
                language_override.clone()
            },
        )
    };
    if let Err(e) = state.ensure_loaded_for(&model) {
        drop(loopback);
        drop(recorder);
        state.live.lock().unwrap().take();
        state.live_block_hotkeys.store(false, Ordering::SeqCst);
        emit(&app, "live-state", json!({"active": false, "phase": "error", "error": e}));
        return;
    }

    emit(&app, "live-state", json!({"active": true, "phase": "listening", "model": model}));

    let mut full = String::new();
    let mut consumed = 0usize;
    let mut pending_voice = false;
    let mut silence_from: Option<Instant> = Some(Instant::now());
    // A phrase boundary needs a real pause: too short and Whisper cuts words
    // mid-sentence and hallucinates on the leftover tail.
    let silence_needed_ms = if paragraph {
        (pause_sec.max(1.0) * 1000.0) as u128
    } else {
        900
    };

    while !stop.load(Ordering::SeqCst) {
        std::thread::sleep(std::time::Duration::from_millis(80));

        let level = capture.lock().unwrap().level;
        if level > 0.02 {
            pending_voice = true;
            silence_from = None;
        } else if silence_from.is_none() {
            silence_from = Some(Instant::now());
        }
        let silence_ms = silence_from.map(|t| t.elapsed().as_millis()).unwrap_or(0);
        let available = {
            let c = capture.lock().unwrap();
            c.pcm16.len().saturating_sub(consumed)
        };
        // Finalise on a pause after speech, or force a flush after ~6 s so a
        // continuous speaker still sees text without waiting for silence.
        let ready = pending_voice
            && ((silence_ms >= silence_needed_ms && available >= 20_000)
                || available >= 96_000);
        if !ready {
            continue;
        }

        let hard_break = paragraph && silence_ms >= silence_needed_ms;
        let t0 = Instant::now();
        match live_transcribe_pending(&state, &capture, &mut consumed, &model, &rec_language) {
            Ok(Some(text)) => {
                append_live_sentence(&app, &state, &mut full, &text, hard_break);
                emit(&app, "live-state", json!({"active": true, "phase": "listening"}));
            }
            Ok(None) => {
                emit(&app, "live-state", json!({"active": true, "phase": "listening"}));
            }
            Err(e) => {
                dbg(&format!("live: chunk error: {e}"));
                emit(&app, "live-state", json!({"active": true, "phase": "error", "error": e}));
            }
        }
        pending_voice = false;
        silence_from = Some(Instant::now());
        let cooldown = (t0.elapsed().as_millis() as u64).min(400);
        if cooldown > 0 {
            std::thread::sleep(std::time::Duration::from_millis(cooldown));
        }
    }

    // Flush the tail so the last phrase is not lost when the user stops.
    if let Ok(Some(text)) = live_transcribe_pending(&state, &capture, &mut consumed, &model, &rec_language) {
        append_live_sentence(&app, &state, &mut full, &text, false);
    }

    drop(loopback);
    drop(recorder);
    state.live.lock().unwrap().take();
    state.live_block_hotkeys.store(false, Ordering::SeqCst);
    emit(&app, "live-state", json!({"active": false, "phase": "stopped"}));
}

/// Start the always-on microphone level meter (Mic settings tab). Emits
/// `mic-level` { level } events every ~80ms, fully independent of the model.
pub fn start_mic_monitor(app: &AppHandle) -> Result<(), String> {
    let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();
    {
        let mut m = state.mic_monitor.lock().unwrap();
        if m.is_some() {
            return Ok(());
        }
        let capture = Arc::new(Mutex::new(CaptureState::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let mic = state.settings.lock().unwrap().microphone.clone();
        *m = Some(MicMonitor { stop: stop.clone() });
        let app2 = app.clone();
        std::thread::spawn(move || {
            let recorder = match audio::start_recorder(Some(&mic), capture.clone()) {
                Ok(r) => r,
                Err(e) => {
                    emit(&app2, "mic-level-error", json!({"error": format!("микрофон недоступен: {e}")}));
                    return;
                }
            };
            while !stop.load(Ordering::SeqCst) {
                let level = capture.lock().unwrap().level;
                emit(&app2, "mic-level", json!({"level": level}));
                std::thread::sleep(std::time::Duration::from_millis(80));
            }
            drop(recorder);
        });
    }
    Ok(())
}

pub fn stop_mic_monitor(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    let mut m = state.mic_monitor.lock().unwrap();
    if let Some(mm) = m.take() {
        mm.stop.store(true, Ordering::SeqCst);
    }
}

pub(crate) fn dbg(msg: &str) {
    eprintln!("[OpenTranscribe] {msg}");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(crate::settings::debug_log_path())
    {
        use std::io::Write;
        let _ = writeln!(f, "{} {msg}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0));
    }
}

/// Runs on its own thread: owns the cpal stream, emits waveform + interim,
/// then finalizes on stop.
fn recording_thread(state: Arc<AppState>, app: AppHandle) {
    dbg("recording_thread: start");
    let (capture, stop, mode, trigger, count) = {
        let rec = state.recording.lock().unwrap();
        let r = rec.as_ref().unwrap();
        (
            r.capture.clone(),
            r.stop.clone(),
            r.mode.clone(),
            r.trigger.clone(),
            r.count,
        )
    };

    // Determine task from trigger: hotkey_translate => translate, otherwise transcribe
    let task = if trigger == "hotkey_translate" {
        "translate".to_string()
    } else {
        "transcribe".to_string()
    };

    let mic = state.settings.lock().unwrap().microphone.clone();
    let recorder = match audio::start_recorder(Some(&mic), capture.clone()) {
        Ok(r) => r,
        Err(e) => {
            dbg(&format!("recording_thread: mic error: {e}"));
            emit(&app, "transcription-result", json!({
                "entry": null, "error": format!("микрофон недоступен: {e}")
            }));
            state.recording.lock().unwrap().take();
            emit(&app, "recording-state", json!({"recording": false, "mode": mode, "trigger": trigger}));
            emit(&app, "engine-state", json!({"state": "idle"}));
            show_overlay(&app, false);
            return;
        }
    };

    let mut next_interim = Instant::now() + std::time::Duration::from_millis(2000);
    let mut interval_ms: u64 = 800;
    let mut iter = 0u64;
    let mut interim_count = 0u64;

    // Level meter: a tiny relay thread that reads the already-computed level
    // from the audio callback (which runs on its own thread, always live) and
    // emits it to the UI. Runs in parallel with transcription so the indicator
    // never freezes while the model is busy — it is purely "current mic level".
    // It also moves the overlay after the cursor in "follow_cursor" mode.
    {
        let app_m = app.clone();
        let capture_m = capture.clone();
        let stop_m = stop.clone();
        std::thread::spawn(move || {
            let mut last_overlay: Option<(i32, i32)> = None;
            let mut next_follow = Instant::now() + std::time::Duration::from_millis(1500);
            while !stop_m.load(Ordering::SeqCst) {
                let level = capture_m.lock().unwrap().level;
                emit(&app_m, "waveform", json!({"level": level}));
                let now = Instant::now();
                if now >= next_follow {
                    next_follow = now + std::time::Duration::from_millis(1500);
                    follow_overlay(&app_m, &mut last_overlay);
                }
                std::thread::sleep(std::time::Duration::from_millis(80));
            }
        });
    }

    loop {
        if stop.load(Ordering::SeqCst) {
            dbg("recording_thread: stop flag set");
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
        iter += 1;
        if iter % 50 == 0 {
            let pcm_len = capture.lock().unwrap().pcm16.len();
            dbg(&format!("recording_thread: alive iter={iter} pcm={pcm_len}"));
        }

        let pcm_len = capture.lock().unwrap().pcm16.len();

        if Instant::now() >= next_interim && pcm_len > 4000 {
            let window = {
                let p = capture.lock().unwrap();
                let n = p.pcm16.len();
                // First interim: short ~3 s window so the user gets fast feedback
                // that recording + recognition are alive; later use a longer context.
                let tail = if interim_count == 0 { 48_000 } else { 192_000 };
                let tail = n.min(tail);
                p.pcm16[n - tail..].to_vec()
            };
            interim_count += 1;
            if !window.is_empty() {
                let mut window = window;
                audio::normalize_pcm16(&mut window);
                let t0 = Instant::now();
                match run_interim(&state, &window, &task) {
                    Ok(text) => {
                        if !text.is_empty() {
                            emit(&app, "interim", json!({"text": text}));
                        }
                    }
                    Err(e) => eprintln!("[OpenTranscribe] interim error: {e}"),
                }
                let dur = t0.elapsed().as_millis() as u64;
                interval_ms = (dur.max(300) * 2).clamp(600, 2500);
            }
            next_interim = Instant::now() + std::time::Duration::from_millis(interval_ms);
        }
    }

    // recorder dropped here => capture stream stops
    drop(recorder);
    dbg("recording_thread: recorder dropped");
    emit(&app, "recording-state", json!({"recording": false, "mode": mode, "trigger": trigger}));
    emit(&app, "engine-state", json!({"state": "transcribing"}));

    finalize(state, app, capture, count, &task);
}

fn run_interim(state: &Arc<AppState>, pcm: &[i16], _task: &str) -> Result<String, String> {
    // Online mode has no interim (partial) results — text appears once done.
    // Realtime recognition uses its dedicated model (separate from the final
    // transcription model), so interim + final can be served by different ones.
    let model = state.settings.lock().unwrap().realtime_model.clone();
    if model.trim().is_empty() {
        return Ok(String::new());
    }
    if models::is_groq(&model) {
        return Ok(String::new());
    }
    if state.ensure_loaded_for(&model).is_err() {
        return Ok(String::new());
    }
    dbg(&format!("run_interim: window {} samples", pcm.len()));
    let bytes: Vec<u8> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    let (hotwords, initial_prompt, rec) = {
        let s = state.settings.lock().unwrap();
        (s.hotwords.clone(), s.initial_prompt.clone(), s.recognition_json())
    };
    let ip = if initial_prompt.trim().is_empty() {
        Value::Null
    } else {
        json!(initial_prompt)
    };
    state.engine_call(|e| {
        let mut payload = json!({
            "cmd": "transcribe_pcm16",
            "pcm_base64": b64,
            "sample_rate": 16000,
            "language": null,
            "hotwords": hotwords,
            "initial_prompt": ip,
            "vad_filter": rec["vad_enabled"].as_bool().unwrap_or(true),
            // Interim always shows the recognized source text; the actual
            // translation to the target language happens on the final result.
            "task": "transcribe",
        });
        for (k, v) in rec.as_object().unwrap_or(&serde_json::Map::new()) {
            payload[k] = v.clone();
        }
        let res = e.call(&mut payload)?;
        if res.get("event").and_then(Value::as_str) == Some("error") {
            return Err(res["message"].as_str().unwrap_or("engine error").to_string());
        }
        Ok(res["text"].as_str().unwrap_or("").to_string())
    })
}

fn transcribe_wav_local(state: &AppState, wav_path: &std::path::Path) -> Result<Value, String> {
    dbg("finalize: ensure_loaded");
    // NB: do NOT emit engine-state here — recording_thread already emitted
    // "transcribing", and the UI must keep showing "Распознавание…" while
    // the model loads / transcribes (see lessons.md regression list).
    state.ensure_loaded()?;
    let (lang, hotwords, initial_prompt, rec) = {
        let s = state.settings.lock().unwrap();
        (s.language_override(), s.hotwords.clone(), s.initial_prompt.clone(), s.recognition_json())
    };
    let ip = if initial_prompt.trim().is_empty() {
        Value::Null
    } else {
        json!(initial_prompt)
    };
    dbg("finalize: transcribing");
    // NB: we always transcribe in the source language — large-v3-turbo was
    // not trained on translation (OpenAI confirmed), so `task="translate"`
    // returns the original language. Real translation happens on the TEXT.
    state.engine_call(|e| {
        let mut payload = json!({
            "cmd": "transcribe",
            "audio_path": wav_path.to_string_lossy(),
            "language": lang,
            "hotwords": hotwords,
            "initial_prompt": ip,
            "vad_filter": rec["vad_enabled"].as_bool().unwrap_or(true),
            "task": "transcribe",
        });
        for (k, v) in rec.as_object().unwrap_or(&serde_json::Map::new()) {
            payload[k] = v.clone();
        }
        let res = e.call(&mut payload)?;
        if res.get("event").and_then(Value::as_str) == Some("error") {
            return Err(res["message"].as_str().unwrap_or("engine error").to_string());
        }
        Ok(res)
    })
}

fn finalize(state: Arc<AppState>, app: AppHandle, capture: Arc<Mutex<CaptureState>>, _count: u64, task: &str) {
    let mut pcm = {
        let cap = capture.lock().unwrap();
        match cap.frozen_len {
            Some(n) => cap.pcm16[..cap.pcm16.len().min(n)].to_vec(),
            None => cap.pcm16.clone(),
        }
    };
    audio::normalize_pcm16(&mut pcm);
    // Cut the quiet tail after the last word — the model hallucinates repeats
    // ("спасибо спасибо…", dots, subtitle credits) on long trailing silence.
    audio::trim_trailing_silence(&mut pcm);
    dbg(&format!("finalize: pcm {} samples", pcm.len()));
    let duration = pcm.len() as f64 / 16000.0;
    let id = state.new_id();
    let audio_file = format!("{}_{}.wav", state.session_id, id);
    let wav_path = settings::temp_dir().join(&audio_file);
    let _ = audio::write_wav_pcm16(&wav_path, &pcm, 16000);

    let (model_name, groq_key, default_model) = {
        let s = state.settings.lock().unwrap();
        (s.model.clone(), s.groq_api_key.clone(), s.default_model.clone())
    };
    let groq_model = models::groq_api_model(&model_name).unwrap_or("whisper-large-v3-turbo").to_string();
    let mut entry = HistoryEntry {
        id: id.clone(),
        model: model_name.clone(),
        session_id: state.session_id,
        has_audio: true,
        audio_duration: duration,
        created_at: now_unix(),
        task: Some(task.to_string()),
        translate_to: if task == "translate" {
            Some(state.settings.lock().unwrap().translate_to.clone())
        } else {
            None
        },
        ..Default::default()
    };

    // Microphone dictation: online Groq when the virtual model is selected.
    // On any Groq failure we silently fall back to the last local model.
    let groq_mode = models::is_groq(&model_name);
    let mut used_model = model_name.clone();
    let mut result = if groq_mode {
        if groq_key.trim().is_empty() {
            Err("API-ключ Groq не задан. Укажите его в Настройках → Groq".into())
        } else {
            let (lang, groq_prompt, groq_temperature) = {
                let s = state.settings.lock().unwrap();
                let lang = if s.groq_language == "auto" { None } else { Some(s.groq_language.clone()) };
                (lang, s.effective_groq_prompt(&s.hotwords), s.groq_temperature)
            };
            crate::groq::transcribe_wav(&wav_path.to_string_lossy(), &groq_key, &groq_model,
                                        lang.as_deref(), groq_prompt.as_deref(), Some(groq_temperature))
        }
    } else {
        transcribe_wav_local(&state, &wav_path)
    };

    if groq_mode && result.is_err() {
        let err = result.as_ref().unwrap_err().clone();
        dbg(&format!("finalize: groq failed ({err}), falling back to {default_model}"));
        {
            let mut s = state.settings.lock().unwrap();
            s.model = default_model.clone();
        }
        result = transcribe_wav_local(&state, &wav_path);
        {
            let mut s = state.settings.lock().unwrap();
            s.model = model_name.clone();
        }
        if result.is_ok() {
            used_model = format!("{} (fallback)", default_model);
        }
    }
    entry.model = used_model;

    let mut should_insert: Option<String> = None;
    match result {
        Ok(res) => {
            let mut text = res["text"].as_str().unwrap_or("").to_string();
            let exclusions = {
                let s = state.settings.lock().unwrap();
                s.exclusions.clone()
            };
            text = clean_exclusions(&text, &exclusions);
            let recognized_lang = res["language"].as_str().map(|s| s.to_string());

            // Translate mode: run the recognized text through the translator.
            let mut translated: Option<(String, String)> = None; // (final_text, source_text)
            if task == "translate" && !text.is_empty() {
                let translate_to = {
                    let s = state.settings.lock().unwrap();
                    s.translate_to.clone()
                };
                if !translate_to.is_empty() {
                    dbg(&format!("finalize: translating {} chars -> {translate_to}", text.chars().count()));
                    let src = text.clone();
                    let target = translate_to.clone();
                    let source_lang = recognized_lang.clone();
                    let t = state.engine_call(|e| {
                        let r = e.call(&mut json!({
                            "cmd": "translate_text",
                            "text": src,
                            "target_lang": target,
                            "source_lang": source_lang,
                        }))?;
                        if r.get("event").and_then(Value::as_str) == Some("error") {
                            return Err(r["message"].as_str().unwrap_or("engine error").to_string());
                        }
                        Ok(r["text"].as_str().unwrap_or("").to_string())
                    });
                    match t {
                        Ok(txt) => {
                            let txt = txt.trim().to_string();
                            if !txt.is_empty() {
                                translated = Some((txt, text.clone()));
                            }
                        }
                        Err(e) => dbg(&format!("finalize: translate failed: {e}")),
                    }
                }
            }

            if let Some((final_text, source)) = translated {
                entry.source_text = Some(source);
                text = final_text;
                text = clean_exclusions(&text, &exclusions);
            }

            let chars = text.chars().count();
            let audio_dur = res["audio_duration"].as_f64().unwrap_or(duration);
            let ms = res["process_ms"].as_u64().unwrap_or(0);
            let cps = if ms > 0 { chars as f64 / (ms as f64 / 1000.0) } else { 0.0 };
            entry.text = text.clone();
            entry.language = recognized_lang.clone();
            entry.chars = chars;
            entry.chars_per_sec = round2(cps);
            entry.asr_ms = ms;
            entry.audio_duration = audio_dur;
            emit(&app, "transcription-result", json!({"entry": entry.clone(), "error": null}));
            emit(&app, "engine-state", json!({"state": "idle"}));
            if !text.is_empty() {
                should_insert = Some(text);
            }
        }
        Err(e) => {
            entry.error = Some(e.clone());
            emit(&app, "transcription-result", json!({"entry": entry.clone(), "error": e}));
            emit(&app, "engine-state", json!({"state": "error"}));
        }
    }

    {
        let mut h = state.history.lock().unwrap();
        h.push(entry);
        dbg("finalize: history pushed + saved");
    }
    emit(&app, "history-changed", json!({}));
    state.recording.lock().unwrap().take();
    show_overlay(&app, false);

    if let Some(text) = should_insert {
        insert_text(&app, &text);
    }
}

pub fn insert_text(app: &AppHandle, text: &str) {
    let method = {
        let st = app.state::<Arc<AppState>>();
        let m = st.settings.lock().unwrap().input_method.clone();
        m
    };
    dbg(&format!(
        "insert_text: method={} chars={}",
        method,
        text.chars().count()
    ));
    std::thread::sleep(std::time::Duration::from_millis(250));
    if method == "direct" {
        match crate::input::type_text(text) {
            Ok(()) => dbg("insert_text: direct input done"),
            Err(e) => dbg(&format!("insert_text: direct input failed: {e}")),
        }
    } else if let Ok(mut cb) = arboard::Clipboard::new() {
        let _ = cb.set_text(text.to_string());
        crate::input::paste();
    }
}

/// Drain unsolicited engine events (model_progress, etc.) and emit them as Tauri events.
pub fn drain_engine_notifications(app: &AppHandle, state: &AppState) {
    if let Some(rx) = state.engine_notify_rx.lock().unwrap().as_ref() {
        while let Ok(evt) = rx.try_recv() {
            let event_name = evt.get("event").and_then(|e| e.as_str()).unwrap_or("unknown").to_string();
            emit(app, &event_name, evt);
        }
    }
}

/// Start a background thread that polls engine notifications every 200ms.
pub fn start_notify_poller(app: &AppHandle) {
    let app2 = app.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_millis(200));
        let st = app2.state::<Arc<AppState>>();
        drain_engine_notifications(&app2, &st);
    });
}

/// Re-transcribe an entry's saved audio with the given model.
/// The current (global) model is saved and restored after retry so that
/// other entries / future recordings keep using the original model.
pub fn retry_transcription(app: &AppHandle, entry_id: &str, model: &str) -> Result<(), String> {
    let state = app.state::<Arc<AppState>>();
    let (entry, wav) = {
        let h = state.history.lock().unwrap();
        match h.entries.iter().find(|e| e.id == entry_id) {
            Some(e) => {
                if !e.has_audio {
                    return Err("audio was deleted for this entry".into());
                }
                let audio_file = format!("{}_{}.wav", e.session_id, e.id);
                (e.clone(), settings::temp_dir().join(&audio_file))
            }
            None => return Err("entry not found".into()),
        }
    };
    if !wav.exists() {
        return Err("audio file is missing".into());
    }

    let mut new_entry = entry.clone();
    let exclusions = {
        let s = state.settings.lock().unwrap();
        s.exclusions.clone()
    };

    // Save the current global model so we can restore it after retry.
    let original_model = {
        let s = state.settings.lock().unwrap();
        s.model.clone()
    };

    // Emit loading phase so the UI can show progress.
    emit(app, "retry-progress", json!({"entry_id": entry_id, "phase": "loading_model"}));

    let groq_mode = models::is_groq(model);
    let (groq_key, default_model) = {
        let s = state.settings.lock().unwrap();
        (s.groq_api_key.clone(), s.default_model.clone())
    };
    let groq_model = models::groq_api_model(model).unwrap_or("whisper-large-v3-turbo").to_string();
    let mut used_model = model.to_string();

    let mut result = if groq_mode {
        if groq_key.trim().is_empty() {
            Err("API-ключ Groq не задан. Укажите его в Настройках → Groq".into())
        } else {
            emit(app, "retry-progress", json!({"entry_id": entry_id, "phase": "transcribing"}));
            let (lang, groq_prompt, groq_temperature) = {
                let s = state.settings.lock().unwrap();
                let lang = if s.groq_language == "auto" { None } else { Some(s.groq_language.clone()) };
                (lang, s.effective_groq_prompt(&s.hotwords), s.groq_temperature)
            };
            crate::groq::transcribe_wav(&wav.to_string_lossy(), &groq_key, &groq_model,
                                        lang.as_deref(), groq_prompt.as_deref(), Some(groq_temperature))
        }
    } else {
        // Temporarily switch model for this call.
        {
            let mut s = state.settings.lock().unwrap();
            s.model = model.to_string();
        }
        emit(app, "retry-progress", json!({"entry_id": entry_id, "phase": "transcribing"}));
        let r = transcribe_wav_local(&state, &wav);
        {
            let mut s = state.settings.lock().unwrap();
            s.model = original_model.clone();
        }
        r
    };

    // Groq failure → fall back to the last local model (labelled in history).
    if groq_mode && result.is_err() {
        dbg(&format!("retry: groq failed ({:?}), falling back to {default_model}", result.as_ref().err()));
        {
            let mut s = state.settings.lock().unwrap();
            s.model = default_model.clone();
        }
        result = transcribe_wav_local(&state, &wav);
        {
            let mut s = state.settings.lock().unwrap();
            s.model = original_model.clone();
        }
        if result.is_ok() {
            used_model = format!("{} (fallback)", default_model);
        }
    }

    // Restore the original global model regardless of success/failure.
    {
        let mut s = state.settings.lock().unwrap();
        s.model = original_model.clone();
    }
    // Reload the original model in the engine so future recordings use it.
    let _ = state.ensure_loaded();

    // Emit done so the UI clears the retry state.
    emit(app, "retry-progress", json!({"entry_id": entry_id, "phase": "done"}));

    match result {
        Ok(res) => {
            new_entry.model = used_model;
            let mut text = res["text"].as_str().unwrap_or("").to_string();
            text = clean_exclusions(&text, &exclusions);
            let recognized_lang = res["language"].as_str().map(|s| s.to_string());

            // Reproduce the original session: if it was a translation, re-run
            // the translator with the stored (or current) target language.
            let was_translation =
                entry.task.as_deref() == Some("translate") || entry.source_text.is_some();
            let translate_to = entry.translate_to.clone().or_else(|| {
                let s = state.settings.lock().unwrap();
                if s.translate_to.trim().is_empty() {
                    None
                } else {
                    Some(s.translate_to.clone())
                }
            });
            let mut translated: Option<(String, String)> = None; // (final, source)
            if was_translation
                && translate_to.as_deref().map_or(false, |t| !t.is_empty())
                && !text.is_empty()
            {
                let src = text.clone();
                let target = translate_to.clone().unwrap_or_default();
                let source_lang = recognized_lang.clone();
                let t = state.engine_call(|e| {
                    let r = e.call(&mut json!({
                        "cmd": "translate_text",
                        "text": src,
                        "target_lang": target,
                        "source_lang": source_lang,
                    }))?;
                    if r.get("event").and_then(Value::as_str) == Some("error") {
                        return Err(r["message"].as_str().unwrap_or("engine error").to_string());
                    }
                    Ok(r["text"].as_str().unwrap_or("").to_string())
                });
                match t {
                    Ok(txt) => {
                        let txt = txt.trim().to_string();
                        if !txt.is_empty() {
                            translated = Some((txt, text.clone()));
                        }
                    }
                    Err(e) => dbg(&format!("retry: translate failed: {e}")),
                }
            }

            if let Some((final_text, source)) = translated {
                new_entry.source_text = Some(source);
                text = final_text;
                text = clean_exclusions(&text, &exclusions);
            } else {
                new_entry.source_text = None;
            }

            let chars = text.chars().count();
            let ms = res["process_ms"].as_u64().unwrap_or(0);
            new_entry.text = text;
            new_entry.language = recognized_lang;
            // Record session info so future retries reproduce it exactly.
            new_entry.task = Some(if was_translation { "translate".to_string() } else { "transcribe".to_string() });
            new_entry.translate_to = if was_translation { translate_to.clone() } else { None };
            new_entry.chars = chars;
            new_entry.chars_per_sec = if ms > 0 {
                round2(chars as f64 / (ms as f64 / 1000.0))
            } else {
                0.0
            };
            new_entry.asr_ms = ms;
            new_entry.audio_duration = res["audio_duration"].as_f64().unwrap_or(0.0);
            new_entry.error = None;
            new_entry.created_at = now_unix();
        }
        Err(e) => {
            new_entry.error = Some(e.clone());
            return Err(e);
        }
    }
    let mut h = state.history.lock().unwrap();
    if let Some(idx) = h.entries.iter().position(|x| x.id == entry_id) {
        h.entries[idx] = new_entry.clone();
    } else {
        h.push(new_entry.clone());
    }
    h.save();
    emit(app, "transcription-result", json!({"entry": new_entry, "error": null}));
    emit(app, "history-changed", json!({}));
    Ok(())
}

pub fn delete_history_entry(app: &AppHandle, entry_id: &str) {
    let state = app.state::<Arc<AppState>>();
    let removed = {
        let mut h = state.history.lock().unwrap();
        h.remove(entry_id)
    };
    if let Some(e) = removed {
        let audio_file = format!("{}_{}.wav", e.session_id, e.id);
        let _ = std::fs::remove_file(settings::temp_dir().join(&audio_file));
    }
    emit(app, "history-changed", json!({}));
}

pub fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// Auto-clear history on startup based on settings.
pub fn auto_clear_history(state: &AppState, settings: &Settings) {
    if !settings.auto_clear_on_start {
        return;
    }
    let now = now_unix();
    let mut h = state.history.lock().unwrap();
    let before = h.entries.len();
    if settings.auto_clear_days == 0 {
        // Delete everything.
        for e in h.entries.iter() {
            let audio_file = format!("{}_{}.wav", e.session_id, e.id);
            let _ = std::fs::remove_file(settings::temp_dir().join(&audio_file));
        }
        h.entries.clear();
    } else {
        let cutoff = now - (settings.auto_clear_days as u64 * 86400);
        h.entries.retain(|e| {
            if e.created_at < cutoff {
                let audio_file = format!("{}_{}.wav", e.session_id, e.id);
                let _ = std::fs::remove_file(settings::temp_dir().join(&audio_file));
                false
            } else {
                true
            }
        });
    }
    let removed = before - h.entries.len();
    if removed > 0 {
        h.save();
        if settings.auto_clear_days == 0 {
            dbg(&format!("auto_clear: removed {removed} entries (all)"));
        } else {
            dbg(&format!("auto_clear: removed {removed} entries older than {} days", settings.auto_clear_days));
        }
    }
}

/// Remove every configured exclusion phrase (case-insensitive substring) from
/// the recognized text, then collapse whitespace runs. Simple string filter —
/// no NN involved.
pub fn clean_exclusions(text: &str, exclusions: &[String]) -> String {
    let mut result = text.to_string();
    let mut lower = text.to_lowercase();
    for ex in exclusions.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        let el = ex.to_lowercase();
        if el.is_empty() {
            continue;
        }
        while let Some(pos) = lower.find(&el) {
            result.replace_range(pos..pos + el.len(), "");
            lower.replace_range(pos..pos + el.len(), "");
        }
    }
    let words: Vec<&str> = result.split_whitespace().collect();
    words.join(" ")
}

/// GPU + engine info for the header indicator.
pub fn engine_status(state: &AppState) -> Value {
    let loaded = state.loaded.lock().unwrap().clone();
    let rec = state.recording.lock().unwrap().is_some();
    let gpu = state.gpu.lock().unwrap().clone();
    // Effective transcription device: whatever the engine actually loaded, or
    // (before the model is loaded) what the current settings + hardware would
    // resolve to. Never "not loaded" so the header can always show GPU/CPU.
    let loaded_device = loaded.as_ref().map(|l| l.device.clone()).filter(|d| d != "not loaded");
    let device = loaded_device.unwrap_or_else(|| {
        let want = state.settings.lock().unwrap().device.clone();
        match want.as_str() {
            "cuda" => "cuda".to_string(),
            "cpu" => "cpu".to_string(),
            _ => {
                if gpu.is_nvidia() && crate::provision::cuda_ready() {
                    "cuda".to_string()
                } else {
                    "cpu".to_string()
                }
            }
        }
    });
    json!({
        "gpu": gpu.label(),
        "gpu_vendor": gpu.vendor,
        "vram_mb": gpu.vram_mb,
        "cuda_ready": crate::provision::cuda_ready(),
        "loading": state.loading_model.load(Ordering::SeqCst),
        "device": device,
        "model": loaded.as_ref().map(|l| l.model_path.clone()).unwrap_or_else(|| "—".into()),
        "recording": rec,
    })
}

// ── File transcription (separate subprocess) ──────────────────────────

/// Fallback Python resolution when engine hasn't stored its path.
pub(crate) fn resolve_python_fallback() -> std::path::PathBuf {
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.to_path_buf()));
    let candidates: Vec<std::path::PathBuf> = exe_dir.iter().flat_map(|d| {
        vec![
            d.join("engine").join("python").join("python.exe"),
            d.join("engine").join("python.exe"),
            d.join("engine").join(".venv").join("Scripts").join("python.exe"),
            d.join(".venv").join("Scripts").join("python.exe"),
        ]
    }).collect();
    candidates.into_iter().find(|p| p.exists())
        .unwrap_or_else(|| std::path::PathBuf::from("python"))
}

/// Bundled engine exe (production or dev layout). File transcription runs
/// inside it, so a clean PC needs no external Python.
fn bundled_engine_exe() -> Option<std::path::PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    [
        dir.join("engine").join("OpenTranscribe-engine.exe"),
        dir.join("..").join("engine").join("OpenTranscribe-engine.exe"),
        dir.join("engine")
            .join("dist")
            .join("OpenTranscribe-engine")
            .join("OpenTranscribe-engine.exe"),
        // Legacy names from before the rebrand; kept so an existing build still runs.
        dir.join("engine").join("boltun-engine.exe"),
        dir.join("..").join("engine").join("boltun-engine.exe"),
        dir.join("engine").join("dist").join("boltun-engine").join("boltun-engine.exe"),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

/// Build a file-transcription command: bundled engine in script mode (no
/// external Python), or python + script as a source-run fallback.
pub(crate) fn file_transcribe_command(
    mode: &str,
    script_name: &str,
    python: &std::path::Path,
) -> std::process::Command {
    if let Some(engine) = bundled_engine_exe() {
        let mut c = std::process::Command::new(engine);
        c.arg(mode);
        return c;
    }
    let dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()));
    let script = dir
        .and_then(|d| {
            [
                d.join("engine").join(script_name),
                d.join("..").join("engine").join(script_name),
            ]
            .into_iter()
            .find(|p| p.is_file())
        })
        .unwrap_or_else(|| std::path::PathBuf::from(script_name));
    let mut c = std::process::Command::new(python);
    c.arg(script);
    c
}

/// Remove ONLY our own result extensions. A resolved stem may legitimately
/// contain dots («Без обид - Неверленд (hitmos.fm)»); calling `file_stem()` on it
/// a second time would mistake `.fm)` for an extension and truncate the name.
fn strip_output_extension(s: &str) -> String {
    let lower = s.to_ascii_lowercase();
    for ext in [".txt", ".md", ".srt", ".vtt"] {
        if let Some(prefix) = lower.strip_suffix(ext) {
            return s[..prefix.len()].to_string();
        }
    }
    s.to_string()
}

/// Resolve the output stem for one queued file. A name typed in the file row
/// overrides the source stem; it is stripped to a bare, Windows-safe name so a
/// custom name can never escape the output folder or change the file format.
pub(crate) fn output_stem_for(file: &str, names: Option<&[String]>, index: usize) -> String {
    let default = || {
        std::path::Path::new(file)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| file.to_string())
    };
    let custom = names
        .and_then(|v| v.get(index))
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let stem = match custom {
        Some(s) => {
            let s = s.trim();
            // Drop a directory part if one slipped in, but keep every dot in
            // the file name — only `.txt`/`.md` are our own extensions.
            let base = std::path::Path::new(s)
                .file_name()
                .map(|v| v.to_string_lossy().to_string())
                .unwrap_or_else(|| s.to_string());
            strip_output_extension(&base)
        }
        None => default(),
    };
    let cleaned: String = stem
        .trim_matches('.')
        .chars()
        .map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim().to_string();
    if cleaned.is_empty() {
        default()
    } else {
        cleaned
    }
}

/// Resolve output names for the add-time preview: seeded with names already
/// shown in the file queue, so a second drop cannot suggest a name the first
/// drop already claimed on screen. At batch start the names are already
/// claimed on disk by `claim_output_file`, so no second resolution is done.
pub(crate) fn resolve_output_names_seeded(
    output_dir: &str,
    files: &[String],
    names: Option<&[String]>,
    format: &str,
    seed: &[String],
) -> Vec<String> {
    let ext = crate::subtitles::extension(format);
    let mut used: std::collections::HashSet<String> = seed
        .iter()
        .map(|n| output_stem_for("", Some(std::slice::from_ref(n)), 0))
        .collect();
    files
        .iter()
        .enumerate()
        .map(|(i, file)| {
            let base = output_stem_for(file, names, i);
            let mut stem = base.clone();
            let mut index = 2;
            loop {
                let plain = std::path::Path::new(output_dir).join(format!("{stem}.{ext}"));
                let translated =
                    std::path::Path::new(output_dir).join(format!("translated_{stem}.{ext}"));
                if !plain.exists() && !translated.exists() && !used.contains(&stem) {
                    break;
                }
                stem = format!("{base}_{index}");
                index += 1;
            }
            used.insert(stem.clone());
            stem
        })
        .collect()
}

/// Cancel the running file transcription by creating a signal file.
pub fn cancel_file_transcription(state: &AppState) {
    if let Some(path) = state.transcription_cancel.lock().unwrap().take() {
        let _ = std::fs::write(&path, b"cancel");
    }
}

/// Download a model through the engine (WITH progress events) if it isn't
/// cached locally yet. Local dir paths are a no-op. Used before standalone
/// file transcription so the user sees download progress instead of a silent
/// stall inside the python subprocess.
pub fn ensure_model_downloaded(state: &AppState, model: &str, cancel_file: &str) -> Result<(), String> {
    let mp = {
        let s = state.settings.lock().unwrap();
        models::resolve_model_path(model, s.effective_model_storage_dir().as_deref())
    };
    let p = std::path::Path::new(&mp);
    if p.is_dir() && (p.join("model.bin").exists() || p.join("config.json").exists()) {
        return Ok(());
    }
    state.engine_call(|e| {
        let r = e.call(&mut json!({
            "cmd": "download_model",
            "model_path": mp,
            "cancel_file": cancel_file,
        }))?;
        if r.get("event").and_then(Value::as_str) == Some("error") {
            return Err(r["message"].as_str().unwrap_or("engine error").to_string());
        }
        Ok(r)
    })?;
    Ok(())
}

/// Background thread: run transcribe_file.py as a separate subprocess for each file.
/// Emits file-transcription-progress events. Does NOT touch the engine at all.
pub fn transcribe_files_thread(
    app: &AppHandle,
    files: &[String],
    output_dir: &str,
    model: &str,
    format: &str,
    language: &str,
    translate: bool,
    translate_to: &str,
    keep_temp_wav: bool,
    keep_original: bool,
    merge: bool,
    merge_filenames: bool,
    merge_keep_separate: bool,
    output_names: Option<&[String]>,
) -> Result<(), String> {
    let total = files.len();
    // Names are claimed (empty placeholder created) by the UI before this
    // batch starts. Re-checking here would treat our own placeholder as a
    // finished result and bump it to `_2`, leaving the empty file behind.

    let (model_path, _storage, device, compute_type, hotwords, initial_prompt, task) = {
        let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();
        let s = state.settings.lock().unwrap();
        let storage = s.effective_model_storage_dir();
        let mp = models::resolve_model_path(model, storage.as_deref());
        (mp, storage, s.device.clone(), s.compute_type.clone(), s.hotwords.clone(), s.initial_prompt.clone(), "transcribe".to_string())
    };

    // Tuning knobs passed through to transcribe_file.py (same defaults so old
    // callers behave identically).
    let rec = {
        let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();
        let s = state.settings.lock().unwrap();
        s.recognition_json()
    };
    let rep_penalty = rec["repetition_penalty"].as_f64().unwrap_or(1.2);
    let no_speech = rec["no_speech_threshold"].as_f64().unwrap_or(0.72);
    let log_prob = rec["log_prob_threshold"].as_f64().unwrap_or(-1.0);
    let compression = rec["compression_ratio_threshold"].as_f64().unwrap_or(2.4);
    let temperature = rec["temperature"].as_str().unwrap_or("0.0").to_string();
    let condition_prev = rec["condition_on_previous_text"].as_bool().unwrap_or(false);
    let suppress_hall = rec["suppress_silence_hallucinations"].as_bool().unwrap_or(true);
    let vad_enabled_rec = rec["vad_enabled"].as_bool().unwrap_or(true);
    let vad_min_silence = rec["vad_min_silence_ms"].as_u64().unwrap_or(500);
    let hotword_limit = rec["hotword_limit"].as_u64().unwrap_or(100);
    let hotword_weight = rec["hotword_weight"].as_u64().unwrap_or(1);

    let python = {
        let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();
        let synced = state.python_path.lock().unwrap().clone();
        if let Some(ref p) = synced {
            if p.exists() {
                p.clone()
            } else {
                resolve_python_fallback()
            }
        } else {
            resolve_python_fallback()
        }
    };

    let signal_file = settings::temp_dir().join(format!("transcribe_cancel_{}.signal", std::process::id()));
    // Fresh batch = no stale cancellation.
    let _ = std::fs::remove_file(&signal_file);
    // Expose the cancel signal BEFORE the download step so "Отмена" works even
    // while the model is downloading (the engine aborts download on this file).
    *app.state::<Arc<AppState>>().transcription_cancel.lock().unwrap() = Some(signal_file.clone());

    let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();

    // Online (Groq) mode runs a dedicated path: no model download, a Groq
    // request per file, and an automatic local fallback on failure.
    if models::is_groq(model) {
        let (groq_key, default_model) = {
            let s = state.settings.lock().unwrap();
            (s.groq_api_key.clone(), s.default_model.clone())
        };
        let groq_model = models::groq_api_model(model).unwrap_or("whisper-large-v3-turbo").to_string();
        let r = transcribe_files_groq_thread(
            app, files, output_dir, format, language, translate, translate_to,
            keep_temp_wav, keep_original,
            merge, merge_filenames, merge_keep_separate,
            output_names,
            &signal_file, &groq_key, &groq_model, &default_model,
        );
        let _ = std::fs::remove_file(&signal_file);
        return r;
    }

    // GigaAM-v3 Q8 GGUF runs via transcribe.cpp (not faster-whisper).
    if models::is_gigaam(model) {
        let r = transcribe_files_gigaam_thread(
            app, files, output_dir, format, language, translate, translate_to,
            keep_temp_wav, keep_original,
            merge, merge_filenames, merge_keep_separate,
            output_names,
            &signal_file,
        );
        let _ = std::fs::remove_file(&signal_file);
        return r;
    }

    // If the model isn't cached locally, download it through the engine FIRST
    // so the user sees real progress (model_progress events) instead of a
    // silent "Распознавание…" stall inside the python subprocess.
    if let Err(e) = ensure_model_downloaded(&state, model, &signal_file.to_string_lossy()) {
        emit(app, "model-download-done", json!({}));
        let cancelled = e.contains("Cancelled") || e.contains("cancel");
        let err = if cancelled {
            "Cancelled".to_string()
        } else {
            format!("model download failed: {e}")
        };
        // Mark every queued file as errored/cancelled and close the batch, so
        // the UI never hangs in a "running" state with no way out.

    for (i, file_path) in files.iter().enumerate() {
        let file_name = std::path::Path::new(file_path)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| file_path.clone());
            emit(app, "file-transcription-progress", json!({
                "index": i, "total": total, "file": file_name,
                "phase": "error", "error": err.clone(),
            }));
        }
        emit(app, "file-transcription-progress", json!({
            "index": total, "total": total, "file": null, "phase": "all_done",
        }));
        return Err(e);
    }
    emit(app, "model-download-done", json!({}));

    let mut done_outputs: Vec<(String, String)> = Vec::new();

    for (i, file_path) in files.iter().enumerate() {
        let file_name = std::path::Path::new(file_path)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| file_path.clone());
        let out_stem = output_stem_for(file_path, output_names, i);

        // Check if cancelled before starting this file. The signal is NOT
        // removed — cancellation stops the WHOLE batch, every remaining file.
        if signal_file.exists() {
            emit(app, "file-transcription-progress", json!({
                "index": i, "total": total, "file": file_name,
                "phase": "error", "error": "Cancelled",
            }));
            continue;
        }

        // Store signal file path for cancellation.
        let file_signal = settings::temp_dir().join(format!("transcribe_cancel_{}_{}.signal", std::process::id(), i));
        let _ = std::fs::remove_file(&file_signal);
        *app.state::<Arc<AppState>>().transcription_cancel.lock().unwrap() = Some(file_signal.clone());

        emit(app, "file-transcription-progress", json!({
            "index": i, "total": total, "file": file_name, "phase": "loading_model",
        }));

        let mut cmd = file_transcribe_command("--transcribe-file", "transcribe_file.py", &python);
        cmd.arg("--model").arg(model)
            .arg("--model-path").arg(&model_path)
            .arg("--audio").arg(file_path)
            .arg("--output-dir").arg(output_dir)
            .arg("--output-name").arg(&out_stem)
            .arg("--claimed-name").arg(if output_names.is_some() { "1" } else { "0" })
            .arg("--format").arg(format)
            .arg("--device").arg(&device)
            .arg("--compute-type").arg(&compute_type)
            .arg("--signal-file").arg(&file_signal);
        if !hotwords.is_empty() {
            cmd.arg("--hotwords").arg(hotwords.join(","));
        }
        if !initial_prompt.trim().is_empty() {
            cmd.arg("--initial-prompt").arg(&initial_prompt);
        }
        cmd.arg("--task").arg(&task);
        if !language.is_empty() {
            cmd.arg("--language").arg(language);
        }
        cmd.arg("--repetition-penalty").arg(rep_penalty.to_string());
        cmd.arg("--no-speech-threshold").arg(no_speech.to_string());
        cmd.arg("--log-prob-threshold").arg(log_prob.to_string());
        cmd.arg("--compression-ratio-threshold").arg(compression.to_string());
        cmd.arg("--temperature").arg(&temperature);
        cmd.arg("--condition-on-previous-text").arg(if condition_prev { "1" } else { "0" });
        cmd.arg("--suppress-silence-hallucinations").arg(if suppress_hall { "1" } else { "0" });
        cmd.arg("--vad-enabled").arg(if vad_enabled_rec { "1" } else { "0" });
        cmd.arg("--vad-min-silence-ms").arg(vad_min_silence.to_string());
        cmd.arg("--hotword-limit").arg(hotword_limit.to_string());
        cmd.arg("--hotword-weight").arg(hotword_weight.to_string());
        if translate {
            cmd.arg("--translate").arg("1").arg("--translate-to").arg(translate_to);
        }
        if keep_original {
            cmd.arg("--keep-original").arg("1");
        }
        if keep_temp_wav {
            cmd.arg("--keep-temp-wav").arg("1");
        }

        cmd.stdout(std::process::Stdio::piped())
           .stderr(std::process::Stdio::piped());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                emit(app, "file-transcription-progress", json!({
                    "index": i, "total": total, "file": file_name,
                    "phase": "error", "error": format!("spawn failed: {e}"),
                }));
                continue;
            }
        };

        // Read stdout line by line (JSON events from the script). Read raw
        // bytes with a lossy decode so a non-UTF-8 (e.g. cp1251 under the pipe)
        // "done" line with a Cyrillic path can never break the loop.
        use std::io::{BufRead, BufReader};
        let stdout = child.stdout.take().unwrap();
        let (stderr_buf, stderr_thread) = match child.stderr.take() {
            Some(p) => {
                let (b, h) = spawn_stderr_reader(p);
                (b, Some(h))
            }
            None => (Arc::new(Mutex::new(String::new())), None),
        };
        let child_shared = spawn_cancel_watchdog(&file_signal, child);
        let mut reader = BufReader::new(stdout);
        let mut line_buf: Vec<u8> = Vec::new();
        let mut final_phase = "error".to_string();
        let mut final_output = String::new();
        let mut final_chars = 0u64;
        let mut final_language = String::new();
        let mut final_duration = 0.0f64;
        let mut final_asr_s = 0.0f64;
        let mut final_translate_to = String::new();
        let mut final_translate_s = 0.0f64;
        let mut final_error = String::new();

        loop {
            line_buf.clear();
            let n = match reader.read_until(b'\n', &mut line_buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) => break,
            };
            let _ = n;
            // Cancellation: the script only registers cancel between segments,
            // so also abort here (heartbeat events arrive ~1/s, so this reacts
            // within a second even mid-segment). The watchdog thread also kills
            // the child the moment the signal file appears.
            if file_signal.exists() {
                final_phase = "error".to_string();
                final_error = "Cancelled".to_string();
                if let Some(c) = child_shared.lock().unwrap().as_mut() {
                    let _ = c.kill();
                }
                break;
            }
            let line = String::from_utf8_lossy(&line_buf);
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if let Ok(evt) = serde_json::from_str::<Value>(line) {
                let event = evt.get("event").and_then(Value::as_str).unwrap_or("");
                match event {
                    "progress" => {
                        let phase = evt.get("phase").and_then(Value::as_str).unwrap_or("unknown");
                        let mut extra = json!({
                            "index": i, "total": total, "file": file_name, "phase": phase,
                        });
                        // Forward progress fields (percent, elapsed, eta, duration)
                        // plus model/device info so the UI can show what's loading.
                        for key in &["percent", "elapsed_s", "eta_s", "duration_s", "position_s",
                                      "model", "device", "compute", "done", "msg"] {
                            if let Some(val) = evt.get(*key) {
                                extra[key] = val.clone();
                            }
                        }
                        emit(app, "file-transcription-progress", extra);
                    }
                    "done" => {
                        final_phase = "done".to_string();
                        final_output = evt.get("output").and_then(Value::as_str).unwrap_or("").to_string();
                        final_chars = evt.get("chars").and_then(Value::as_u64).unwrap_or(0);
                        final_language = evt.get("language").and_then(Value::as_str).unwrap_or("").to_string();
                        final_duration = evt.get("duration_s").and_then(Value::as_f64).unwrap_or(0.0);
                        final_asr_s = evt.get("asr_s").and_then(Value::as_f64).unwrap_or(0.0);
                        final_translate_to = evt.get("translate_to").and_then(Value::as_str).unwrap_or("").to_string();
                        final_translate_s = evt.get("translate_s").and_then(Value::as_f64).unwrap_or(0.0);
                        dbg(&format!(
                            "file-done {} chars={} dur={} out={}",
                            file_name, final_chars, final_duration, final_output
                        ));
                    }
                    "error" => {
                        final_phase = "error".to_string();
                        final_error = evt.get("message").and_then(Value::as_str).unwrap_or("unknown").to_string();
                    }
                    _ => {}
                }
            }
        }

        // Wait for the process to exit (the watchdog may have killed it on cancel).
        let exit_status = match child_shared.lock().unwrap().take() {
            Some(mut c) => c.wait().ok(),
            None => None,
        };
        let exit_ok = exit_status.map(|s| s.success()).unwrap_or(false);
        let exit_code = exit_status.and_then(|s| s.code());
        // Collect the child's stderr: it holds the real reason when something
        // low-level kills the process (e.g. a CUDA/GPU driver failure).
        if let Some(h) = stderr_thread {
            let _ = h.join();
        }
        let stderr_tail = stderr_buf.lock().unwrap().clone();

        // Clear cancel state (the signal FILE stays — it aborts the whole
        // batch: every remaining file sees it and is marked Cancelled).
        *app.state::<Arc<AppState>>().transcription_cancel.lock().unwrap() = None;

        if (file_signal.exists() || signal_file.exists()) && final_phase != "done" && final_error.is_empty() {
            final_phase = "error".to_string();
            final_error = "Cancelled".to_string();
        }

        // Emit final event for this file.
        // Fallback: if "done" event was lost (pipe issue) but process exited OK,
        // reconstruct the output path and treat as done.
        if final_phase != "done" && final_error.is_empty() && exit_ok {
            dbg(&format!("file-done SUSPECT: no 'done' event parsed for {}", file_name));
            // Fallback for a lost "done" event: find the NEWEST transcription
            // file for this source. Matches `<stem>.<ext>`, `<stem>_N.<ext>`
            // and `translated_<stem>...` so it points to the file actually
            // written (dedup suffixes included), never a stale guess.
            let stem = out_stem.clone();
            let ext = crate::subtitles::extension(format);
            let mut best: Option<(std::path::PathBuf, std::time::SystemTime)> = None;
            if let Ok(rd) = std::fs::read_dir(output_dir) {
                for en in rd.flatten() {
                    let p = en.path();
                    if p.extension().and_then(|e| e.to_str()) != Some(ext) {
                        continue;
                    }
                    let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    let matches = name == format!("{stem}.{ext}")
                        || name.starts_with(&format!("{stem}_"))
                        || name.starts_with(&format!("translated_{stem}"));
                    if !matches {
                        continue;
                    }
                    let mt = p.metadata().and_then(|m| m.modified()).unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                    if best.as_ref().map_or(true, |(_, t)| mt > *t) {
                        best = Some((p, mt));
                    }
                }
            }
            if let Some((p, _)) = best {
                final_phase = "done".to_string();
                final_output = p.to_string_lossy().to_string();
            }
        }

        if final_phase == "done" {
            done_outputs.push((file_name.clone(), final_output.clone()));
            emit(app, "file-transcription-progress", json!({
                "index": i, "total": total, "file": file_name,
                "phase": "done", "output": final_output,
                "chars": final_chars, "language": final_language, "duration_s": final_duration,
                "asr_s": final_asr_s, "translate_to": final_translate_to, "translate_s": final_translate_s,
            }));
        } else if final_error.is_empty() && !final_output.is_empty() {
            done_outputs.push((file_name.clone(), final_output.clone()));
            emit(app, "file-transcription-progress", json!({
                "index": i, "total": total, "file": file_name,
                "phase": "done", "output": final_output,
                "chars": final_chars, "language": final_language, "duration_s": final_duration,
                "asr_s": final_asr_s, "translate_to": final_translate_to, "translate_s": final_translate_s,
            }));
        } else {
            if final_error.is_empty() {
                final_error = crashed_reason(exit_code, &stderr_tail, ui_is_russian(app));
            }
            dbg(&format!(
                "file-failed {} code={:?} stderr={} error={}",
                file_name,
                exit_code,
                stderr_tail.trim(),
                final_error
            ));
            emit(app, "file-transcription-progress", json!({
                "index": i, "total": total, "file": file_name,
                "phase": "error", "error": final_error,
            }));
        }

        let _ = std::fs::remove_file(&file_signal);
    }

    // Optional: combine all successful transcripts into a single file.
    if merge && done_outputs.len() > 1 && !signal_file.exists() {
        if let Some(mpath) = merge_transcript_outputs(output_dir, format, &done_outputs, merge_filenames) {
            let mname = std::path::Path::new(&mpath)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| mpath.clone());
            emit(app, "file-transcription-progress", json!({
                "index": total, "total": total, "file": null,
                "phase": "merged", "output": mpath, "name": mname,
            }));
            if !merge_keep_separate {
                for (_, out) in &done_outputs {
                    let _ = std::fs::remove_file(out);
                }
            }
        }
    }

    // Clean up signal file.
    let _ = std::fs::remove_file(&signal_file);

    emit(app, "file-transcription-progress", json!({
        "index": total, "total": total, "file": null, "phase": "all_done",
    }));
    Ok(())
}

fn transcribe_files_gigaam_thread(
    app: &AppHandle,
    files: &[String],
    output_dir: &str,
    format: &str,
    language: &str,
    translate: bool,
    translate_to: &str,
    keep_temp_wav: bool,
    keep_original: bool,
    merge: bool,
    merge_filenames: bool,
    merge_keep_separate: bool,
    output_names: Option<&[String]>,
    signal_file: &std::path::Path,
) -> Result<(), String> {
    let total = files.len();

    // Ensure GigaAM ASR model + transcribe.cpp runtime are present.
    if let Err(e) = crate::modules::ensure_sync(app, &["gigaam-v3", "transcribe-runtime"]) {
        let err = format!("model download failed: {e}");
        for (i, file_path) in files.iter().enumerate() {
            let file_name = std::path::Path::new(file_path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| file_path.clone());
            emit(app, "file-transcription-progress", json!({
                "index": i, "total": total, "file": file_name,
                "phase": "error", "error": err.clone(),
            }));
        }
        emit(app, "file-transcription-progress", json!({
            "index": total, "total": total, "file": null, "phase": "all_done",
        }));
        return Err(err);
    }
    emit(app, "model-download-done", json!({}));

    let asr_model = crate::modules::module_path("gigaam-v3")?;
    let python = {
        let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();
        let synced = state.python_path.lock().unwrap().clone();
        match synced {
            Some(p) if p.exists() => p,
            _ => resolve_python_fallback(),
        }
    };
    let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();
    let mut done_outputs: Vec<(String, String)> = Vec::new();

    for (i, file_path) in files.iter().enumerate() {
        let file_name = std::path::Path::new(file_path)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| file_path.clone());
        let out_stem = output_stem_for(file_path, output_names, i);

        if signal_file.exists() {
            emit(app, "file-transcription-progress", json!({
                "index": i, "total": total, "file": file_name,
                "phase": "error", "error": "Cancelled",
            }));
            continue;
        }

        let file_signal = settings::temp_dir().join(format!("transcribe_cancel_{}_{}.signal", std::process::id(), i));
        let _ = std::fs::remove_file(&file_signal);
        *app.state::<Arc<AppState>>().transcription_cancel.lock().unwrap() = Some(file_signal.clone());

        emit(app, "file-transcription-progress", json!({
            "index": i, "total": total, "file": file_name, "phase": "loading_model",
        }));

        let mut cmd = file_transcribe_command("--transcribe-gigaam", "transcribe_gigaam.py", &python);
        cmd.arg("--model").arg("gigaam-v3")
            .arg("--model-path").arg(&asr_model)
            .arg("--audio").arg(file_path)
            .arg("--output-dir").arg(output_dir)
            .arg("--output-name").arg(&out_stem)
            .arg("--claimed-name").arg(if output_names.is_some() { "1" } else { "0" })
            .arg("--format").arg(format)
            .arg("--signal-file").arg(&file_signal);
        if !language.is_empty() {
            cmd.arg("--language").arg(language);
        }
        if translate {
            cmd.arg("--translate").arg("1").arg("--translate-to").arg(translate_to);
        }
        if keep_original {
            cmd.arg("--keep-original").arg("1");
        }
        if keep_temp_wav {
            cmd.arg("--keep-temp-wav").arg("1");
        }

        cmd.stdout(std::process::Stdio::piped())
           .stderr(std::process::Stdio::piped());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                emit(app, "file-transcription-progress", json!({
                    "index": i, "total": total, "file": file_name,
                    "phase": "error", "error": format!("spawn failed: {e}"),
                }));
                continue;
            }
        };

        use std::io::{BufRead, BufReader};
        let stdout = child.stdout.take().unwrap();
        let (stderr_buf, stderr_thread) = match child.stderr.take() {
            Some(p) => {
                let (b, h) = spawn_stderr_reader(p);
                (b, Some(h))
            }
            None => (Arc::new(Mutex::new(String::new())), None),
        };
        let child_shared = spawn_cancel_watchdog(&file_signal, child);
        let mut reader = BufReader::new(stdout);
        let mut line_buf: Vec<u8> = Vec::new();
        let mut final_phase = "error".to_string();
        let mut final_output = String::new();
        let mut final_chars = 0u64;
        let mut final_language = String::new();
        let mut final_duration = 0.0f64;
        let mut final_asr_s = 0.0f64;
        let mut final_translate_to = String::new();
        let mut final_translate_s = 0.0f64;
        let mut final_error = String::new();

        loop {
            line_buf.clear();
            let n = match reader.read_until(b'\n', &mut line_buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) => break,
            };
            let _ = n;
            if file_signal.exists() {
                final_phase = "error".to_string();
                final_error = "Cancelled".to_string();
                if let Some(c) = child_shared.lock().unwrap().as_mut() {
                    let _ = c.kill();
                }
                break;
            }
            let line = String::from_utf8_lossy(&line_buf);
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if let Ok(evt) = serde_json::from_str::<Value>(line) {
                let event = evt.get("event").and_then(Value::as_str).unwrap_or("");
                match event {
                    "progress" => {
                        let phase = evt.get("phase").and_then(Value::as_str).unwrap_or("unknown");
                        let mut extra = json!({
                            "index": i, "total": total, "file": file_name, "phase": phase,
                        });
                        for key in &["percent", "elapsed_s", "eta_s", "duration_s", "position_s",
                                      "model", "device", "compute", "done", "msg"] {
                            if let Some(val) = evt.get(*key) {
                                extra[key] = val.clone();
                            }
                        }
                        emit(app, "file-transcription-progress", extra);
                    }
                    "done" => {
                        final_phase = "done".to_string();
                        final_output = evt.get("output").and_then(Value::as_str).unwrap_or("").to_string();
                        final_chars = evt.get("chars").and_then(Value::as_u64).unwrap_or(0);
                        final_language = evt.get("language").and_then(Value::as_str).unwrap_or("").to_string();
                        final_duration = evt.get("duration_s").and_then(Value::as_f64).unwrap_or(0.0);
                        final_asr_s = evt.get("asr_s").and_then(Value::as_f64).unwrap_or(0.0);
                        final_translate_to = evt.get("translate_to").and_then(Value::as_str).unwrap_or("").to_string();
                        final_translate_s = evt.get("translate_s").and_then(Value::as_f64).unwrap_or(0.0);
                    }
                    "error" => {
                        final_phase = "error".to_string();
                        final_error = evt.get("message").and_then(Value::as_str).unwrap_or("unknown error").to_string();
                    }
                    _ => {}
                }
            }
        }

        let exit_code = child_shared.lock().unwrap().take().unwrap().wait().ok().and_then(|s| s.code());
        let stderr_tail = if let Some(t) = stderr_thread {
            t.join().ok();
            let guard = stderr_buf.lock().unwrap();
            guard.chars().rev().take(2000).collect::<String>().chars().rev().collect()
        } else {
            String::new()
        };
        let _ = std::fs::remove_file(&file_signal);

        if final_phase == "done" && final_error.is_empty() {
            done_outputs.push((file_name.clone(), final_output.clone()));
            emit(app, "file-transcription-progress", json!({
                "index": i, "total": total, "file": file_name,
                "phase": "done", "output": final_output,
                "chars": final_chars, "language": final_language, "duration_s": final_duration,
                "asr_s": final_asr_s, "translate_to": final_translate_to, "translate_s": final_translate_s,
            }));
        } else {
            if final_error.is_empty() {
                final_error = crashed_reason(exit_code, &stderr_tail, ui_is_russian(app));
            }
            emit(app, "file-transcription-progress", json!({
                "index": i, "total": total, "file": file_name,
                "phase": "error", "error": final_error,
            }));
        }
    }

    if merge && done_outputs.len() > 1 && !signal_file.exists() {
        if let Some(mpath) = merge_transcript_outputs(output_dir, format, &done_outputs, merge_filenames) {
            let mname = std::path::Path::new(&mpath)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| mpath.clone());
            emit(app, "file-transcription-progress", json!({
                "index": total, "total": total, "file": null,
                "phase": "merged", "output": mpath, "name": mname,
            }));
            if !merge_keep_separate {
                for (_, out) in &done_outputs {
                    let _ = std::fs::remove_file(out);
                }
            }
        }
    }

    let _ = std::fs::remove_file(signal_file);
    emit(app, "file-transcription-progress", json!({
        "index": total, "total": total, "file": null, "phase": "all_done",
    }));
    Ok(())
}

/// Cancel the running file transcription.
pub fn cancel_transcription(state: &AppState) {
    let path = settings::temp_dir().join(format!("transcribe_cancel_{}.signal", std::process::id()));
    let _ = std::fs::write(&path, b"cancel");
    if let Some(p) = state.transcription_cancel.lock().unwrap().take() {
        let _ = std::fs::write(&p, b"cancel");
    }
}

/// Result of running a transcribe-*.py subprocess to completion.
struct ScriptOut {
    phase: String, // "done" | "error"
    output: String,
    chars: u64,
    language: String,
    duration: f64,
    asr_s: f64,
    translate_to: String,
    translate_s: f64,
    error: String,
}

/// Spawn a watchdog that kills `child` as soon as the cancel signal file
/// appears. The stdout reader blocks between lines, so WITHOUT this a long
/// segment could delay cancellation by many seconds ("Отмена не работает").
/// The watchdog polls every 250 ms and kills the process immediately.
fn spawn_cancel_watchdog(signal: &std::path::Path, child: std::process::Child) -> Arc<Mutex<Option<std::process::Child>>> {
    let shared = Arc::new(Mutex::new(Some(child)));
    let sig = signal.to_path_buf();
    let sh = shared.clone();
    std::thread::spawn(move || loop {
        if sig.exists() {
            if let Some(c) = sh.lock().unwrap().as_mut() {
                let _ = c.kill();
            }
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    });
    shared
}

/// Combine per-file transcript outputs into a single `merged.<ext>` file
/// (dedup with `_1`, `_2`, ... when a merged file already exists). With
/// `include_filenames`, each fragment is prefixed by its source file name
/// plus a blank line. Returns the merged file path on success.
fn merge_transcript_outputs(
    output_dir: &str,
    format: &str,
    files: &[(String, String)], // (source file name, output path)
    include_filenames: bool,
) -> Option<String> {
    if files.is_empty() {
        return None;
    }
    let ext = crate::subtitles::extension(format);
    let base = std::path::Path::new(output_dir);
    let dest = {
        let mut idx = 0usize;
        loop {
            let name = if idx == 0 {
                format!("merged.{ext}")
            } else {
                format!("merged_{idx}.{ext}")
            };
            let p = base.join(&name);
            if !p.exists() {
                break p;
            }
            idx += 1;
        }
    };
    let mut content = String::new();
    for (src_name, out_path) in files {
        if let Ok(text) = std::fs::read_to_string(out_path) {
            if include_filenames {
                content.push_str(src_name);
                content.push_str("\n\n");
            }
            content.push_str(text.trim());
            content.push_str("\n\n");
        }
    }
    if content.trim().is_empty() {
        return None;
    }
    std::fs::write(&dest, content.trim().to_string() + "\n").ok()?;
    Some(dest.to_string_lossy().to_string())
}

/// Spawn a python transcription script, forward its JSON progress events to the
/// UI and return the final outcome. Mirrors the parsing in the local batch loop.
/// How many bytes of a crashed child's stderr we keep for diagnostics.
const STDERR_KEEP: usize = 8000;

/// Drain a child's stderr in the background (keeping the last STDERR_KEEP
/// bytes). Without a reader the child could block on a full pipe, and without
/// stderr we cannot explain a crash — only a bare "Process exited with error".
fn spawn_stderr_reader(
    stderr: std::process::ChildStderr,
) -> (Arc<Mutex<String>>, std::thread::JoinHandle<()>) {
    let buf = Arc::new(Mutex::new(String::new()));
    let target = buf.clone();
    let handle = std::thread::spawn(move || {
        use std::io::{BufRead, BufReader};
        let mut reader = BufReader::new(stderr);
        let mut raw: Vec<u8> = Vec::new();
        loop {
            raw.clear();
            match reader.read_until(b'\n', &mut raw) {
                Ok(0) => break,
                Ok(_) => {}
                Err(_) => break,
            }
            let line = String::from_utf8_lossy(&raw);
            let mut g = target.lock().unwrap();
            g.push_str(line.trim_end());
            g.push('\n');
            if g.len() > STDERR_KEEP {
                let mut cut = g.len() - STDERR_KEEP;
                while cut < g.len() && !g.is_char_boundary(cut) {
                    cut += 1;
                }
                g.drain(..cut);
            }
        }
    });
    (buf, handle)
}

/// Human-readable reason for a transcription child that died without sending an
/// `error` event. A GPU driver reset (nvlddmkm Event 153) kills the CUDA process
/// with no traceback — before this the UI could only say "Process exited with error".
fn crashed_reason(code: Option<i32>, stderr_tail: &str, russian: bool) -> String {
    let last = stderr_tail
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .last()
        .unwrap_or("");
    let code_s = code.map(|c| c.to_string()).unwrap_or_else(|| "?".into());
    if !last.is_empty() {
        let short: String = last.chars().take(300).collect();
        if russian {
            format!("движок расшифровки упал (код {code_s}): {short}")
        } else {
            format!("transcription engine crashed (code {code_s}): {short}")
        }
    } else if russian {
        format!(
            "движок расшифровки упал (код {code_s}) без сообщения — вероятная причина: сбой GPU-драйвера. Попробуйте ещё раз"
        )
    } else {
        format!(
            "transcription engine crashed (code {code_s}) with no message — likely a GPU driver reset. Try again"
        )
    }
}

/// UI language from settings: "en" → English, anything else → Russian.
fn ui_is_russian(app: &AppHandle) -> bool {
    let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();
    let lang = state.settings.lock().unwrap().ui_language.clone();
    lang != "en"
}

fn run_transcribe_script(
    app: &AppHandle,
    cmd: &mut std::process::Command,
    index: usize,
    total: usize,
    file_name: &str,
    signal_file: &std::path::Path,
) -> ScriptOut {
    cmd.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }

    let mut out = ScriptOut {
        phase: "error".into(),
        output: String::new(),
        chars: 0,
        language: String::new(),
        duration: 0.0,
        asr_s: 0.0,
        translate_to: String::new(),
        translate_s: 0.0,
        error: String::new(),
    };

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            out.error = format!("spawn failed: {e}");
            return out;
        }
    };

    use std::io::{BufRead, BufReader};
    let stdout = child.stdout.take().unwrap();
    let (stderr_buf, stderr_thread) = match child.stderr.take() {
        Some(p) => {
            let (b, h) = spawn_stderr_reader(p);
            (b, Some(h))
        }
        None => (Arc::new(Mutex::new(String::new())), None),
    };
    let child_shared = spawn_cancel_watchdog(signal_file, child);
    let mut reader = BufReader::new(stdout);
    let mut line_buf: Vec<u8> = Vec::new();

    loop {
        line_buf.clear();
        match reader.read_until(b'\n', &mut line_buf) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => break,
        }
        if signal_file.exists() {
            out.phase = "error".into();
            out.error = "Cancelled".into();
            if let Some(c) = child_shared.lock().unwrap().as_mut() {
                let _ = c.kill();
            }
            break;
        }
        let line = String::from_utf8_lossy(&line_buf);
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Ok(evt) = serde_json::from_str::<Value>(line) {
            match evt.get("event").and_then(Value::as_str).unwrap_or("") {
                "progress" => {
                    let phase = evt.get("phase").and_then(Value::as_str).unwrap_or("unknown");
                    let mut extra = json!({ "index": index, "total": total, "file": file_name, "phase": phase });
                    for key in &["percent", "elapsed_s", "eta_s", "duration_s", "position_s",
                                  "model", "device", "compute", "done", "msg"] {
                        if let Some(val) = evt.get(*key) {
                            extra[key] = val.clone();
                        }
                    }
                    emit(app, "file-transcription-progress", extra);
                }
                "done" => {
                    out.phase = "done".into();
                    out.output = evt.get("output").and_then(Value::as_str).unwrap_or("").to_string();
                    out.chars = evt.get("chars").and_then(Value::as_u64).unwrap_or(0);
                    out.language = evt.get("language").and_then(Value::as_str).unwrap_or("").to_string();
                    out.duration = evt.get("duration_s").and_then(Value::as_f64).unwrap_or(0.0);
                    out.asr_s = evt.get("asr_s").and_then(Value::as_f64).unwrap_or(0.0);
                    out.translate_to = evt.get("translate_to").and_then(Value::as_str).unwrap_or("").to_string();
                    out.translate_s = evt.get("translate_s").and_then(Value::as_f64).unwrap_or(0.0);
                }
                "error" => {
                    out.phase = "error".into();
                    out.error = evt.get("message").and_then(Value::as_str).unwrap_or("unknown").to_string();
                }
                _ => {}
            }
        }
    }
    let exit_status = match child_shared.lock().unwrap().take() {
        Some(mut c) => c.wait().ok(),
        None => None,
    };
    let exit_ok = exit_status.map(|s| s.success()).unwrap_or(false);
    let exit_code = exit_status.and_then(|s| s.code());
    if let Some(h) = stderr_thread {
        let _ = h.join();
    }
    let stderr_tail = stderr_buf.lock().unwrap().clone();
    *app.state::<Arc<AppState>>().transcription_cancel.lock().unwrap() = None;
    if signal_file.exists() && out.phase != "done" && out.error.is_empty() {
        out.phase = "error".into();
        out.error = "Cancelled".into();
    }
    if out.phase != "done" && out.error.is_empty() && !exit_ok {
        if !stderr_tail.trim().is_empty() {
            dbg(&format!(
                "transcribe child {} exited code={:?} stderr={}",
                file_name,
                exit_code,
                stderr_tail.trim()
            ));
        }
        out.error = crashed_reason(exit_code, &stderr_tail, ui_is_russian(app));
    }
    out
}

/// Запустить engine-скрипт и вернуть его финальное JSON-событие (`done`).
/// Общая точка для локального Whisper и онлайн Groq: API не шлёт UI-события.
fn run_api_script(
    mut cmd: std::process::Command,
    signal_file: &std::path::Path,
) -> Result<Value, String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("spawn failed: {e}"))?;
    use std::io::{BufRead, BufReader};
    let stdout = child.stdout.take().ok_or("no stdout from transcribe script")?;
    let stderr = child.stderr.take();
    let mut reader = BufReader::new(stdout);
    let mut line_buf: Vec<u8> = Vec::new();
    let mut result: Option<Value> = None;
    let mut error: Option<String> = None;
    loop {
        line_buf.clear();
        match reader.read_until(b'\n', &mut line_buf) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => break,
        }
        let line = String::from_utf8_lossy(&line_buf);
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Ok(evt) = serde_json::from_str::<Value>(line) {
            match evt.get("event").and_then(Value::as_str).unwrap_or("") {
                "done" => result = Some(evt),
                "error" => {
                    error = Some(
                        evt.get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown")
                            .to_string(),
                    );
                }
                _ => {}
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(signal_file);
    if let Some(e) = error {
        return Err(e);
    }
    if !status.success() && result.is_none() {
        let tail = stderr
            .map(|mut p| {
                use std::io::Read;
                let mut s = String::new();
                let _ = p.read_to_string(&mut s);
                s
            })
            .unwrap_or_default();
        return Err(format!(
            "engine script exited with code {}: {}",
            status.code().unwrap_or(-1),
            tail.trim()
        ));
    }
    result.ok_or_else(|| "transcribe script returned no result".to_string())
}

/// Собрать ответ API из финального события скрипта.
fn api_script_response(
    evt: &Value,
    model: &str,
    device: &str,
    compute_type: &str,
    out_dir: &std::path::Path,
) -> Result<Value, String> {
    let output_path = evt
        .get("output")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let segments = evt
        .get("segments")
        .and_then(Value::as_array)
        .map(|raw| crate::subtitles::parse_segments(raw));
    // Subtitle files contain cue markup; the API `text` field must stay plain.
    let text = if let Some(cues) = &segments {
        cues.iter().map(|s| s.text.clone()).collect::<Vec<_>>().join(" ")
    } else if output_path.is_empty() {
        String::new()
    } else {
        std::fs::read(&output_path)
            .map(|bytes| String::from_utf8_lossy(&bytes).to_string())
            .unwrap_or_default()
    };
    if text.trim().is_empty() {
        return Err("речь не распознана".into());
    }
    let segments_json = segments
        .as_ref()
        .map(|cues| serde_json::to_value(cues).unwrap_or(Value::Null))
        .unwrap_or(Value::Null);
    let words_json = evt
        .get("words")
        .and_then(Value::as_array)
        .map(|raw| crate::subtitles::parse_words(raw))
        .map(|words| serde_json::to_value(words).unwrap_or(Value::Null))
        .unwrap_or(Value::Null);
    let output_file = if output_path.is_empty() {
        std::fs::read_dir(out_dir)
            .ok()
            .and_then(|entries| {
                entries
                    .flatten()
                    .filter(|e| e.path().is_file())
                    .max_by_key(|e| e.metadata().ok().and_then(|m| m.modified().ok()))
                    .map(|e| e.path().to_string_lossy().to_string())
            })
            .unwrap_or_default()
    } else {
        output_path
    };
    Ok(json!({
        "text": text,
        "language": evt.get("language").cloned().unwrap_or(Value::Null),
        "duration": evt.get("duration_s").cloned().unwrap_or(Value::Null),
        "asr_s": evt.get("asr_s").cloned().unwrap_or(Value::Null),
        "model": model,
        "device": device,
        "compute": compute_type,
        "translate_to": evt.get("translate_to").cloned().unwrap_or(Value::Null),
        "translate_s": evt.get("translate_s").cloned().unwrap_or(Value::Null),
        "format": evt.get("format").cloned().unwrap_or(Value::Null),
        "segments": segments_json,
        "words": words_json,
        "output_file": output_file,
    }))
}

/// Параметры вызова API. По поведению это ровно вкладка «Распознать из файла»,
/// только запущенная программой, а не человеком.
///
/// `use_hotwords` / `use_initial_prompt` выключены по умолчанию: личные слова
/// пользователя не должны утекать тем, кто дёргает API.
#[derive(Clone, Debug)]
pub struct ApiTranscribeOpts {
    pub language: String,
    pub format: String,
    pub model: String,
    pub translate: bool,
    pub translate_to: String,
    /// Разрешить подстановку личных hotwords/промпта из настроек приложения.
    /// Явно переданные запросом значения используются в любом случае.
    pub use_hotwords: bool,
    pub use_initial_prompt: bool,
    pub hotwords: Vec<String>,
    pub initial_prompt: String,
    /// Куда писать результат. Пусто = временная папка API.
    pub output_dir: String,
    /// Имя файла результата без расширения. Пусто = имя исходного файла.
    pub output_name: String,
    pub keep_original: bool,
    pub keep_temp_wav: bool,
    // Явные переопределения настроек распознавания (как во вкладке файла).
    pub device: String,
    pub compute_type: String,
    pub temperature: String,
    pub condition_on_previous_text: Option<bool>,
    pub suppress_silence_hallucinations: Option<bool>,
    /// Request real word timestamps (OpenAI `timestamp_granularities[]=word`).
    pub word_timestamps: bool,
    pub repetition_penalty: Option<f64>,
    pub no_speech_threshold: Option<f64>,
    pub log_prob_threshold: Option<f64>,
    pub compression_ratio_threshold: Option<f64>,
    pub vad_enabled: Option<bool>,
    pub vad_min_silence_ms: Option<u64>,
    pub hotword_limit: Option<u64>,
    pub hotword_weight: Option<u64>,
    // Online (Groq) параметры. Ключ можно передать в запросе или разрешить
    // использовать ключ из настроек через api_use_groq_key.
    pub api_key: String,
    pub groq_prompt: Option<String>,
    pub groq_temperature: Option<f64>,
    pub groq_language: String,
}

impl Default for ApiTranscribeOpts {
    fn default() -> Self {
        Self {
            language: String::new(),
            format: "txt".into(),
            model: String::new(),
            translate: false,
            translate_to: String::new(),
            use_hotwords: false,
            use_initial_prompt: false,
            hotwords: Vec::new(),
            initial_prompt: String::new(),
            output_dir: String::new(),
            output_name: String::new(),
            keep_original: false,
            keep_temp_wav: false,
            device: String::new(),
            compute_type: String::new(),
            temperature: String::new(),
            condition_on_previous_text: None,
            suppress_silence_hallucinations: None,
            word_timestamps: false,
            repetition_penalty: None,
            no_speech_threshold: None,
            log_prob_threshold: None,
            compression_ratio_threshold: None,
            vad_enabled: None,
            vad_min_silence_ms: None,
            hotword_limit: None,
            hotword_weight: None,
            api_key: String::new(),
            groq_prompt: None,
            groq_temperature: None,
            groq_language: String::new(),
        }
    }
}

/// Транскрибация одного файла через ТОТ ЖЕ скрипт и с ТЕМИ ЖЕ параметрами,
/// что и вкладка «Распознать из файла» (`engine/transcribe_file.py`).
///
/// Используется локальным API: переиспользует уже проверенный путь, но без
/// событий UI и без записи в историю.
pub fn transcribe_file_via_script(
    app: &AppHandle,
    file_path: &str,
    opts: &ApiTranscribeOpts,
) -> Result<Value, String> {
    if !std::path::Path::new(file_path).is_file() {
        return Err(format!("file not found: {file_path}"));
    }

    let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();

    let (model, model_path, device, compute_type, hotwords, initial_prompt, personal) = {
        let s = state.settings.lock().unwrap();
        let storage = s.effective_model_storage_dir();
        // Модель по умолчанию — как во вкладке «Распознать из файла»
        // (transcribe_model), но запрос API может попросить другую.
        let model = if opts.model.trim().is_empty() {
            s.transcribe_model.clone()
        } else {
            opts.model.trim().to_string()
        };
        let model_path = models::resolve_model_path(&model, storage.as_deref());
        let device = if opts.device.trim().is_empty() {
            s.device.clone()
        } else {
            opts.device.trim().to_string()
        };
        let compute_type = if opts.compute_type.trim().is_empty() {
            s.compute_type.clone()
        } else {
            opts.compute_type.trim().to_string()
        };
        let hotwords = if !opts.hotwords.is_empty() {
            opts.hotwords.clone()
        } else if opts.use_hotwords {
            s.hotwords.clone()
        } else {
            Vec::new()
        };
        let initial_prompt = if !opts.initial_prompt.trim().is_empty() {
            opts.initial_prompt.clone()
        } else if opts.use_initial_prompt {
            s.initial_prompt.clone()
        } else {
            String::new()
        };
        let personal = (
            s.groq_api_key.clone(),
            s.api_use_groq_key,
            s.effective_groq_prompt(&s.hotwords),
            s.groq_temperature,
            s.groq_language.clone(),
        );
        (model, model_path, device, compute_type, hotwords, initial_prompt, personal)
    };
    let (groq_key, allow_groq_key, groq_prompt_setting, groq_temp_setting, groq_lang_setting) = personal;

    // GigaAM — отдельный рантайм (transcribe.cpp), а не faster-whisper. Раньше
    // API пытался скормить его GGUF обычному скрипту и падал; теперь путь
    // совпадает с вкладкой «Распознать из файла».
    if models::is_gigaam(&model) {
        crate::modules::ensure_sync(app, &["gigaam-v3", "transcribe-runtime"])?;
        let asr_path = crate::modules::module_path("gigaam-v3")?;
        let python = {
            let synced = state.python_path.lock().unwrap().clone();
            match synced {
                Some(p) if p.exists() => p,
                _ => resolve_python_fallback(),
            }
        };
        let out_dir = if opts.output_dir.trim().is_empty() {
            settings::temp_dir().join("api_out")
        } else {
            std::path::PathBuf::from(opts.output_dir.trim())
        };
        let _ = std::fs::create_dir_all(&out_dir);
        let signal_file = settings::temp_dir().join(format!(
            "transcribe_cancel_api_{}.signal",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&signal_file);
        let mut cmd = file_transcribe_command("--transcribe-gigaam", "transcribe_gigaam.py", &python);
        cmd.arg("--model").arg(&model)
            .arg("--model-path").arg(&asr_path)
            .arg("--audio").arg(file_path)
            .arg("--output-dir").arg(&out_dir)
            .arg("--output-name").arg(opts.output_name.trim())
            .arg("--claimed-name").arg(if opts.output_name.trim().is_empty() { "0" } else { "1" })
            .arg("--format").arg(if opts.format.trim().is_empty() { "txt" } else { opts.format.trim() })
            .arg("--signal-file").arg(&signal_file);
        let lang = opts.language.trim();
        if !lang.is_empty() && !lang.eq_ignore_ascii_case("auto") {
            cmd.arg("--language").arg(lang);
        }
        if opts.translate && !opts.translate_to.trim().is_empty() {
            cmd.arg("--translate").arg("1").arg("--translate-to").arg(opts.translate_to.trim());
        }
        if opts.keep_original {
            cmd.arg("--keep-original").arg("1");
        }
        let evt = run_api_script(cmd, &signal_file)?;
        return api_script_response(&evt, &model, "gigaam", "gguf", &out_dir);
    }

    // Онлайн-модель — ровно тот же скрипт, что и вкладка файла. Явного
    // фолбэка на локальную модель нет: ошибка остаётся ошибкой (без тихой подмены).
    if models::is_groq(&model) {
        let key = if opts.api_key.trim().is_empty() {
            if allow_groq_key {
                groq_key
            } else {
                return Err(
                    "для онлайн-модели нужен api_key в запросе или разрешение использовать ключ из настроек (api_use_groq_key)".into(),
                );
            }
        } else {
            opts.api_key.trim().to_string()
        };
        if key.trim().is_empty() {
            return Err("API-ключ Groq не задан".into());
        }
        let prompt = match &opts.groq_prompt {
            Some(p) => p.clone(),
            None if allow_groq_key => groq_prompt_setting.unwrap_or_default(),
            None => String::new(),
        };
        let temperature = opts.groq_temperature.unwrap_or(groq_temp_setting);
        let lang = if opts.groq_language.trim().is_empty() {
            groq_lang_setting
        } else {
            opts.groq_language.trim().to_string()
        };
        let python = {
            let synced = state.python_path.lock().unwrap().clone();
            match synced {
                Some(p) if p.exists() => p,
                _ => resolve_python_fallback(),
            }
        };
        let out_dir = if opts.output_dir.trim().is_empty() {
            settings::temp_dir().join("api_out")
        } else {
            std::path::PathBuf::from(opts.output_dir.trim())
        };
        let _ = std::fs::create_dir_all(&out_dir);
        let signal_file = settings::temp_dir().join(format!(
            "transcribe_cancel_api_{}.signal",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&signal_file);
        let mut gcmd = file_transcribe_command("--transcribe-groq", "transcribe_groq.py", &python);
        gcmd.arg("--api-key").arg(key)
            .arg("--groq-model").arg(models::groq_api_model(&model).unwrap_or("whisper-large-v3-turbo"))
            .arg("--audio").arg(file_path)
            .arg("--output-dir").arg(&out_dir)
            .arg("--format").arg(if opts.format.trim().is_empty() { "txt" } else { opts.format.trim() })
            .arg("--signal-file").arg(&signal_file);
        if !opts.output_name.trim().is_empty() {
            gcmd.arg("--output-name").arg(opts.output_name.trim()).arg("--claimed-name").arg("1");
        }
        if !prompt.trim().is_empty() {
            gcmd.arg("--prompt").arg(prompt);
        }
        gcmd.arg("--temperature").arg(temperature.to_string());
        if !lang.is_empty() && lang != "auto" {
            gcmd.arg("--language").arg(lang);
        }
        if opts.translate && !opts.translate_to.trim().is_empty() {
            gcmd.arg("--translate").arg("1").arg("--translate-to").arg(opts.translate_to.trim());
        }
        if opts.keep_original {
            gcmd.arg("--keep-original").arg("1");
        }
        if opts.keep_temp_wav {
            gcmd.arg("--keep-temp-wav").arg("1");
        }
        let evt = run_api_script(gcmd, &signal_file)?;
        return api_script_response(&evt, &model, "groq", "groq", &out_dir);
    }

    let rec = state.settings.lock().unwrap().recognition_json();
    let rep_penalty = opts.repetition_penalty.unwrap_or_else(|| rec["repetition_penalty"].as_f64().unwrap_or(1.2));
    let no_speech = opts.no_speech_threshold.unwrap_or_else(|| rec["no_speech_threshold"].as_f64().unwrap_or(0.72));
    let log_prob = opts.log_prob_threshold.unwrap_or_else(|| rec["log_prob_threshold"].as_f64().unwrap_or(-1.0));
    let compression = opts.compression_ratio_threshold.unwrap_or_else(|| rec["compression_ratio_threshold"].as_f64().unwrap_or(2.4));
    let temperature = if opts.temperature.trim().is_empty() {
        rec["temperature"].as_str().unwrap_or("0.0").to_string()
    } else {
        opts.temperature.trim().to_string()
    };
    let condition_prev = opts.condition_on_previous_text.unwrap_or_else(|| rec["condition_on_previous_text"].as_bool().unwrap_or(false));
    let suppress_hall = opts.suppress_silence_hallucinations.unwrap_or_else(|| rec["suppress_silence_hallucinations"].as_bool().unwrap_or(true));
    let vad_enabled_rec = opts.vad_enabled.unwrap_or_else(|| rec["vad_enabled"].as_bool().unwrap_or(true));
    let vad_min_silence = opts.vad_min_silence_ms.unwrap_or_else(|| rec["vad_min_silence_ms"].as_u64().unwrap_or(500));
    let hotword_limit = opts.hotword_limit.unwrap_or_else(|| rec["hotword_limit"].as_u64().unwrap_or(100));
    let hotword_weight = opts.hotword_weight.unwrap_or_else(|| rec["hotword_weight"].as_u64().unwrap_or(1));

    let python = {
        let synced = state.python_path.lock().unwrap().clone();
        match synced {
            Some(p) if p.exists() => p,
            _ => resolve_python_fallback(),
        }
    };

    // Скрипт пишет файлы результата — кладём их в запрошенную папку или во
    // временную папку API, если запрос её не указал.
    let out_dir = if opts.output_dir.trim().is_empty() {
        settings::temp_dir().join("api_out")
    } else {
        std::path::PathBuf::from(opts.output_dir.trim())
    };
    let _ = std::fs::create_dir_all(&out_dir);
    let signal_file = settings::temp_dir().join(format!(
        "transcribe_cancel_api_{}.signal",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&signal_file);

    let mut cmd = file_transcribe_command("--transcribe-file", "transcribe_file.py", &python);
    cmd.arg("--model")
        .arg(&model)
        .arg("--model-path")
        .arg(&model_path)
        .arg("--audio")
        .arg(file_path)
        .arg("--output-dir")
        .arg(&out_dir)
        .arg("--output-name")
        .arg(if opts.output_name.trim().is_empty() {
            ""
        } else {
            opts.output_name.trim()
        })
        .arg("--claimed-name")
        .arg(if opts.output_name.trim().is_empty() { "0" } else { "1" })
        .arg("--format")
        .arg(if opts.format.trim().is_empty() {
            "txt"
        } else {
            opts.format.trim()
        })
        .arg("--device")
        .arg(&device)
        .arg("--compute-type")
        .arg(&compute_type)
        .arg("--signal-file")
        .arg(&signal_file)
        .arg("--task")
        .arg("transcribe");
    if opts.use_hotwords && !hotwords.is_empty() {
        cmd.arg("--hotwords").arg(hotwords.join(","));
    }
    if opts.use_initial_prompt && !initial_prompt.trim().is_empty() {
        cmd.arg("--initial-prompt").arg(&initial_prompt);
    }
    let lang = opts.language.trim();
    if !lang.is_empty() && !lang.eq_ignore_ascii_case("auto") {
        cmd.arg("--language").arg(lang);
    }
    if opts.translate && !opts.translate_to.trim().is_empty() {
        cmd.arg("--translate").arg("1").arg("--translate-to").arg(opts.translate_to.trim());
    }
    if opts.keep_original {
        cmd.arg("--keep-original").arg("1");
    }
    if opts.keep_temp_wav {
        cmd.arg("--keep-temp-wav").arg("1");
    }
    cmd.arg("--repetition-penalty").arg(rep_penalty.to_string());
    cmd.arg("--no-speech-threshold").arg(no_speech.to_string());
    cmd.arg("--log-prob-threshold").arg(log_prob.to_string());
    cmd.arg("--compression-ratio-threshold").arg(compression.to_string());
    cmd.arg("--temperature").arg(&temperature);
    cmd.arg("--condition-on-previous-text").arg(if condition_prev { "1" } else { "0" });
    cmd.arg("--suppress-silence-hallucinations").arg(if suppress_hall { "1" } else { "0" });
    cmd.arg("--word-timestamps").arg(if opts.word_timestamps { "1" } else { "0" });
    cmd.arg("--vad-enabled").arg(if vad_enabled_rec { "1" } else { "0" });
    cmd.arg("--vad-min-silence-ms").arg(vad_min_silence.to_string());
    cmd.arg("--hotword-limit").arg(hotword_limit.to_string());
    cmd.arg("--hotword-weight").arg(hotword_weight.to_string());

    let evt = run_api_script(cmd, &signal_file)?;
    api_script_response(&evt, &model, &device, &compute_type, &out_dir)
}

/// File transcription when the online Groq model is selected. Tries the Groq
/// service first; on any failure (no key, network, 403/429...) falls back to
/// the last local model. Emits the same file-transcription-progress events.
fn transcribe_files_groq_thread(
    app: &AppHandle,
    files: &[String],
    output_dir: &str,
    format: &str,
    language: &str,
    translate: bool,
    translate_to: &str,
    keep_temp_wav: bool,
    keep_original: bool,
    merge: bool,
    merge_filenames: bool,
    merge_keep_separate: bool,
    output_names: Option<&[String]>,
    signal_file: &std::path::Path,
    groq_key: &str,
    groq_model: &str,
    default_model: &str,
) -> Result<(), String> {
    let total = files.len();
    let python = {
        let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();
        let synced = state.python_path.lock().unwrap().clone();
        if let Some(ref p) = synced {
            if p.exists() {
                p.clone()
            } else {
                resolve_python_fallback()
            }
        } else {
            resolve_python_fallback()
        }
    };

    // Local-model params for the fallback path.
    let (default_model_path, device, compute_type, hotwords, initial_prompt) = {
        let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();
        let s = state.settings.lock().unwrap();
        let storage = s.effective_model_storage_dir();
        (
            models::resolve_model_path(default_model, storage.as_deref()),
            s.device.clone(),
            s.compute_type.clone(),
            s.hotwords.clone(),
            s.initial_prompt.clone(),
        )
    };
    let groq_settings = {
        let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();
        let s = state.settings.lock().unwrap();
        (s.effective_groq_prompt(&s.hotwords), s.groq_temperature, s.groq_language.clone())
    };
    let (groq_prompt, groq_temperature, groq_language) = groq_settings;
    let rec = {
        let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();
        let s = state.settings.lock().unwrap();
        s.recognition_json()
    };

    let build_local = |file: &str,
                       model: &str,
                       model_path: &str,
                       stem: &str,
                       ho: Vec<String>,
                       ip: String,
                       sig: &std::path::Path| {
        let mut cmd = file_transcribe_command("--transcribe-file", "transcribe_file.py", &python);
        cmd.arg("--model").arg(model)
            .arg("--model-path").arg(model_path)
            .arg("--audio").arg(file)
            .arg("--output-dir").arg(output_dir)
            .arg("--output-name").arg(stem)
            .arg("--claimed-name").arg(if output_names.is_some() { "1" } else { "0" })
            .arg("--format").arg(format)
            .arg("--device").arg(&device)
            .arg("--compute-type").arg(&compute_type)
            .arg("--signal-file").arg(sig);
        if !ho.is_empty() {
            cmd.arg("--hotwords").arg(ho.join(","));
        }
        if !ip.trim().is_empty() {
            cmd.arg("--initial-prompt").arg(&ip);
        }
        cmd.arg("--task").arg("transcribe");
        if !language.is_empty() {
            cmd.arg("--language").arg(language);
        }
        cmd.arg("--repetition-penalty").arg(rec["repetition_penalty"].as_f64().unwrap_or(1.2).to_string());
        cmd.arg("--no-speech-threshold").arg(rec["no_speech_threshold"].as_f64().unwrap_or(0.72).to_string());
        cmd.arg("--log-prob-threshold").arg(rec["log_prob_threshold"].as_f64().unwrap_or(-1.0).to_string());
        cmd.arg("--compression-ratio-threshold").arg(rec["compression_ratio_threshold"].as_f64().unwrap_or(2.4).to_string());
        cmd.arg("--temperature").arg(rec["temperature"].as_str().unwrap_or("0.0"));
        cmd.arg("--condition-on-previous-text").arg(if rec["condition_on_previous_text"].as_bool().unwrap_or(false) { "1" } else { "0" });
        cmd.arg("--suppress-silence-hallucinations").arg(if rec["suppress_silence_hallucinations"].as_bool().unwrap_or(true) { "1" } else { "0" });
        cmd.arg("--vad-enabled").arg(if rec["vad_enabled"].as_bool().unwrap_or(true) { "1" } else { "0" });
        cmd.arg("--vad-min-silence-ms").arg(rec["vad_min_silence_ms"].as_u64().unwrap_or(500).to_string());
        cmd.arg("--hotword-limit").arg(rec["hotword_limit"].as_u64().unwrap_or(100).to_string());
        cmd.arg("--hotword-weight").arg(rec["hotword_weight"].as_u64().unwrap_or(1).to_string());
        if translate {
            cmd.arg("--translate").arg("1").arg("--translate-to").arg(translate_to);
        }
        if keep_original {
            cmd.arg("--keep-original").arg("1");
        }
        if keep_temp_wav {
            cmd.arg("--keep-temp-wav").arg("1");
        }
        cmd
    };

    let mut done_outputs: Vec<(String, String)> = Vec::new();

    for (i, file_path) in files.iter().enumerate() {
        let file_name = std::path::Path::new(file_path)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| file_path.clone());
        let out_stem = output_stem_for(file_path, output_names, i);

        if signal_file.exists() {
            emit(app, "file-transcription-progress", json!({
                "index": i, "total": total, "file": file_name,
                "phase": "error", "error": "Cancelled",
            }));
            continue;
        }
        let file_signal = settings::temp_dir().join(format!("transcribe_cancel_{}_{}.signal", std::process::id(), i));
        let _ = std::fs::remove_file(&file_signal);
        *app.state::<Arc<AppState>>().transcription_cancel.lock().unwrap() = Some(file_signal.clone());

        let mut out;
        if groq_key.trim().is_empty() {
            // No key configured → skip straight to the local fallback.
            out = ScriptOut { phase: "error".into(), output: String::new(), chars: 0,
                              language: String::new(), duration: 0.0,
                              asr_s: 0.0, translate_to: String::new(), translate_s: 0.0,
                              error: "API-ключ Groq не задан. Укажите его в Настройках → Groq".into() };
        } else {
            emit(app, "file-transcription-progress", json!({
                "index": i, "total": total, "file": file_name, "phase": "loading_model", "model": crate::models::GROQ_MODEL,
            }));
            let mut gcmd = file_transcribe_command("--transcribe-groq", "transcribe_groq.py", &python);
            gcmd.arg("--api-key").arg(groq_key.trim())
                .arg("--groq-model").arg(groq_model)
                .arg("--audio").arg(file_path)
                .arg("--output-dir").arg(output_dir)
                .arg("--output-name").arg(&out_stem)
                .arg("--claimed-name").arg(if output_names.is_some() { "1" } else { "0" })
                .arg("--format").arg(format)
                .arg("--signal-file").arg(&file_signal);
            if let Some(p) = groq_prompt.as_deref() {
                gcmd.arg("--prompt").arg(p);
            }
            gcmd.arg("--temperature").arg(groq_temperature.to_string());
            if groq_language != "auto" && !groq_language.is_empty() {
                gcmd.arg("--language").arg(&groq_language);
            }
            if translate {
                gcmd.arg("--translate").arg("1").arg("--translate-to").arg(translate_to);
            }
            if keep_original {
                gcmd.arg("--keep-original").arg("1");
            }
            if keep_temp_wav {
                gcmd.arg("--keep-temp-wav").arg("1");
            }
            out = run_transcribe_script(app, &mut gcmd, i, total, &file_name, &file_signal);
        }

        // Groq failed → local fallback on the default model.
        if out.phase != "done" && !file_signal.exists() && !signal_file.exists() {
            let err = if out.error.is_empty() { "Groq transcription failed".to_string() } else { out.error.clone() };
            dbg(&format!("groq file transcription failed ({err}), falling back to {default_model}"));
            if out.error.is_empty() {
                out.error = "Groq transcription failed".into();
            }
            emit(app, "file-transcription-progress", json!({
                "index": i, "total": total, "file": file_name, "phase": "fallback",
                "elapsed_s": 0,
                "msg": format!("Онлайн-сервис недоступен: {err}. Переключаюсь на локальную модель {default_model}."),
            }));
            let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();
            if let Err(e) = ensure_model_downloaded(&state, default_model, &file_signal.to_string_lossy()) {
                emit(app, "model-download-done", json!({}));
                out.error = format!("model download failed: {e}");
            } else {
                emit(app, "model-download-done", json!({}));
                let mut lcmd = build_local(file_path, default_model, &default_model_path, &out_stem, hotwords.clone(), initial_prompt.clone(), &file_signal);
                out = run_transcribe_script(app, &mut lcmd, i, total, &file_name, &file_signal);
            }
        }

        if out.phase == "done" {
            done_outputs.push((file_name.clone(), out.output.clone()));
            emit(app, "file-transcription-progress", json!({
                "index": i, "total": total, "file": file_name,
                "phase": "done", "output": out.output,
                "chars": out.chars, "language": out.language, "duration_s": out.duration,
                "asr_s": out.asr_s, "translate_to": out.translate_to, "translate_s": out.translate_s,
            }));
        } else {
            emit(app, "file-transcription-progress", json!({
                "index": i, "total": total, "file": file_name,
                "phase": "error", "error": if out.error.is_empty() { "Process exited with error".to_string() } else { out.error },
            }));
        }

        let _ = std::fs::remove_file(&file_signal);
    }

    // Optional: combine all successful transcripts into a single file.
    if merge && done_outputs.len() > 1 && !signal_file.exists() {
        if let Some(mpath) = merge_transcript_outputs(output_dir, format, &done_outputs, merge_filenames) {
            let mname = std::path::Path::new(&mpath)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| mpath.clone());
            emit(app, "file-transcription-progress", json!({
                "index": total, "total": total, "file": null,
                "phase": "merged", "output": mpath, "name": mname,
            }));
            if !merge_keep_separate {
                for (_, out) in &done_outputs {
                    let _ = std::fs::remove_file(out);
                }
            }
        }
    }

    emit(app, "file-transcription-progress", json!({
        "index": total, "total": total, "file": null, "phase": "all_done",
    }));
    Ok(())
}

#[cfg(test)]
mod output_name_tests {
    use super::{output_stem_for, resolve_output_names_seeded};

    #[test]
    fn dots_inside_the_source_name_survive_both_passes() {
        let src = r"E:\music\Без обид - Неверленд (hitmos.fm).mp3";
        // First pass: backend resolves a bare stem.
        let stem = output_stem_for(src, None, 0);
        assert_eq!(stem, "Без обид - Неверленд (hitmos.fm)");
        // Second pass: the resolved stem is passed back as a custom name.
        let again = output_stem_for(src, Some(&[stem.clone()]), 0);
        assert_eq!(again, "Без обид - Неверленд (hitmos.fm)");
        // A real result name from the file row is stripped the same way.
        let from_row = output_stem_for(src, Some(&["Без обид - Неверленд (hitmos.fm).txt".into()]), 0);
        assert_eq!(from_row, "Без обид - Неверленд (hitmos.fm)");
    }

    #[test]
    fn preview_uses_the_templated_name_not_the_source_stem() {
        let dir = std::env::temp_dir().join(format!("OpenTranscribe_preview_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let files = vec![r"E:\in\situation1.mp3".to_string()];
        let names = vec!["nemo_large_v3_turbo_situation1_3".to_string()];
        let got = resolve_output_names_seeded(
            &dir.to_string_lossy(), &files, Some(&names), "txt", &[],
        );
        assert_eq!(got, vec!["nemo_large_v3_turbo_situation1_3".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
