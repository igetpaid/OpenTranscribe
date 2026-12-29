use crate::models;
use crate::settings::Settings;
use crate::state::{self, AppState};
use serde_json::{json, Value};
use std::sync::Arc;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_global_shortcut::GlobalShortcutExt as _;
use tauri_plugin_opener::OpenerExt as _;

#[tauri::command]
pub fn get_state(state: State<'_, Arc<AppState>>) -> Value {
    let settings = state.settings.lock().unwrap().clone();
    let history = state.history.lock().unwrap().clone();
    let status = state::engine_status(&state);
    json!({
        "settings": settings,
        "history": history,
        "status": status,
    })
}

#[tauri::command]
pub fn get_system_info() -> Value {
    let info = state::detect_system_info();
    serde_json::to_value(info).unwrap_or_else(|_| json!({}))
}

#[tauri::command]
pub fn start_recording(app: AppHandle, mode: String, trigger: String) -> Result<(), String> {
    state::start_recording(&app, &mode, &trigger)
}

#[tauri::command]
pub fn stop_recording(app: AppHandle) {
    state::stop_recording(&app);
}

// ── Live tab ───────────────────────────────────────────────────────────

#[tauri::command]
pub fn start_live(app: AppHandle, mic: String, keep_dictation: bool) -> Result<(), String> {
    state::start_live(&app, mic, keep_dictation)
}

#[tauri::command]
pub fn stop_live(app: AppHandle) {
    state::stop_live(&app);
}

#[tauri::command]
pub fn clear_live_text(app: AppHandle) {
    state::clear_live_text(&app);
}

#[tauri::command]
pub fn get_live_state(state: State<'_, Arc<AppState>>) -> Value {
    state::live_state(&state)
}

// ── Neo subprograms (Live streaming / speaker diarization) ─────────────

/// Whisper Live, but with the model chosen in the Live tab. Added next to the
/// original `start_live` command — its behaviour is unchanged.
#[tauri::command]
pub fn start_live_selected(
    app: AppHandle,
    mic: String,
    keep_dictation: bool,
    model: String,
    language: String,
) -> Result<(), String> {
    state::start_live_selected(&app, mic, keep_dictation, model, language)
}

#[tauri::command]
pub fn start_neo_live(app: AppHandle, mic: String, language: String) -> Result<(), String> {
    crate::neo::start_neo_live(&app, mic, language)
}

#[tauri::command]
pub fn stop_neo_live(app: AppHandle) {
    crate::neo::stop_neo_live(&app);
}

#[tauri::command]
pub fn neo_live_active(state: State<'_, Arc<AppState>>) -> bool {
    state.neo_live.lock().unwrap().is_some()
}

#[tauri::command]
pub fn neo_diarize_file(path: String) -> Result<String, String> {
    crate::neo::diarize_file(&path)
}

#[tauri::command]
pub async fn neo_diarize_files(
    app: AppHandle,
    files: Vec<String>,
    output_dir: String,
    format: String,
    language: String,
    translate: bool,
    translate_to: String,
    asr_model: String,
    diar_model: String,
    output_names: Option<Vec<String>>,
    keep_original: bool,
    speaker_names: Option<Vec<String>>,
) -> Result<(), String> {
    // Sync Tauri commands run on the main thread and freeze the UI for the
    // whole batch. Do the blocking CLI work on a worker and keep the event
    // stream (diarize-progress) as the only UI channel.
    tauri::async_runtime::spawn_blocking(move || {
        crate::neo::diarize_files(
            &app,
            &files,
            &output_dir,
            &format,
            &language,
            translate,
            &translate_to,
            &asr_model,
            &diar_model,
            output_names.as_deref(),
            keep_original,
            speaker_names.as_deref(),
        )
        .map(|_| ())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn neo_diarize_files_whisper(
    app: AppHandle,
    files: Vec<String>,
    output_dir: String,
    format: String,
    language: String,
    translate: bool,
    translate_to: String,
    asr_model: String,
    diar_model: String,
    output_names: Option<Vec<String>>,
    keep_original: bool,
    speaker_names: Option<Vec<String>>,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::neo::diarize_files_whisper(
            &app,
            &files,
            &output_dir,
            &format,
            &language,
            translate,
            &translate_to,
            &asr_model,
            &diar_model,
            output_names.as_deref(),
            keep_original,
            speaker_names.as_deref(),
        )
        .map(|_| ())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn translate_text(text: String, target: String, source: String) -> Result<String, String> {
    crate::neo::translate_text(&text, &target, &source)
}

/// Save user text to an arbitrary path (the Live tab's "Save" button).
#[tauri::command]
pub fn save_text_file(path: String, content: String) -> Result<(), String> {
    let p = std::path::PathBuf::from(&path);
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&p, content).map_err(|e| e.to_string())
}

/// Always-on microphone level meter for the Mic settings tab (independent of
/// recording/transcription). Emits `mic-level` events.
#[tauri::command]
pub fn start_mic_monitor(app: AppHandle) -> Result<(), String> {
    state::start_mic_monitor(&app)
}

#[tauri::command]
pub fn stop_mic_monitor(app: AppHandle) {
    state::stop_mic_monitor(&app);
}

#[tauri::command]
pub fn set_settings(app: AppHandle, mut settings: Settings) -> Result<(), String> {
    // Remember the last local model as the automatic fallback whenever the user
    // picks a non-online model (or the engine booted with a local default).
    if !crate::models::is_groq(&settings.model) && !settings.model.trim().is_empty() {
        settings.default_model = settings.model.clone();
    }
    let st = app.state::<Arc<AppState>>();
    let old = st.settings.lock().unwrap().clone();
    {
        *st.settings.lock().unwrap() = settings.clone();
    }
    crate::settings::save_settings(&settings)?;
    // Restart/stop the loopback HTTP listener when its toggle or port changed.
    crate::http_api::sync(&app, Some(&old), &settings);
    crate::hotkeys::apply_shortcuts(&app, &settings);
    // Re-create/remove the autostart shortcut only when the autostart options
    // actually changed (avoids spawning PowerShell on every settings save).
    if old.auto_start != settings.auto_start || old.auto_start_tray != settings.auto_start_tray {
        crate::autostart::apply_autostart(settings.auto_start, settings.auto_start_tray)?;
    }
    // Notify the UI so its cached settings stay in sync (transcribe-view
    // selections must survive navigating away and back).
    state::emit(&app, "settings-changed", json!({}));
    Ok(())
}

/// Toggle hotkey capture mode: while active, global shortcuts are ignored so
/// the user can press keys without triggering recording. On exit, re-registers
/// the configured shortcuts.
#[tauri::command]
pub fn set_capture_mode(app: AppHandle, active: bool) {
    let st = app.state::<Arc<AppState>>();
    st.capture_mode
        .store(active, std::sync::atomic::Ordering::SeqCst);
    if active {
        let _ = app.global_shortcut().unregister_all();
    } else {
        let settings = st.settings.lock().unwrap().clone();
        crate::hotkeys::apply_shortcuts(&app, &settings);
    }
}

#[tauri::command]
pub fn list_models(app: AppHandle) -> Vec<String> {
    use std::sync::Arc;
    let enabled = app
        .state::<Arc<AppState>>()
        .settings
        .lock()
        .unwrap()
        .enabled_models
        .clone();
    models::MODELS
        .iter()
        .map(|s| s.to_string())
        .filter(|m| enabled.is_empty() || enabled.contains(m))
        .collect()
}

/// The complete model registry as configured by the user's model-enable
/// checkboxes in "Модель и движок". Empty list = everything enabled.
#[tauri::command]
pub fn all_models() -> Vec<String> {
    models::MODELS.iter().map(|s| s.to_string()).collect()
}

/// Paths shown in the model-storage settings UI:
/// "default" — standard Faster Whisper cache, "program" — models folder next to the exe.
#[tauri::command]
pub fn model_dirs() -> Value {
    json!({
        "default": crate::settings::default_model_storage_dir().to_string_lossy().to_string(),
        "program": crate::settings::models_program_dir().to_string_lossy().to_string(),
    })
}

/// Open the native Windows folder picker and return the chosen path
/// (empty string when cancelled).
#[tauri::command]
pub fn pick_model_folder(app: AppHandle) -> Result<String, String> {
    use std::sync::mpsc;
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = mpsc::channel::<Option<tauri_plugin_dialog::FilePath>>();
    app.dialog().file().pick_folder(move |p| {
        let _ = tx.send(p);
    });
    match rx.recv_timeout(std::time::Duration::from_secs(600)) {
        Ok(Some(p)) => Ok(p
            .into_path()
            .map(|x| x.to_string_lossy().to_string())
            .unwrap_or_default()),
        Ok(None) => Ok(String::new()),
        Err(_) => Err("timeout waiting for folder picker".into()),
    }
}

#[tauri::command]
pub fn list_microphones() -> Vec<String> {
    crate::audio::list_input_devices()
}

#[tauri::command]
pub fn retry_transcription(app: AppHandle, entry_id: String, model: String) -> Result<(), String> {
    // History may store "large-v3-turbo (fallback)" — retry needs the plain id.
    let model = model.replace(" (fallback)", "");
    let app2 = app.clone();
    let eid = entry_id.clone();
    std::thread::spawn(move || {
        if let Err(e) = state::retry_transcription(&app2, &eid, &model) {
            state::dbg(&format!("retry failed for {eid}: {e}"));
        }
    });
    Ok(())
}

#[tauri::command]
pub fn delete_history_entry(app: AppHandle, entry_id: String) {
    state::delete_history_entry(&app, &entry_id);
}

#[tauri::command]
pub fn clear_history(app: AppHandle) {
    let st = app.state::<Arc<AppState>>();
    {
        let mut h = st.history.lock().unwrap();
        for e in h.entries.iter() {
            let audio_file = format!("{}_{}.wav", e.session_id, e.id);
            let _ = std::fs::remove_file(crate::settings::temp_dir().join(&audio_file));
        }
        h.entries.clear();
        h.save();
    }
    state::emit(&app, "history-changed", json!({}));
}

#[tauri::command]
pub fn clear_history_except_session(app: AppHandle) {
    let state = app.state::<Arc<AppState>>();
    let session_id = state.session_id;
    let removed = {
        let mut h = state.history.lock().unwrap();
        let (keep, drop): (Vec<_>, Vec<_>) = h
            .entries
            .iter()
            .cloned()
            .partition(|e| e.session_id == session_id);
        let ids: Vec<String> = drop.iter().map(|e| e.id.clone()).collect();
        for e in &drop {
            let audio_file = format!("{}_{}.wav", e.session_id, e.id);
            let _ = std::fs::remove_file(crate::settings::temp_dir().join(&audio_file));
        }
        h.entries = keep;
        h.save();
        ids
    };
    if !removed.is_empty() {
        state::emit(&app, "history-changed", json!({}));
    }
}

#[tauri::command]
pub fn show_main(app: AppHandle, view: String) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
    if !view.is_empty() {
        state::emit(&app, "open-view", json!({"view": view}));
    }
}

#[tauri::command]
pub fn export_config(app: AppHandle) {
    use tauri_plugin_dialog::DialogExt;
    let st = app.state::<Arc<AppState>>();
    let mut settings = st.settings.lock().unwrap().clone();
    // Never ship the Groq key unless the user explicitly opted in.
    if !settings.export_include_groq_key {
        settings.groq_api_key.clear();
    }
    let data = serde_json::to_string_pretty(&settings).unwrap_or_default();
    app.dialog()
        .file()
        .set_file_name("OpenTranscribe-settings.json")
        .add_filter("JSON", &["json"])
        .save_file(move |path| {
            if let Some(p) = path {
                if let Ok(pth) = p.into_path() {
                    let _ = std::fs::write(pth, &data);
                }
            }
        });
}

#[tauri::command]
pub fn import_config(app: AppHandle) {
    use tauri_plugin_dialog::DialogExt;
    let app2 = app.clone();
    app.dialog()
        .file()
        .add_filter("JSON", &["json"])
        .pick_file(move |path| {
            if let Some(p) = path {
                if let Ok(pth) = p.into_path() {
                    if let Ok(txt) = std::fs::read_to_string(&pth) {
                        if let Ok(mut settings) = serde_json::from_str::<Settings>(&txt) {
                            let st = app2.state::<Arc<AppState>>();
                            // Keep the current Groq key if the imported file has none
                            // (exports default to excluding the key).
                            if settings.groq_api_key.trim().is_empty() {
                                settings.groq_api_key =
                                    st.settings.lock().unwrap().groq_api_key.clone();
                            }
                            // Refresh the fallback target from a local model in the import.
                            if !crate::models::is_groq(&settings.model)
                                && !settings.model.trim().is_empty()
                            {
                                settings.default_model = settings.model.clone();
                            }
                            {
                                *st.settings.lock().unwrap() = settings.clone();
                            }
                            let _ = crate::settings::save_settings(&settings);
                            crate::hotkeys::apply_shortcuts(&app2, &settings);
                            let _ = crate::autostart::apply_autostart(
                                settings.auto_start,
                                settings.auto_start_tray,
                            );
                            state::emit(&app2, "settings-changed", json!({}));
                        }
                    }
                }
            }
        });
}

/// Reachability probe of the Groq service — no API key required.
#[tauri::command]
pub fn test_groq_service() -> Value {
    crate::groq::test_service()
}

#[tauri::command]
pub fn open_link(app: AppHandle, url: String) {
    // ShellExecute via the opener plugin — no cmd.exe, hence no console flash.
    let _ = app.opener().open_url(&url, None::<&str>);
}

/// Download the CUDA addon (cuBLAS/NVRTC from PyPI) if an NVIDIA GPU is
/// present and the addon is missing. Runs on a blocking worker so the UI and
/// IPC stay responsive; emits provision-progress events.
#[tauri::command]
pub async fn ensure_cuda(app: AppHandle) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || crate::provision::ensure_cuda_sync(&app))
        .await
        .map_err(|e| e.to_string())?
}

/// First-run hardware acceleration recommendation, taking persisted prompt
/// flags into account. Reusable for future recommendation kinds.
#[tauri::command]
pub fn get_acceleration_prompt(state: State<'_, Arc<AppState>>) -> Value {
    let gpu = state::detect_gpu();
    let settings = state.settings.lock().unwrap();
    crate::prompts::acceleration_prompt(&settings, &gpu)
}

/// Persist a decision for an auxiliary UI prompt (e.g. "cuda_addon": "never").
/// Only "never" suppresses future prompts; closing/cancelling stores nothing.
#[tauri::command]
pub fn set_prompt_flag(app: AppHandle, key: String, decision: String) -> Result<(), String> {
    let st = app.state::<Arc<AppState>>();
    let mut settings = st.settings.lock().unwrap().clone();
    settings.set_prompt_flag(&key, &decision);
    crate::settings::save_settings(&settings)?;
    *st.settings.lock().unwrap() = settings;
    Ok(())
}

/// Catalog of downloadable modules with their current installation status.
#[tauri::command]
pub fn modules_list() -> Vec<Value> {
    crate::modules::modules_list()
}

/// Download and install one module. Runs on a blocking worker so the UI stays
/// responsive; emits `modules-progress` events.
#[tauri::command]
pub async fn modules_download(app: AppHandle, id: String) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || crate::modules::download_sync(&app, &id))
        .await
        .map_err(|e| e.to_string())?
}

/// Verify the installed file (SHA-256 when available).
#[tauri::command]
pub fn modules_verify(id: String) -> Result<Value, String> {
    crate::modules::verify_sync(&id)
}

/// Remove a module previously downloaded into engine/modules (with UI confirmation).
#[tauri::command]
pub fn modules_remove(id: String) -> Result<Value, String> {
    crate::modules::remove_sync(&id)
}

/// Read a UTF-8 text file from the portable data directory.
/// Returns empty string if the file doesn't exist yet.
#[tauri::command]
pub fn read_text_file(name: String) -> Result<String, String> {
    let p = crate::settings::app_data_dir().join(&name);
    if p.exists() {
        std::fs::read_to_string(&p).map_err(|e| e.to_string())
    } else {
        Ok(String::new())
    }
}

/// Write a UTF-8 text file into the portable data directory, creating parent
/// dirs if needed.
#[tauri::command]
pub fn write_text_file(name: String, content: String) -> Result<(), String> {
    let dir = crate::settings::app_data_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(&name), content).map_err(|e| e.to_string())
}

/// Open a text file in the system default editor (Notepad on Windows).
#[tauri::command]
pub fn open_text_file(name: String) -> Result<(), String> {
    let p = crate::settings::app_data_dir().join(&name);
    if !p.exists() {
        return Err(format!("file not found: {}", p.display()));
    }
    std::process::Command::new("cmd")
        .args(["/C", "start", "", &p.to_string_lossy()])
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn quit(app: AppHandle) {
    crate::hotkeys::set_quitting();
    if let Some(engine) = app.state::<Arc<AppState>>().engine.lock().unwrap().as_mut() {
        engine.shutdown();
    }
    app.exit(0);
}

// ── File transcription ──────────────────────────────────────────────────

pub const AUDIO_VIDEO_EXTENSIONS: &[&str] = &[
    "wav", "mp3", "ogg", "flac", "m4a", "aac", "wma", "mp4", "mkv", "avi", "mov", "webm", "flv",
    "wmv", "m4v", "mpg", "mpeg", "ts", "mts",
];

/// Open native Windows file picker for audio/video files.
/// Returns list of chosen paths (empty when cancelled).
#[tauri::command]
pub fn pick_audio_files(app: AppHandle) -> Result<Vec<String>, String> {
    use std::sync::mpsc;
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = mpsc::channel::<Option<Vec<tauri_plugin_dialog::FilePath>>>();
    app.dialog()
        .file()
        .add_filter("Audio/Video", AUDIO_VIDEO_EXTENSIONS)
        .add_filter("Audio", &["wav", "mp3", "ogg", "flac", "m4a", "aac", "wma"])
        .add_filter(
            "Video",
            &[
                "mp4", "mkv", "avi", "mov", "webm", "flv", "wmv", "m4v", "mpg", "mpeg",
            ],
        )
        .pick_files(move |p| {
            let _ = tx.send(p);
        });
    match rx.recv_timeout(std::time::Duration::from_secs(600)) {
        Ok(Some(paths)) => {
            let result: Vec<String> = paths
                .into_iter()
                .filter_map(|p| p.into_path().ok().map(|p| p.to_string_lossy().to_string()))
                .collect();
            Ok(result)
        }
        Ok(None) => Ok(Vec::new()),
        Err(_) => Err("timeout waiting for file picker".into()),
    }
}

/// Open native Windows folder picker for the output directory.
/// Returns chosen path (empty when cancelled).
#[tauri::command]
pub fn pick_output_folder(app: AppHandle) -> Result<String, String> {
    use std::sync::mpsc;
    use tauri_plugin_dialog::DialogExt;
    // Default folder for the output picker = the last used output dir, so
    // choosing a different folder starts from where the app already stores.
    let start_dir = crate::settings::load_settings().transcribe_output_dir;
    let (tx, rx) = mpsc::channel::<Option<tauri_plugin_dialog::FilePath>>();
    let mut dlg = app.dialog().file();
    if !start_dir.is_empty() {
        dlg = dlg.set_directory(start_dir);
    }
    dlg.pick_folder(move |p| {
        let _ = tx.send(p);
    });
    match rx.recv_timeout(std::time::Duration::from_secs(600)) {
        Ok(Some(p)) => Ok(p
            .into_path()
            .map(|x| x.to_string_lossy().to_string())
            .unwrap_or_default()),
        Ok(None) => Ok(String::new()),
        Err(_) => Err("timeout waiting for folder picker".into()),
    }
}

/// Open native Windows folder picker for input directory.
/// Returns list of audio/video file paths found in the chosen folder.
#[tauri::command]
pub fn pick_input_folder(app: AppHandle) -> Result<Vec<String>, String> {
    use std::sync::mpsc;
    use tauri_plugin_dialog::DialogExt;
    let start_dir = crate::settings::load_settings().transcribe_output_dir;
    let (tx, rx) = mpsc::channel::<Option<tauri_plugin_dialog::FilePath>>();
    let mut dlg = app.dialog().file();
    if !start_dir.is_empty() {
        dlg = dlg.set_directory(start_dir);
    }
    dlg.pick_folder(move |p| {
        let _ = tx.send(p);
    });
    let folder = match rx.recv_timeout(std::time::Duration::from_secs(600)) {
        Ok(Some(p)) => p.into_path().map_err(|_| "invalid path".to_string())?,
        Ok(None) => return Ok(Vec::new()),
        Err(_) => return Err("timeout waiting for folder picker".into()),
    };
    let audio_video_exts: std::collections::HashSet<&str> =
        AUDIO_VIDEO_EXTENSIONS.iter().copied().collect();
    let mut files = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&folder) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                    if audio_video_exts.contains(ext.to_lowercase().as_str()) {
                        files.push(path.to_string_lossy().to_string());
                    }
                }
            }
        }
    }
    files.sort();
    Ok(files)
}

/// Expand dropped/picked paths into audio/video files. Directories are scanned
/// for media files; `recursive=false` takes only the folder's own files and
/// reports `nested=true` if any subfolder contains media (so the UI can ask the
/// user whether to include nested folders too).
#[tauri::command]
pub fn expand_drop_paths(paths: Vec<String>, recursive: bool) -> Result<serde_json::Value, String> {
    fn is_media(p: &std::path::Path) -> bool {
        p.extension()
            .and_then(|e| e.to_str())
            .map(|e| AUDIO_VIDEO_EXTENSIONS.contains(&e.to_lowercase().as_str()))
            .unwrap_or(false)
    }
    fn has_media(dir: &std::path::Path) -> bool {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for en in rd.flatten() {
                let p = en.path();
                if p.is_dir() {
                    if has_media(&p) {
                        return true;
                    }
                } else if is_media(&p) {
                    return true;
                }
            }
        }
        false
    }
    fn scan(
        dir: &std::path::Path,
        recursive: bool,
        out: &mut Vec<std::path::PathBuf>,
        nested: &mut bool,
    ) {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for en in rd.flatten() {
                let p = en.path();
                if p.is_dir() {
                    if recursive {
                        scan(&p, true, out, nested);
                    } else if has_media(&p) {
                        *nested = true;
                    }
                } else if is_media(&p) {
                    out.push(p);
                }
            }
        }
    }

    let mut seen = std::collections::HashSet::new();
    let mut files: Vec<String> = Vec::new();
    let mut nested = false;
    for path in paths {
        let p = std::path::Path::new(&path);
        if p.is_dir() {
            if !recursive && has_media(p) && dir_has_subdirs(p) {
                nested = true;
            }
            let mut found: Vec<std::path::PathBuf> = Vec::new();
            scan(p, recursive, &mut found, &mut nested);
            for f in found {
                if let Ok(c) = std::fs::canonicalize(&f) {
                    let key = c.to_string_lossy().to_string();
                    if !seen.contains(&key) {
                        seen.insert(key.clone());
                        files.push(key);
                    }
                }
            }
        } else if p.is_file() && is_media(p) {
            if let Ok(c) = std::fs::canonicalize(p) {
                let key = c.to_string_lossy().to_string();
                if !seen.contains(&key) {
                    seen.insert(key.clone());
                    files.push(key);
                }
            }
        }
    }
    files.sort();
    Ok(serde_json::json!({ "files": files, "nested": nested }))
}

/// Download one pasted URL to disk from the URL dialog. Runs off the UI thread,
/// so closing the dialog never cancels or blocks the download itself.
#[tauri::command]
pub async fn download_url_media(
    app: AppHandle,
    url: String,
    limit_gb: f64,
) -> Result<Value, String> {
    let downloaded = tauri::async_runtime::spawn_blocking(move || {
        crate::url_media::download(&app, &url, limit_gb)
    })
    .await
    .map_err(|e| format!("задача загрузки URL прервана: {e}"))??;
    serde_json::to_value(downloaded).map_err(|e| e.to_string())
}

fn dir_has_subdirs(dir: &std::path::Path) -> bool {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for en in rd.flatten() {
            if en.path().is_dir() {
                return true;
            }
        }
    }
    false
}

/// Native folder picker returning the chosen DIRECTORY (not its files), so the
/// same "include nested folders?" question reuses the drop-paths flow.
#[tauri::command]
pub fn pick_input_folder_dir(app: AppHandle) -> Result<String, String> {
    use std::sync::mpsc;
    use tauri_plugin_dialog::DialogExt;
    let start_dir = crate::settings::load_settings().transcribe_output_dir;
    let (tx, rx) = mpsc::channel::<Option<tauri_plugin_dialog::FilePath>>();
    let mut dlg = app.dialog().file();
    if !start_dir.is_empty() {
        dlg = dlg.set_directory(start_dir);
    }
    dlg.pick_folder(move |p| {
        let _ = tx.send(p);
    });
    match rx.recv_timeout(std::time::Duration::from_secs(600)) {
        Ok(Some(p)) => Ok(p
            .into_path()
            .map(|x| x.to_string_lossy().to_string())
            .unwrap_or_default()),
        Ok(None) => Ok(String::new()),
        Err(_) => Err("timeout waiting for folder picker".into()),
    }
}

/// Ask the user whether to include nested folders: "Добавить всё" -> true,
/// "Только эту папку" -> false.
#[tauri::command]
pub fn ask_include_nested(app: AppHandle) -> Result<bool, String> {
    use std::sync::mpsc;
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
    let (tx, rx): (mpsc::Sender<bool>, mpsc::Receiver<bool>) = mpsc::channel();
    app.dialog()
        .message("В выбранной папке есть вложенные папки с файлами.")
        .title("Добавить вложенные папки?")
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Добавить всё".into(),
            "Только эту папку".into(),
        ))
        .show(move |ok| {
            let _ = tx.send(ok);
        });
    match rx.recv_timeout(std::time::Duration::from_secs(600)) {
        Ok(true) => Ok(true),
        _ => Ok(false),
    }
}

/// Names shown in the file rows the moment files are added. Resolves collisions
/// against results already on disk and against names already queued, so the
/// preview is exactly what will be written if the user starts now. Returns the
/// real RESULT name with the output extension (e.g. `test_2.txt`), so the row
/// can show `test.mp3 → test_2.txt`. The backends strip the extension again
/// with `output_stem_for` when writing the file.
#[tauri::command]
pub fn preview_output_names(
    output_dir: String,
    files: Vec<String>,
    format: String,
    queued_names: Vec<String>,
    names: Option<Vec<String>>,
) -> Vec<String> {
    let ext = crate::subtitles::extension(&format);
    state::resolve_output_names_seeded(
        &output_dir,
        &files,
        names.as_deref(),
        &format,
        &queued_names,
    )
    .into_iter()
    .map(|stem| format!("{stem}.{ext}"))
    .collect()
}

/// Reserve an output name by creating an empty placeholder file. `create_new`
/// is atomic, so two tabs starting at the same time can never claim the same
/// name: one gets `test.txt`, the other is forced to `test_2.txt`. Existence
/// alone decides ownership — size is irrelevant. The engine later writes the
/// real result into exactly this path, replacing the empty placeholder.
#[tauri::command]
pub fn claim_output_file(output_dir: String, name: String) -> Result<String, String> {
    let lower = name.to_ascii_lowercase();
    let (stem, ext) = if let Some((s, ext)) = [".md", ".txt", ".srt", ".vtt"]
        .iter()
        .find_map(|e| lower.strip_suffix(e).map(|s| (s, *e)))
    {
        (&name[..s.len()], ext.strip_prefix('.').unwrap_or("txt"))
    } else {
        (name.as_str(), "txt")
    };
    // Never let a typed name escape the output folder.
    let base = std::path::Path::new(stem)
        .file_name()
        .map(|v| v.to_string_lossy().to_string())
        .unwrap_or_else(|| stem.to_string());
    if base.is_empty() {
        return Err("пустое имя результата".into());
    }
    std::fs::create_dir_all(&output_dir).map_err(|e| e.to_string())?;

    for i in 0..10_000 {
        let candidate = if i == 0 {
            base.clone()
        } else {
            format!("{base}_{}", i + 1)
        };
        let dir = std::path::Path::new(&output_dir);
        // The translated twin of the same stem is part of the same job, so it
        // must be free too (same check the old batch-start resolver did).
        if dir.join(format!("translated_{candidate}.{ext}")).exists() {
            continue;
        }
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dir.join(format!("{candidate}.{ext}")))
        {
            Ok(_) => return Ok(format!("{candidate}.{ext}")),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("не удалось подобрать свободное имя результата".into())
}

#[cfg(test)]
mod speaker_name_tests {
    use crate::neo::apply_speaker_names;

    #[test]
    fn only_line_labels_are_renamed() {
        let text = "Speaker_1: privet\nSpeaker_2: on skazal Speaker 2 vsluh\nSpeaker_3: lishniy";
        let names = vec!["Anna".to_string(), "Boris".to_string()];
        let out = apply_speaker_names(text, Some(&names));
        assert_eq!(
            out,
            "Anna: privet\nBoris: on skazal Speaker 2 vsluh\nSpeaker_3: lishniy"
        );
    }

    #[test]
    fn zero_based_labels_map_to_the_same_first_name() {
        let text = "Speaker_0: first\nSpeaker_1: second";
        let names = vec!["Anna".to_string(), "Boris".to_string()];
        assert_eq!(
            apply_speaker_names(text, Some(&names)),
            "Anna: first\nBoris: second"
        );
    }

    #[test]
    fn empty_name_keeps_original_label() {
        let text = "Speaker_2: test";
        let names = vec!["Anna".to_string(), String::new()];
        assert_eq!(apply_speaker_names(text, Some(&names)), "Speaker_2: test");
    }
}

#[cfg(test)]
mod claim_tests {
    use super::claim_output_file;

    #[test]
    fn second_claim_gets_suffix_even_though_the_first_file_is_empty() {
        let dir = std::env::temp_dir().join(format!("OpenTranscribe_claim_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.to_string_lossy().to_string();

        let first = claim_output_file(path.clone(), "test.txt".into()).unwrap();
        assert_eq!(first, "test.txt");
        // The placeholder is empty — it still counts as claimed.
        assert_eq!(std::fs::metadata(dir.join("test.txt")).unwrap().len(), 0);

        let second = claim_output_file(path.clone(), "test.txt".into()).unwrap();
        assert_eq!(second, "test_2.txt");

        let third = claim_output_file(path, "test.txt".into()).unwrap();
        assert_eq!(third, "test_3.txt");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod cleanup_tests {
    use super::cleanup_empty_outputs;

    #[test]
    fn removes_only_empty_txt_and_md_results() {
        let dir = std::env::temp_dir().join(format!("OpenTranscribe_cleanup_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let empty = dir.join("cancelled.txt");
        let empty_md = dir.join("cancelled.md");
        let written = dir.join("finished.txt");
        let other = dir.join("keep.wav");
        std::fs::write(&empty, b"").unwrap();
        std::fs::write(&empty_md, b"").unwrap();
        std::fs::write(&written, b"real result").unwrap();
        std::fs::write(&other, b"").unwrap();

        let paths = [
            empty.clone(),
            empty_md.clone(),
            written.clone(),
            other.clone(),
        ]
        .iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect();
        cleanup_empty_outputs(paths).unwrap();

        assert!(!empty.exists());
        assert!(!empty_md.exists());
        assert!(written.exists());
        assert!(other.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Remove empty result placeholders left behind by a cancelled batch. A real
/// result is never zero bytes after a successful write, and size is the only
/// criterion — the engine owns the path once it starts writing into it.
#[tauri::command]
pub fn cleanup_empty_outputs(paths: Vec<String>) -> Result<(), String> {
    for p in paths {
        let path = std::path::Path::new(&p);
        let ext = path
            .extension()
            .and_then(|v| v.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !["txt", "md", "srt", "vtt"].contains(&ext.as_str()) {
            continue;
        }
        if let Ok(meta) = std::fs::metadata(path) {
            if meta.is_file() && meta.len() == 0 {
                let _ = std::fs::remove_file(path);
            }
        }
    }
    Ok(())
}

/// Start sequential transcription of multiple files in a background thread.
/// Emits file-transcription-progress events: { index, total, file, phase, text?, error? }
#[tauri::command]
pub fn transcribe_files(
    app: AppHandle,
    files: Vec<String>,
    output_dir: String,
    model: String,
    format: String,
    language: Option<String>,
    translate: bool,
    translate_to: Option<String>,
    keep_temp_wav: bool,
    keep_original: bool,
    merge: bool,
    merge_filenames: bool,
    merge_keep_separate: bool,
    output_names: Option<Vec<String>>,
) -> Result<(), String> {
    if files.is_empty() {
        return Err("no files to transcribe".into());
    }
    // File transcription needs ffmpeg (video→audio, large-file re-encode for
    // Groq). Blocks the command but emits visible progress while downloading.
    if let Err(e) = crate::ffmpeg::ensure(&app) {
        crate::state::dbg(&format!("ffmpeg ensure failed: {e}"));
    }
    let app2 = app.clone();
    std::thread::spawn(move || {
        let lang = language.unwrap_or_default();
        let to = translate_to.unwrap_or_default();
        if let Err(e) = state::transcribe_files_thread(
            &app2,
            &files,
            &output_dir,
            &model,
            &format,
            &lang,
            translate,
            &to,
            keep_temp_wav,
            keep_original,
            merge,
            merge_filenames,
            merge_keep_separate,
            output_names.as_deref(),
        ) {
            state::dbg(&format!("transcribe_files failed: {e}"));
        }
    });
    Ok(())
}

/// Cancel the running file transcription.
#[tauri::command]
pub fn cancel_transcription(app: AppHandle) {
    let st = app.state::<Arc<AppState>>();
    state::cancel_transcription(&st);
}

/// Unload the dictation model from VRAM (GPU memory). The engine process stays
/// alive and silent; the next microphone dictation reloads the model, so its
/// first result takes longer. Used to free VRAM e.g. before a long file
/// transcription or a game.
#[tauri::command]
pub fn clear_vram(app: AppHandle) -> Result<(), String> {
    let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();
    if state.is_recording() {
        return Err("recording in progress".into());
    }
    let mut guard = state.engine.lock().unwrap();
    let Some(client) = guard.as_mut() else {
        // Engine not running — nothing holds the GPU.
        return Ok(());
    };
    client.call(&mut json!({ "cmd": "unload" }))?;
    state.loaded.lock().unwrap().take();
    state::dbg("clear_vram: dictation model unloaded");
    Ok(())
}

/// Cancel only the currently running file; the batch keeps going.
#[tauri::command]
pub fn cancel_file_transcription(app: AppHandle, _file: String) {
    let st = app.state::<Arc<AppState>>();
    state::cancel_file_transcription(&st);
}

/// Stop the whole «По голосам» batch after the current file finishes.
#[tauri::command]
pub fn cancel_diarization() {
    crate::neo::cancel_diarize_all();
}

/// Skip/cancel one file of a running «По голосам» batch.
#[tauri::command]
pub fn cancel_diarize_file(file: String) {
    crate::neo::cancel_diarize_file(file);
}

/// Absolute path of the recordings/temp folder (wav files, etc.).
#[tauri::command]
pub fn get_recording_dir() -> Result<String, String> {
    Ok(crate::settings::temp_dir().to_string_lossy().to_string())
}

/// Open a folder in Explorer, or reveal a file (selected) in Explorer.
/// Reveal uses SHOpenFolderAndSelectItems and highlights the exact file.
/// The work is spawned so the UI button responds instantly.
#[tauri::command]
pub fn open_in_explorer(path: String) -> Result<(), String> {
    #[cfg(windows)]
    {
        std::thread::spawn(move || {
            let p = std::path::Path::new(&path);
            if p.is_dir() {
                let _ = open_folder_in_explorer(p);
                return;
            }
            // Try to reveal the exact file; fall back to opening its parent folder.
            if reveal_in_explorer(p).is_err() {
                let parent = p.parent().unwrap_or(p);
                let _ = open_folder_in_explorer(parent);
            }
        });
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Ok(())
    }
}

/// Open a finished result in the system default text editor (Notepad on
/// Windows). Only our own result extensions are accepted — this command comes
/// from a result row, never from a free-form path field.
#[tauri::command]
pub fn open_result_file(path: String) -> Result<(), String> {
    let p = std::path::Path::new(&path);
    if !p.is_file() {
        return Err(format!("file not found: {}", p.display()));
    }
    let ext = p
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !["txt", "md", "srt", "vtt"].contains(&ext.as_str()) {
        return Err(format!("unsupported result file: {}", p.display()));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("cmd")
            .args(["/C", "start", "", &p.to_string_lossy()])
            .creation_flags(0x08000000) // CREATE_NO_WINDOW — no console flash
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(windows))]
    {
        let _ = p;
    }
    Ok(())
}

#[cfg(windows)]
fn open_folder_in_explorer(dir: &std::path::Path) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let mut cmd = Command::new("explorer.exe");
    cmd.arg(dir);
    cmd.stdout(Stdio::null());
    cmd.stderr(Stdio::null());
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("explorer spawn failed: {e}"))
}

/// Highlight a single file in Explorer via the Win32 Shell API.
/// (Created only on Windows builds.)
#[cfg(windows)]
fn reveal_in_explorer(path: &std::path::Path) -> Result<(), String> {
    use core::ffi::c_void;
    use windows_sys::Win32::System::Com::{
        CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED,
    };
    use windows_sys::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows_sys::Win32::UI::Shell::{
        ILClone, ILFindLastID, ILRemoveLastID, SHOpenFolderAndSelectItems, SHParseDisplayName,
    };

    unsafe {
        let _ = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);

        let file_wide: Vec<u16> = path
            .to_string_lossy()
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut file_pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        let hr = SHParseDisplayName(
            file_wide.as_ptr(),
            std::ptr::null_mut(),
            &mut file_pidl,
            0,
            std::ptr::null_mut(),
        );
        if hr != 0 {
            return Err(format!("SHParseDisplayName(file) failed: 0x{hr:x}"));
        }

        // Derive the parent folder PIDL from the file PIDL to avoid a second
        // SHParseDisplayName (it can be noticeably slow).
        let folder_pidl = ILClone(file_pidl);
        if folder_pidl.is_null() {
            CoTaskMemFree(file_pidl as *mut c_void);
            return Err("ILClone failed".to_string());
        }
        if ILRemoveLastID(folder_pidl) == 0 {
            CoTaskMemFree(folder_pidl as *mut c_void);
            CoTaskMemFree(file_pidl as *mut c_void);
            return Err("ILRemoveLastID failed".to_string());
        }

        let child = ILFindLastID(file_pidl) as *const ITEMIDLIST;
        let hr2 = SHOpenFolderAndSelectItems(folder_pidl as *const ITEMIDLIST, 1, &child, 0);

        CoTaskMemFree(folder_pidl as *mut c_void);
        CoTaskMemFree(file_pidl as *mut c_void);
        if hr2 != 0 {
            return Err(format!("SHOpenFolderAndSelectItems failed: 0x{hr2:x}"));
        }
        Ok(())
    }
}

// ── Boltun VK-бот (папка vkbot) ──────────────────────────────────────

#[tauri::command]
pub fn vkbot_status() -> Value {
    crate::vkbot::status()
}

#[tauri::command]
pub fn vkbot_start() -> Result<Value, String> {
    crate::vkbot::start()
}

#[tauri::command]
pub fn vkbot_stop() -> Result<Value, String> {
    crate::vkbot::stop()
}

#[tauri::command]
pub fn vkbot_save_config(config: Value) -> Result<Value, String> {
    crate::vkbot::save_config(&config)
}

#[tauri::command]
pub fn vkbot_set_autostart(enabled: bool) -> Result<Value, String> {
    crate::vkbot::set_autostart(enabled)
}

#[tauri::command]
pub fn vkbot_open_log() -> Result<(), String> {
    crate::vkbot::open_log()
}
