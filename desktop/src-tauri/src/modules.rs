//! Реестр скачиваемых модулей (модели, рантаймы, дополнения).
//!
//! Каталог лежит в `engine/modules.json` рядом с исполняемым файлом; если его
//! нет (например, dev-сборка), используется копия, вшитая в бинарник через
//! include_str!. Файлы самих модулей НЕ хранятся в Git и не вшиваются в exe —
//! они скачиваются по ссылке с проверкой SHA-256 и кладутся в `engine/...`.

use crate::settings;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::{atomic::{AtomicU64, Ordering}, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter};

const CATALOG_EMBEDDED: &str = include_str!("../../../engine/modules.json");
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

static IN_FLIGHT: Mutex<Vec<String>> = Mutex::new(Vec::new());

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleLink {
    pub label: String,
    pub url: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleItem {
    pub id: String,
    pub group: String,
    #[serde(default)]
    pub kind: String,
    pub title: String,
    #[serde(default)]
    pub purpose: String,
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub extract: String,
    #[serde(default)]
    pub expected: Vec<String>,
    #[serde(default)]
    pub links: Vec<ModuleLink>,
}

#[derive(Deserialize)]
struct Catalog {
    #[serde(default)]
    items: Vec<ModuleItem>,
}

pub fn catalog() -> Vec<ModuleItem> {
    let external = settings::exe_dir().join("engine").join("modules.json");
    let raw = std::fs::read_to_string(&external)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| CATALOG_EMBEDDED.to_string());
    match serde_json::from_str::<Catalog>(&raw) {
        Ok(c) => c.items,
        Err(e) => {
            state_dbg(&format!("modules: bad catalog ({e}), using embedded copy"));
            serde_json::from_str::<Catalog>(CATALOG_EMBEDDED)
                .map(|c| c.items)
                .unwrap_or_default()
        }
    }
}

fn state_dbg(msg: &str) {
    crate::state::dbg(msg);
}

fn engine_dir() -> PathBuf {
    settings::exe_dir().join("engine")
}

fn target_dir(item: &ModuleItem) -> PathBuf {
    engine_dir().join(&item.target)
}

fn target_file(item: &ModuleItem) -> PathBuf {
    let dir = target_dir(item);
    if item.extract.is_empty() {
        dir.join(&item.file)
    } else {
        dir.join(&item.extract).join(&item.file)
    }
}

/// Actual installed path (for logs / UI), may be the legacy `engine/neo/...`
/// location or an extracted runtime folder.
fn installed_path(item: &ModuleItem) -> PathBuf {
    if item.kind == "info" {
        return PathBuf::new();
    }
    if item.extract.is_empty() {
        target_file(item)
    } else {
        target_dir(item).join(&item.extract)
    }
}

fn is_ready(item: &ModuleItem) -> bool {
    if item.kind == "info" {
        return true;
    }
    if !item.expected.is_empty() {
        let base = target_dir(item).join(&item.extract);
        return item.expected.iter().all(|f| base.join(f).is_file());
    }
    !item.file.is_empty() && target_file(item).is_file()
}

fn is_removable(item: &ModuleItem) -> bool {
    item.target.starts_with("modules/")
}

fn status(item: &ModuleItem) -> &'static str {
    if item.kind == "info" {
        "external"
    } else if is_ready(item) {
        "installed"
    } else {
        "missing"
    }
}

/// Path to an installed module, for callers that need to pass it to a runtime.
pub fn module_path(id: &str) -> Result<PathBuf, String> {
    let item = find(id)?;
    if !is_ready(&item) {
        return Err(format!("Модуль «{}» не установлен", item.title));
    }
    Ok(installed_path(&item))
}

pub fn modules_list() -> Vec<Value> {
    catalog()
        .into_iter()
        .map(|m| {
            json!({
                "id": m.id,
                "group": m.group,
                "kind": m.kind,
                "title": m.title,
                "purpose": m.purpose,
                "target": m.target,
                "file": m.file,
                "size": m.size,
                "license": m.license,
                "url": m.url,
                "links": m.links,
                "status": status(&m),
                "path": installed_path(&m).to_string_lossy(),
                "removable": is_removable(&m),
            })
        })
        .collect()
}

fn find(id: &str) -> Result<ModuleItem, String> {
    catalog()
        .into_iter()
        .find(|m| m.id == id)
        .ok_or_else(|| format!("Неизвестный модуль: {id}"))
}

pub(crate) fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path)
        .map_err(|e| format!("не удалось открыть {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn emit_progress(app: &AppHandle, id: &str, phase: &str, label: &str, done: u64, total: u64) {
    let percent = if total > 0 {
        ((done as f64 * 100.0 / total as f64) as u32).min(100)
    } else {
        0
    };
    let _ = app.emit(
        "modules-progress",
        json!({
            "id": id,
            "phase": phase,
            "label": label,
            "done": done,
            "total": total,
            "percent": percent,
        }),
    );
}

fn fetch(item: &ModuleItem, app: &AppHandle, dest: &Path) -> Result<(), String> {
    let resp = ureq::get(&item.url)
        .timeout(Duration::from_secs(180))
        .call()
        .map_err(|e| format!("{e}"))?;
    let total = resp
        .header("Content-Length")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(item.size);
    let mut reader = resp.into_reader();
    let mut file = std::fs::File::create(dest).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 1 << 20];
    let done = AtomicU64::new(0);
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("ошибка чтения сети: {e}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        let now = done.fetch_add(n as u64, Ordering::SeqCst) + n as u64;
        emit_progress(app, &item.id, "download", &item.title, now, total);
    }
    drop(file);
    Ok(())
}

fn extract_archive(archive: &Path, dest: &Path, item: &ModuleItem) -> Result<(), String> {
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let flag = if item.file.ends_with(".zip") { "-xf" } else { "-xzf" };
    let status = std::process::Command::new("tar")
        .arg(flag)
        .arg(archive)
        .arg("-C")
        .arg(dest)
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| format!("не удалось запустить tar.exe: {e}"))?;
    if !status.success() {
        return Err(format!("tar.exe не смог распаковать {}", item.file));
    }
    let base = dest.join(&item.extract);
    let missing: Vec<&str> = item
        .expected
        .iter()
        .map(|f| f.as_str())
        .filter(|f| !base.join(f).is_file())
        .collect();
    if !missing.is_empty() {
        return Err(format!("в архиве отсутствуют файлы: {}", missing.join(", ")));
    }
    Ok(())
}

fn download_inner(app: &AppHandle, item: &ModuleItem) -> Result<(), String> {
    if item.url.is_empty() || item.file.is_empty() {
        return Err(format!(
            "«{}» не скачивается автоматически — используйте ссылку на странице модуля",
            item.title
        ));
    }
    if is_ready(item) {
        return Ok(());
    }
    emit_progress(app, &item.id, "start", &item.title, 0, item.size);
    let dest = target_dir(item);
    std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
    let dl_dir = settings::temp_dir().join("modules_dl");
    std::fs::create_dir_all(&dl_dir).map_err(|e| e.to_string())?;
    let archive = dl_dir.join(format!("{}.part", item.id));

    match fetch(item, app, &archive).and_then(|_| {
        if item.sha256.is_empty() {
            return Ok(());
        }
        let got = sha256_file(&archive)?;
        if !got.eq_ignore_ascii_case(&item.sha256) {
            return Err(format!(
                "SHA-256 не совпал: ожидался {}, получен {}. Файл удалён — проверьте соединение или скачайте вручную",
                item.sha256, got
            ));
        }
        Ok(())
    }) {
        Ok(()) => {}
        Err(e) => {
            let _ = std::fs::remove_file(&archive);
            return Err(format!("Не удалось скачать «{}»: {e}", item.title));
        }
    }

    let result = if item.extract.is_empty() {
        let final_path = dest.join(&item.file);
        std::fs::rename(&archive, &final_path)
            .map_err(|e| format!("не удалось переместить файл в {}: {e}", final_path.display()))
    } else {
        extract_archive(&archive, &dest, item)
    };
    let _ = std::fs::remove_file(&archive);
    result.map_err(|e| format!("Не удалось установить «{}»: {e}", item.title))?;

    if !is_ready(item) {
        return Err(format!(
            "«{}» скачан, но файлы не найдены в {}",
            item.title,
            installed_path(item).display()
        ));
    }
    emit_progress(app, &item.id, "done", &item.title, item.size, item.size);
    Ok(())
}

pub fn download_sync(app: &AppHandle, id: &str) -> Result<Value, String> {
    let item = find(id)?;
    let mut guard = IN_FLIGHT.lock().unwrap();
    if guard.contains(&id.to_string()) {
        return Err("модуль уже скачивается".into());
    }
    guard.push(id.to_string());
    drop(guard);
    let result = download_inner(app, &item);
    IN_FLIGHT.lock().unwrap().retain(|x| x != id);
    match result {
        Ok(()) => Ok(json!({ "ok": true, "id": id, "status": status(&item) })),
        Err(e) => {
            let _ = app.emit(
                "modules-progress",
                json!({ "id": id, "phase": "error", "label": item.title, "error": e }),
            );
            Err(e)
        }
    }
}

/// Auto-download of everything the caller needs. Missing modules are fetched
/// with progress events; any failure is a hard error with a clear message —
/// no silent fallback to another model.
pub fn ensure_sync(app: &AppHandle, ids: &[&str]) -> Result<(), String> {
    for id in ids {
        let item = find(id)?;
        if is_ready(&item) {
            continue;
        }
        // If the UI is already downloading this module, wait for it instead of
        // starting a second download of the same file.
        loop {
            let busy = IN_FLIGHT.lock().unwrap().contains(&(*id).to_string());
            if !busy {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        if is_ready(&item) {
            continue;
        }
        download_sync(app, id)?;
    }
    Ok(())
}

pub fn verify_sync(id: &str) -> Result<Value, String> {
    let item = find(id)?;
    if item.kind == "info" {
        return Ok(json!({ "ok": true, "id": id, "status": "external" }));
    }
    if !is_ready(&item) {
        return Ok(json!({ "ok": false, "id": id, "status": "missing" }));
    }
    if item.sha256.is_empty() || !item.extract.is_empty() {
        // For extracted runtimes the archive (whose SHA we know) is deleted;
        // is_ready() already checked every expected file.
        return Ok(json!({ "ok": true, "id": id, "status": "installed" }));
    }
    let path = target_file(&item);
    let got = sha256_file(&path)?;
    let ok = got.eq_ignore_ascii_case(&item.sha256);
    Ok(json!({
        "ok": ok,
        "id": id,
        "status": if ok { "installed" } else { "mismatch" },
        "expected": item.sha256,
        "actual": got,
    }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn catalog_parses_and_has_core_modules() {
        let items = super::catalog();
        assert!(!items.is_empty(), "catalog must not be empty");
        assert!(items.iter().any(|m| m.id == "gigaam-v3"));
        assert!(items.iter().any(|m| m.id == "sortformer-v21"));
        assert!(items.iter().any(|m| m.id == "transcribe-runtime"));
    }

    #[test]
    fn gigaam_checksum_is_recorded() {
        let m = super::find("gigaam-v3").unwrap();
        assert_eq!(m.sha256.len(), 64);
        assert_eq!(m.size, 273_724_832);
    }
}

pub fn remove_sync(id: &str) -> Result<Value, String> {
    let item = find(id)?;
    if !is_removable(&item) {
        return Err("удаление доступно только для загруженных модулей в engine/modules".into());
    }
    let path = installed_path(&item);
    if path.is_dir() {
        std::fs::remove_dir_all(&path).map_err(|e| format!("не удалось удалить {}: {e}", path.display()))?;
    } else if path.is_file() {
        std::fs::remove_file(&path).map_err(|e| format!("не удалось удалить {}: {e}", path.display()))?;
    }
    Ok(json!({ "ok": true, "id": id, "status": "missing" }))
}
