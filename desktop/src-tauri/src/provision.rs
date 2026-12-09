//! First-run provisioning: downloads the CUDA runtime addon (cuBLAS + NVRTC
//! DLLs) from official PyPI wheels into `<exe>/engine/cuda/` when an NVIDIA
//! GPU is present. The base engine is cpu-only (~230 MB); the addon (~630 MB
//! download, ~830 MB unpacked) is fetched on demand.
use crate::settings;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Emitter};

/// (package, version) pairs on PyPI; each ships a `*-py3-none-win_amd64.whl`.
const WHEELS: &[(&str, &str)] = &[
    ("nvidia-cublas-cu12", "12.9.2.10"),
    ("nvidia-cuda-nvrtc-cu12", "12.9.86"),
];

/// DLLs expected inside the wheels, flattened by file name. These exact names
/// match engine.py::CUDA_DLLS.
const DLLS: &[&str] = &[
    "cublas64_12.dll",
    "cublasLt64_12.dll",
    "nvrtc64_120_0.dll",
    "nvrtc-builtins64_129.dll",
];

/// Approximate combined wheel size, used only for progress percent before the
/// first Content-Length is known.
const WHEEL_TOTAL_BYTES: u64 = 553_000_000 + 76_400_000;

static DOWNLOADING: AtomicBool = AtomicBool::new(false);

/// <exe>/engine/cuda — must match engine.py::cuda_dir().
pub fn cuda_dir() -> PathBuf {
    settings::exe_dir().join("engine").join("cuda")
}

pub fn cuda_ready() -> bool {
    DLLS.iter().all(|d| cuda_dir().join(d).is_file())
}

fn emit(app: &AppHandle, phase: &str, label: &str, done: u64, total: u64) {
    let pct = if total > 0 { (done as f64 * 100.0 / total as f64) as u32 } else { 0 };
    let _ = app.emit(
        "provision-progress",
        json!({
            "phase": phase,
            "label": label,
            "done_bytes": done,
            "total_bytes": total,
            "percent": pct.min(100),
        }),
    );
}

fn fetch_wheel_url(pkg: &str, ver: &str) -> Result<String, String> {
    let url = format!("https://pypi.org/pypi/{pkg}/{ver}/json");
    let resp = ureq::get(&url)
        .timeout(Duration::from_secs(30))
        .call()
        .map_err(|e| format!("pypi manifest {pkg}: {e}"))?;
    let v: Value = resp.into_json().map_err(|e| e.to_string())?;
    let urls = v["urls"].as_array().ok_or("pypi manifest: no urls")?;
    for u in urls {
        let fname = u["filename"].as_str().unwrap_or("");
        if fname.ends_with(".whl") && fname.contains("win_amd64") {
            return Ok(u["url"].as_str().unwrap_or("").to_string());
        }
    }
    Err(format!("pypi manifest {pkg} {ver}: no win_amd64 wheel"))
}

fn download(
    url: &str,
    dest: &Path,
    app: &AppHandle,
    label: &str,
    base: &AtomicU64,
) -> Result<(), String> {
    let resp = ureq::get(url)
        .timeout(Duration::from_secs(120))
        .call()
        .map_err(|e| format!("download {label}: {e}"))?;
    let total = resp
        .header("Content-Length")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let mut reader = resp.into_reader();
    let mut file = std::fs::File::create(dest).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("read {label}: {e}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        let done = base.fetch_add(n as u64, Ordering::SeqCst) + n as u64;
        emit(app, "download", label, done, WHEEL_TOTAL_BYTES.max(total));
    }
    Ok(())
}

fn extract_dlls(zip_path: &Path, out_dir: &Path) -> Result<usize, String> {
    let file = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    let mut count = 0usize;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let fname = entry.name().rsplit('/').next().unwrap_or("").to_string();
        if !DLLS.contains(&fname.as_str()) {
            continue;
        }
        let mut out = std::fs::File::create(out_dir.join(&fname)).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut out).map_err(|e| e.to_string())?;
        count += 1;
    }
    Ok(count)
}

fn do_download(app: &AppHandle) -> Result<Value, String> {
    let dir = cuda_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let dl = settings::temp_dir().join("cuda_dl");
    std::fs::create_dir_all(&dl).map_err(|e| e.to_string())?;

    let base = AtomicU64::new(0);
    for (i, (pkg, ver)) in WHEELS.iter().enumerate() {
        emit(app, "meta", &format!("{pkg} {ver}"), i as u64, WHEELS.len() as u64);
        let url = fetch_wheel_url(pkg, ver)?;
        let fname = url.rsplit('/').next().unwrap_or("wheel.whl").to_string();
        let wheel = dl.join(&fname);
        download(&url, &wheel, app, &fname, &base)?;
        let n = extract_dlls(&wheel, &dir)?;
        let _ = std::fs::remove_file(&wheel);
        if n == 0 {
            return Err(format!("wheel {pkg}: no expected DLLs inside"));
        }
    }
    let missing: Vec<&str> = DLLS
        .iter()
        .copied()
        .filter(|d| !dir.join(d).is_file())
        .collect();
    if !missing.is_empty() {
        return Err(format!("CUDA addon incomplete, missing: {}", missing.join(", ")));
    }
    emit(app, "done", "cuda-ready", WHEEL_TOTAL_BYTES, WHEEL_TOTAL_BYTES);
    Ok(json!({ "ok": true, "already": false, "dlls": DLLS.len() }))
}

/// Synchronous provision (used by the tauri command / background thread).
/// Returns early when the addon is already present.
pub fn ensure_cuda_sync(app: &AppHandle) -> Result<Value, String> {
    if cuda_ready() {
        return Ok(json!({ "ok": true, "already": true, "dlls": DLLS.len() }));
    }
    if DOWNLOADING.swap(true, Ordering::SeqCst) {
        return Err("CUDA addon is already downloading".into());
    }
    let result = do_download(app);
    DOWNLOADING.store(false, Ordering::SeqCst);
    result
}

/// Fire-and-forget provisioner with `provision-progress` / `provision-done`
/// events. Started automatically at app launch for NVIDIA machines.
pub fn ensure_cuda_background(app: AppHandle) {
    std::thread::spawn(move || {
        let result = ensure_cuda_sync(&app);
        match result {
            Ok(v) => {
                let _ = app.emit("provision-done", json!({ "ok": true, "value": v }));
            }
            Err(e) => {
                let _ = app.emit("provision-done", json!({ "ok": false, "error": e }));
            }
        }
    });
}
