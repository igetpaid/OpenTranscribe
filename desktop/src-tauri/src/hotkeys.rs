use crate::settings::Settings;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

static QUITTING: AtomicBool = AtomicBool::new(false);

pub fn set_quitting() {
    QUITTING.store(true, Ordering::SeqCst);
}

pub fn is_quitting() -> bool {
    QUITTING.load(Ordering::SeqCst)
}

/// (Re)register the configured hotkeys. The event handler is installed once via
/// the plugin Builder in lib.rs.
pub fn apply_shortcuts(app: &AppHandle, settings: &Settings) {
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();
    for key in [settings.hold_key.as_str(), settings.toggle_key.as_str(), settings.translate_hold_key.as_str(), settings.translate_toggle_key.as_str()] {
        if key.is_empty() {
            continue;
        }
        if let Ok(sc) = Shortcut::try_from(key) {
            if let Err(e) = gs.register(sc) {
                eprintln!("[OpenTranscribe] register shortcut {key}: {e}");
            }
        } else {
            eprintln!("[OpenTranscribe] invalid shortcut key: {key}");
        }
    }
}
