//! Self-extracting PyInstaller runtime (`_internal`) for the installed app.
//!
//! The engine is built as a PyInstaller `onedir` bundle: the small
//! `OpenTranscribe-engine.exe` loader needs its sibling `_internal` folder
//! (~221 MB of Python + ctranslate2/onnxruntime/av/numpy) to run at all.
//! The installer ships that folder as one compressed `_internal.zip`
//! resource and we unpack it once, on first launch, on a background thread so
//! startup never freezes the UI. If the folder already exists (dev build or
//! subsequent launches), nothing is done.

use serde_json::json;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn ready_marker() -> PathBuf {
    crate::settings::exe_dir()
        .join("engine")
        .join("_internal")
        .join("python311.dll")
}

fn archive_path() -> PathBuf {
    crate::settings::exe_dir()
        .join("engine")
        .join("_internal.zip")
}

/// Start unpacking on a worker thread; returns immediately so the main window
/// can render during first launch. `wait_ready()` is called before the engine
/// process is spawned.
pub fn ensure(app: &AppHandle) -> Result<(), String> {
    if ready_marker().is_file() {
        return Ok(());
    }
    let archive = archive_path();
    if !archive.is_file() {
        let err = format!(
            "Движок не найден: отсутствует {} и {}. Переустановите приложение.",
            ready_marker().display(),
            archive.display()
        );
        crate::state::dbg(&err);
        let _ = app.emit("provision-failed", json!({"phase": "engine", "error": err}));
        return Err(err);
    }

    let handle = app.clone();
    std::thread::spawn(move || {
        if let Err(e) = unpack_background(&handle, &archive) {
            let _ = handle.emit("provision-failed", json!({"phase": "engine", "error": e}));
        }
    });
    Ok(())
}

/// Block until the background unpack finishes (or the archive is missing).
/// Called from the engine-spawn worker, never from the UI thread.
pub fn wait_ready(timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        if ready_marker().is_file() {
            return Ok(());
        }
        let archive = archive_path();
        if !archive.is_file() {
            // Development build: engine/_internal is provided directly, no zip.
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err("Распаковка движка не завершилась вовремя. Перезапустите приложение.".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn unpack_background(app: &AppHandle, archive: &Path) -> Result<(), String> {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if ready_marker().is_file() {
        let _ = app.emit("provision-done", json!({"ok": true}));
        return Ok(());
    }
    let dest_root = crate::settings::exe_dir().join("engine");
    let total = std::fs::metadata(archive).map(|m| m.len()).unwrap_or(0);
    crate::state::dbg(&format!("engine runtime: unpacking {}", archive.display()));
    let _ = app.emit("provision-progress", json!({"phase": "engine", "label": "Движок", "percent": 1}));

    let result = unpack(archive, &dest_root, Some((app, total)));
    match result {
        Ok(()) => {
            let _ = app.emit("provision-done", json!({"ok": true}));
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(dest_root.join("_internal"));
            let err = format!("engine runtime: распаковка не удалась: {e}");
            crate::state::dbg(&err);
            Err(err)
        }
    }
}

fn unpack(
    archive: &Path,
    dest_root: &Path,
    progress: Option<(&AppHandle, u64)>,
) -> Result<(), String> {
    let file = std::fs::File::open(archive).map_err(|e| format!("открыть архив: {e}"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("архив повреждён: {e}"))?;
    std::fs::create_dir_all(dest_root).map_err(|e| e.to_string())?;

    let mut done = 0u64;
    let mut last_pct = 1u64;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| format!("запись архива: {e}"))?;
        let rel = entry.name().replace('\\', "/");
        let mut out = dest_root.to_path_buf();
        for comp in Path::new(&rel).components() {
            match comp {
                Component::Normal(c) => out.push(c),
                _ => return Err(format!("небезопасный путь в архиве: {rel}")),
            }
        }
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut dst = std::fs::File::create(&out).map_err(|e| format!("создать файл: {e}"))?;
        let copied = std::io::copy(&mut entry, &mut dst).map_err(|e| format!("распаковать: {e}"))?;
        done += copied;
        if let Some((app, total)) = progress {
            if total > 0 {
                let pct = ((done * 100) / total).min(100) as u64;
                if pct >= last_pct.saturating_add(2) {
                    last_pct = pct;
                    let _ = app.emit(
                        "provision-progress",
                        json!({"phase": "engine", "label": "Движок", "percent": pct}),
                    );
                }
            }
        }
    }
    if !ready_marker().is_file() {
        return Err("python311.dll не найден после распаковки".into());
    }
    Ok(())
}
