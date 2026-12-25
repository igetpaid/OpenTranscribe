//! Self-provisioning ffmpeg for file transcription.
//!
//! The transcribe_*.py scripts need an external `ffmpeg.exe` to pull audio out
//! of video files and to recompress big uploads for Groq. Instead of bundling
//! 80 MB, we ship none and download a static build right next to the engine on
//! demand — same idea as the model download ("из коробки" on any fresh PC).

use serde_json::json;
use std::io::Read;
use std::path::PathBuf;

// GitHub mirror of the gyan.dev essentials build. The gyan.dev direct link
// stalled ~10 MB in on some networks; GitHub's CDN is reliable. Alternative:
// https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip
const FFMPEG_URL: &str =
    "https://github.com/GyanD/codexffmpeg/releases/download/7.1.1/ffmpeg-7.1.1-essentials_build.zip";
const FFMPEG_FALLBACK_URL: &str =
    "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip";

static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Check whether a usable ffmpeg already exists (next to engine, next to exe,
/// or in PATH).
fn find_present() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    for cand in [dir.join("engine").join("ffmpeg.exe"), dir.join("ffmpeg.exe")] {
        if cand.is_file() {
            return Some(cand);
        }
    }
    if let Ok(out) = std::process::Command::new("ffmpeg").arg("-version").output() {
        if out.status.success() {
            return Some(PathBuf::from("ffmpeg"));
        }
    }
    None
}

fn dest_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("engine").join("ffmpeg.exe")))
        .unwrap_or_else(|| PathBuf::from("engine/ffmpeg.exe"))
}

/// Make sure ffmpeg exists next to the engine; download + extract it (first
/// run only) with visible progress. Safe to call from several threads.
pub fn ensure(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    if let Some(p) = find_present() {
        return Ok(p);
    }
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dest = dest_path();
    if dest.is_file() {
        return Ok(dest);
    }

    let _ = std::fs::create_dir_all(dest.parent().ok_or("no dest parent")?);
    crate::state::emit(app, "provision-progress", json!({"phase": "ffmpeg", "label": "ffmpeg", "percent": 1}));

    let mut errors = Vec::new();
    for url in [FFMPEG_URL, FFMPEG_FALLBACK_URL] {
        match download_mirror(app, url, &dest) {
            Ok(p) => {
                crate::state::emit(app, "provision-done", json!({"ok": true}));
                return Ok(p);
            }
            Err(e) => {
                crate::state::dbg(&format!("ffmpeg: {url} failed: {e}"));
                errors.push(e);
            }
        }
    }
    let err = format!("ffmpeg: не удалось загрузить ни с одного зеркала: {}", errors.join("; "));
    crate::state::dbg(&err);
    crate::state::emit(app, "provision-failed", json!({"phase": "ffmpeg", "error": err}));
    Err(err)
}

fn download_mirror(app: &tauri::AppHandle, url: &str, dest: &std::path::Path) -> Result<PathBuf, String> {
    crate::state::dbg(&format!("ffmpeg: downloading {url}"));
    let resp = ureq::get(url)
        .timeout(std::time::Duration::from_secs(600))
        .call()
        .map_err(|e| format!("загрузка не удалась: {e}"))?;
    let total = resp
        .header("Content-Length")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    let mut reader = resp.into_reader();
    let mut bytes = Vec::new();
    let mut buf = vec![0u8; 65536];
    let mut done: u64 = 0;
    let mut last_pct = -1i32;
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("чтение: {e}"))?;
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&buf[..n]);
        done += n as u64;
        if total > 0 {
            let pct = (done * 100 / total) as i32;
            if pct != last_pct && (pct % 5 == 0 || pct >= 99) {
                last_pct = pct;
                crate::state::emit(app, "provision-progress", json!({"phase": "ffmpeg", "label": "ffmpeg", "percent": pct}));
            }
        }
    }

    let tmp = crate::settings::temp_dir().join("ffmpeg-release-essentials.zip");
    std::fs::write(&tmp, &bytes).map_err(|e| format!("запись архива: {e}"))?;

    let file = std::fs::File::open(&tmp).map_err(|e| format!("открыть архив: {e}"))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("архив повреждён: {e}"))?;
    let mut extracted = None;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| format!("запись архива: {e}"))?;
        let name = entry.name().to_string();
        if name.ends_with("/ffmpeg.exe") {
            let mut out = std::fs::File::create(dest).map_err(|e| format!("запись exe: {e}"))?;
            std::io::copy(&mut entry, &mut out).map_err(|e| format!("извлечение: {e}"))?;
            extracted = Some(dest.to_path_buf());
            break;
        }
    }
    let _ = std::fs::remove_file(&tmp);
    let got = extracted.ok_or_else(|| "ffmpeg.exe не найден в архиве".to_string())?;
    // Verify the extracted binary actually runs before accepting it.
    let check = std::process::Command::new(&got).arg("-version").output();
    match check {
        Ok(out) if out.status.success() => {
            crate::state::dbg(&format!("ffmpeg: extracted and verified at {}", got.display()));
            Ok(got)
        }
        _ => {
            let _ = std::fs::remove_file(&got);
            Err("распакованный ffmpeg.exe не запускается".into())
        }
    }
}