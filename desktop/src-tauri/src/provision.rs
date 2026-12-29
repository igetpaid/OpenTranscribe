//! First-run provisioning: downloads the CUDA runtime addon (cuBLAS + NVRTC
//! DLLs) from official PyPI wheels into `<exe>/engine/cuda/` when an NVIDIA
//! GPU is present. The base engine is cpu-only; the addon (~630 MB download,
//! ~830 MB unpacked) is fetched on demand.
//!
//! To avoid slow single-connection throttling, every wheel is offered by
//! several real mirrors. We first probe a small byte range from each source in
//! parallel, rank by measured throughput, then download the wheel in parallel
//! 4 MB HTTP Range chunks from the fastest source (falling back to the next one
//! on failure or SHA-256 mismatch). Progress events are throttled to ~1%.
use crate::settings;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

/// (package, version, official PyPI SHA-256 of the win_amd64 wheel).
const WHEELS: &[(&str, &str, &str)] = &[
    (
        "nvidia-cublas-cu12",
        "12.9.2.10",
        "623f43027d40d44ceadf0043f002bd25cf353e8f13ce90b9a87057019f560661",
    ),
    (
        "nvidia-cuda-nvrtc-cu12",
        "12.9.86",
        "72972ebdcf504d69462d3bcd67e7b81edd25d0fb85a2c46d3ea3517666636349",
    ),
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
const WHEEL_TOTAL_BYTES: u64 = 553_162_896 + 76_408_187;
const PROBE_BYTES: u64 = 256 * 1024;
const CHUNK_BYTES: u64 = 4 * 1024 * 1024;
const WORKERS: usize = 6;

static DOWNLOADING: AtomicBool = AtomicBool::new(false);

#[derive(Clone)]
struct Source {
    name: String,
    url: String,
}

struct WheelInfo {
    filename: String,
    size: u64,
    sha256: String,
    sources: Vec<Source>,
}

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

fn host_of(url: &str) -> String {
    url.split("://").nth(1).unwrap_or(url).split('/').next().unwrap_or("source").to_string()
}

/// Build the real mirror URLs for a PyPI wheel. All hosts below were verified
/// to serve the exact `win_amd64` wheels with HTTP Range (206) support.
fn candidate_sources(pkg: &str, filename: &str, official_url: &str) -> Vec<Source> {
    let mut out = vec![Source {
        name: host_of(official_url),
        url: official_url.to_string(),
    }];
    if pkg.starts_with("nvidia-") {
        out.push(Source {
            name: "pypi.nvidia.com".into(),
            url: format!("https://pypi.nvidia.com/{}/{filename}", pkg.replace('-', "_")),
        });
    }
    if let Some(pos) = official_url.find("/packages/") {
        let rel = &official_url[pos + "/packages/".len()..];
        for (name, prefix) in [
            ("mirrors.cloud.tencent.com", "https://mirrors.cloud.tencent.com/pypi/packages/"),
            ("pypi.tuna.tsinghua.edu.cn", "https://pypi.tuna.tsinghua.edu.cn/packages/"),
            ("mirrors.aliyun.com", "https://mirrors.aliyun.com/pypi/packages/"),
        ] {
            out.push(Source {
                name: name.into(),
                url: format!("{prefix}{rel}"),
            });
        }
    }
    out
}

fn fetch_wheel_info(pkg: &str, ver: &str, sha256: &str) -> Result<WheelInfo, String> {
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
            let wheel_url = u["url"].as_str().unwrap_or("").to_string();
            return Ok(WheelInfo {
                filename: fname.to_string(),
                size: u["size"].as_u64().unwrap_or(0),
                sha256: u["digests"]["sha256"].as_str().unwrap_or(sha256).to_string(),
                sources: candidate_sources(pkg, fname, &wheel_url),
            });
        }
    }
    Err(format!("pypi manifest {pkg} {ver}: no win_amd64 wheel"))
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(timeout).build()
}

/// Download a small range from one source and return measured bytes/sec.
/// Requires HTTP 206 so that a source ignoring Range (and starting a full
/// multi-hundred-MB transfer) is never chosen or left running.
fn probe_source(src: &Source) -> Result<f64, String> {
    let resp = agent(Duration::from_secs(20))
        .get(&src.url)
        .set("Range", &format!("bytes=0-{}", PROBE_BYTES - 1))
        .call()
        .map_err(|e| format!("{}: {e}", src.name))?;
    if resp.status() != 206 {
        return Err(format!("{}: Range не поддерживается ({})", src.name, resp.status()));
    }
    // Measure body throughput only (exclude DNS/TLS handshake).
    let t0 = Instant::now();
    let mut reader = resp.into_reader();
    let mut buf = vec![0u8; 64 * 1024];
    let mut got = 0u64;
    while got < PROBE_BYTES {
        let n = reader.read(&mut buf).map_err(|e| format!("{}: {e}", src.name))?;
        if n == 0 {
            break;
        }
        got += n as u64;
    }
    if got == 0 {
        return Err(format!("{}: пустой ответ", src.name));
    }
    Ok(got as f64 / t0.elapsed().as_secs_f64().max(0.001))
}

/// Probe all sources concurrently and rank them by real throughput.
fn rank_sources(app: &AppHandle, label: &str, sources: &[Source]) -> Result<Vec<Source>, String> {
    emit(app, "meta", &format!("Проверка источников: {label}"), 0, 0);
    let mut results: Vec<(f64, Source)> = std::thread::scope(|scope| {
        let handles: Vec<_> = sources
            .iter()
            .map(|s| scope.spawn(move || (probe_source(s), (*s).clone())))
            .collect();
        handles
            .into_iter()
            .filter_map(|h| h.join().ok())
            .filter_map(|(r, s)| r.ok().map(|speed| (speed, s)))
            .collect()
    });
    results.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    if results.is_empty() {
        return Err(format!("Не удалось подключиться ни к одному источнику для {label}"));
    }
    let best = &results[0];
    let mbps = best.0 / (1024.0 * 1024.0);
    emit(
        app,
        "meta",
        &format!("{} · {:.1} МБ/с", best.1.name, mbps),
        0,
        0,
    );
    Ok(results.into_iter().map(|(_, s)| s).collect())
}

fn download_from_source(
    app: &AppHandle,
    src: &Source,
    dest: &Path,
    wheel: &WheelInfo,
    wheel_start: u64,
    last_emit: &Arc<AtomicU64>,
) -> Result<(), String> {
    let total = wheel.size;
    if total == 0 {
        return Err(format!("{}: неизвестный размер файла", src.name));
    }
    let f = File::create(dest).map_err(|e| e.to_string())?;
    f.set_len(total).map_err(|e| e.to_string())?;
    drop(f);

    let mut chunks = VecDeque::new();
    let mut start = 0u64;
    while start < total {
        let end = total.min(start + CHUNK_BYTES) - 1;
        chunks.push_back((start, end));
        start = end + 1;
    }
    let queue = Arc::new(Mutex::new(chunks));
    let done = Arc::new(AtomicU64::new(0));

    let err: Option<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..WORKERS)
            .map(|_| {
                let queue = Arc::clone(&queue);
                let done = Arc::clone(&done);
                let last_emit = Arc::clone(last_emit);
                scope.spawn(move || -> Result<(), String> {
                    let http = agent(Duration::from_secs(90));
                    let mut out = OpenOptions::new().write(true).open(dest)
                        .map_err(|e| format!("открыть {}: {e}", dest.display()))?;
                    let mut buf = vec![0u8; 128 * 1024];
                    loop {
                        let (from, to) = match queue.lock().unwrap().pop_front() {
                            Some(c) => c,
                            None => return Ok(()),
                        };
                        let resp = http
                            .get(&src.url)
                            .set("Range", &format!("bytes={from}-{to}"))
                            .call()
                            .map_err(|e| format!("{}: {e}", src.name))?;
                        if resp.status() != 206 {
                            return Err(format!(
                                "{}: сервер вернул {} вместо 206 Partial Content",
                                src.name,
                                resp.status()
                            ));
                        }
                        let mut reader = resp.into_reader();
                        out.seek(SeekFrom::Start(from)).map_err(|e| e.to_string())?;
                        loop {
                            let n = reader.read(&mut buf)
                                .map_err(|e| format!("{}: чтение: {e}", src.name))?;
                            if n == 0 {
                                break;
                            }
                            out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
                            let d = done.fetch_add(n as u64, Ordering::SeqCst) + n as u64;
                            let overall = wheel_start.saturating_add(d.min(total));
                            let pct = ((overall * 100) / WHEEL_TOTAL_BYTES.max(total)).min(100) as u64;
                            let prev = last_emit.load(Ordering::Relaxed);
                            if pct >= prev.saturating_add(1)
                                && last_emit
                                    .compare_exchange(prev, pct, Ordering::SeqCst, Ordering::Relaxed)
                                    .is_ok()
                            {
                                emit(app, "download", &wheel.filename, overall, WHEEL_TOTAL_BYTES.max(total));
                            }
                        }
                    }
                })
            })
            .collect();
        handles.into_iter().find_map(|h| match h.join() {
            Ok(Ok(())) => None,
            Ok(Err(e)) => Some(e),
            Err(_) => Some("поток загрузки прерван".into()),
        })
    });
    if let Some(e) = err {
        return Err(e);
    }

    // Verify integrity: mirrors must serve the exact official PyPI wheel.
    let got = crate::modules::sha256_file(dest)?;
    if !got.eq_ignore_ascii_case(&wheel.sha256) {
        return Err(format!("SHA-256 не совпал для {}", src.name));
    }
    Ok(())
}

fn download_wheel(
    app: &AppHandle,
    wheel: &WheelInfo,
    dest: &Path,
    ranked: &[Source],
    wheel_start: u64,
    last_emit: &Arc<AtomicU64>,
) -> Result<(), String> {
    let mut last_err = String::new();
    for src in ranked.iter().take(3) {
        match download_from_source(app, src, dest, wheel, wheel_start, last_emit) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = e;
                emit(app, "meta", &format!("Источник {} не сработал, пробуем следующий", src.name), wheel_start, WHEEL_TOTAL_BYTES);
                let _ = std::fs::remove_file(dest);
            }
        }
    }
    Err(last_err)
}

fn do_download(app: &AppHandle) -> Result<Value, String> {
    let dir = cuda_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let dl = settings::temp_dir().join("cuda_dl");
    std::fs::create_dir_all(&dl).map_err(|e| e.to_string())?;

    let last_emit = Arc::new(AtomicU64::new(0));
    let mut wheel_start = 0u64;
    for (pkg, ver, sha256) in WHEELS {
        let wheel = fetch_wheel_info(pkg, ver, sha256)?;
        emit(app, "meta", &format!("{pkg} {ver}"), wheel_start, WHEEL_TOTAL_BYTES);
        let ranked = rank_sources(app, &wheel.filename, &wheel.sources)?;
        let path = dl.join(&wheel.filename);
        download_wheel(app, &wheel, &path, &ranked, wheel_start, &last_emit)?;
        let n = extract_dlls(&path, &dir)?;
        let _ = std::fs::remove_file(&path);
        if n == 0 {
            return Err(format!("wheel {pkg}: no expected DLLs inside"));
        }
        wheel_start = wheel_start.saturating_add(wheel.size);
        last_emit.store(((wheel_start * 100) / WHEEL_TOTAL_BYTES.max(wheel_start)).min(100) as u64, Ordering::SeqCst);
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

/// Synchronous provision (called from the async blocking worker).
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

/// Fire-and-forget provisioner emitting `provision-progress` / `provision-done`.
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
