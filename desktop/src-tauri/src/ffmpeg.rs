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
    crate::state::dbg(&format!("ffmpeg: downloading {FFMPEG_URL}"));
    crate::state::emit(app, "provision-progress", json!({"phase": "ffmpeg", "label": "ffmpeg", "percent": 1}));

    let resp = ureq::get(FFMPEG_URL)
        .timeout(std::time::Duration::from_secs(600))
        .call()
        .map_err(|e| format!("ffmpeg: загрузка не удалась: {e}"))?;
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
        let n = reader.read(&mut buf).map_err(|e| format!("ffmpeg: чтение: {e}"))?;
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
    std::fs::write(&tmp, &bytes).map_err(|e| format!("ffmpeg: запись архива: {e}"))?;

    let file = std::fs::File::open(&tmp).map_err(|e| format!("ffmpeg: открыть архив: {e}"))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("ffmpeg: архив повреждён: {e}"))?;
    let mut extracted = None;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| format!("ffmpeg: запись архива: {e}"))?;
        let name = entry.name().to_string();
        if name.ends_with("/ffmpeg.exe") {
            let mut out = std::fs::File::create(&dest).map_err(|e| format!("ffmpeg: запись exe: {e}"))?;
            std::io::copy(&mut entry, &mut out).map_err(|e| format!("ffmpeg: извлечение: {e}"))?;
            extracted = Some(dest.clone());
            break;
        }
    }
    let _ = std::fs::remove_file(&tmp);
    crate::state::dbg(&format!(
        "ffmpeg: extracted to {}",
        extracted.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "?".to_string())
    ));
    let got = extracted.ok_or_else(|| "ffmpeg: ffmpeg.exe не найден в архиве".to_string())?;
    crate::state::emit(app, "provision-done", json!({"ok": true}));
    Ok(got)
}