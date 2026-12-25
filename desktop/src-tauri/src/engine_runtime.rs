//! Self-extracting PyInstaller runtime (`_internal`) for the installed app.
//!
//! The engine is built as a PyInstaller `onedir` bundle: the small
//! `OpenTranscribe-engine.exe` loader needs its sibling `_internal` folder
//! (~221 MB of Python + ctranslate2/onnxruntime/av/numpy) to run at all.
//! The installer ships that folder as one compressed `_internal.zip`
//! resource and we unpack it once, on first launch. If the folder already
//! exists (dev build or subsequent launches), nothing is done.

use serde_json::json;
use std::path::{Component, Path, PathBuf};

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

/// Ensure `engine/_internal` is present before spawning the engine.
pub fn ensure(app: &tauri::AppHandle) -> Result<(), String> {
    if ready_marker().is_file() {
        return Ok(());
    }
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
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
        crate::state::emit(app, "provision-failed", json!({"phase": "engine", "error": err}));
        return Err(err);
    }

    let dest_root = crate::settings::exe_dir().join("engine");
    crate::state::dbg(&format!("engine runtime: unpacking {}", archive.display()));
    crate::state::emit(app, "provision-progress", json!({"phase": "engine", "label": "Движок", "percent": 1}));

    let result = unpack(&archive, &dest_root);
    match result {
        Ok(()) => {
            crate::state::emit(app, "provision-done", json!({"ok": true}));
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(dest_root.join("_internal"));
            let err = format!("engine runtime: распаковка не удалась: {e}");
            crate::state::dbg(&err);
            crate::state::emit(app, "provision-failed", json!({"phase": "engine", "error": err}));
            Err(err)
        }
    }
}

fn unpack(archive: &Path, dest_root: &Path) -> Result<(), String> {
    let file = std::fs::File::open(archive).map_err(|e| format!("открыть архив: {e}"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("архив повреждён: {e}"))?;
    std::fs::create_dir_all(dest_root).map_err(|e| format!("создать папку: {e}"))?;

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
            std::fs::create_dir_all(&out).map_err(|e| format!("создать папку: {e}"))?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("создать папку: {e}"))?;
        }
        let mut dst = std::fs::File::create(&out).map_err(|e| format!("создать файл: {e}"))?;
        std::io::copy(&mut entry, &mut dst).map_err(|e| format!("распаковать: {e}"))?;
    }
    if !ready_marker().is_file() {
        return Err("python311.dll не найден после распаковки".into());
    }
    Ok(())
}
