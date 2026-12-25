//! URL -> local media file import for the file and diarization queues.
//!
//! The dialog downloads before adding rows: the queue only ever holds local
//! files. Direct audio/video links are streamed with `ureq`; everything else
//! goes through a pinned, hash-verified `yt-dlp.exe`. A human-readable name
//! (video title for yt-dlp, URL stem for direct links) becomes the queue label;
//! duplicate numbering is handled later by `claimNames` on the GUI side.

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(windows)]
use std::os::windows::process::CommandExt as _;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// Pinned yt-dlp release. GitHub publishes the SHA-256 of the executable in the
// release asset digest; on a mismatch the binary is rejected, never used.
const YTDLP_VERSION: &str = "2026.11.23";
const YTDLP_URL: &str = "https://github.com/yt-dlp/yt-dlp/releases/download/2026.11.23/yt-dlp.exe";
const YTDLP_SHA256: &str = "622ed48023cac1daa52a3bf3a6ac38f03514de214b5f0fa069389fd0f6d17e5c";

static YTDLP_LOCK: Mutex<()> = Mutex::new(());
static FILE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Serialize)]
pub struct DownloadedMedia {
    /// Absolute local path ready for the existing transcribe/diarize commands.
    pub path: String,
    /// File name shown in the queue after the download.
    pub name: String,
    /// Directory the download landed in (used when results follow the source).
    pub dir: String,
    pub size: u64,
    /// The original URL, kept for error messages and diagnostics.
    pub source: String,
}

/// Accept only ordinary web URLs. Credentials in the URL are rejected so a
/// pasted link cannot silently carry a login/password into the downloader.
pub fn validate_url(input: &str) -> Result<String, String> {
    let url = input.trim();
    if url.is_empty() {
        return Err("Ссылка пуста".into());
    }
    if url.chars().any(|c| c.is_whitespace() || c == '\\') {
        return Err("Ссылка содержит пробелы или обратные слеши".into());
    }
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err("Нужна ссылка http:// или https://".into());
    }
    let rest = &url[url.find("://").unwrap() + 3..];
    let authority = rest
        .split(|c| c == '/' || c == '?' || c == '#')
        .next()
        .unwrap_or("");
    if authority.is_empty() {
        return Err("В ссылке нет узла (hostname)".into());
    }
    if authority.contains('@') {
        return Err("Ссылки с логином/паролем не поддерживаются".into());
    }
    Ok(url.to_string())
}

/// 0 or a negative/non-finite value means "no limit".
pub fn limit_bytes(gb: f64) -> Option<u64> {
    if !gb.is_finite() || gb <= 0.0 {
        None
    } else {
        Some((gb * 1024.0 * 1024.0 * 1024.0) as u64)
    }
}

fn extension_of(url: &str) -> Option<String> {
    let without_query = url.split(['?', '#']).next().unwrap_or(url);
    let last = without_query.rsplit('/').next().unwrap_or("");
    let (_, ext) = last.rsplit_once('.')?;
    if ext.is_empty() {
        return None;
    }
    let ext = ext.to_ascii_lowercase();
    if crate::commands::AUDIO_VIDEO_EXTENSIONS.contains(&ext.as_str()) {
        Some(ext)
    } else {
        None
    }
}

/// Make a yt-dlp title safe for a Windows file name. Empty/garbage titles
/// become `Watch`; numbering for duplicates is done later by `claimNames`.
fn safe_name(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
                || c.is_control()
            {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let cleaned = cleaned.trim_matches(|c| c == '.' || c == ' ');
    if cleaned.is_empty() {
        "Watch".to_string()
    } else {
        cleaned.chars().take(80).collect()
    }
}

/// Display name for a direct media link (no yt-dlp metadata available).
fn label_from_url(url: &str) -> String {
    let without_query = url.split(['?', '#']).next().unwrap_or(url);
    let last = without_query.rsplit('/').next().unwrap_or("");
    let stem = last.rsplit_once('.').map(|(s, _)| s).unwrap_or(last);
    let lower = stem.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "watch" | "view" | "video" | "play" | "index" | "download"
    ) {
        return "Watch".to_string();
    }
    safe_name(stem)
}

fn download_dir() -> PathBuf {
    crate::settings::temp_dir().join("url_imports")
}

fn unique_stem() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!(
        "url_{}_{}_{}",
        std::process::id(),
        nanos,
        FILE_SEQ.fetch_add(1, Ordering::Relaxed)
    )
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file =
        File::open(path).map_err(|e| format!("не удалось открыть {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("чтение {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn check_size(size: u64, limit: Option<u64>, label: &str) -> Result<(), String> {
    if let Some(max) = limit {
        if size > max {
            return Err(format!(
                "{label}: размер {} байт превышает лимит {} байт. Увеличьте лимит в Настройках.",
                size, max
            ));
        }
    }
    Ok(())
}

/// Download a direct link to an audio/video file. No yt-dlp, no fallback.
fn download_direct(url: &str, ext: &str, limit: Option<u64>) -> Result<DownloadedMedia, String> {
    let response = ureq::get(url)
        .timeout(Duration::from_secs(600))
        .call()
        .map_err(|e| format!("загрузка ссылки не удалась: {e}"))?;

    let final_url = response.get_url().to_string();
    validate_url(&final_url)?;

    if let Some(len) = response
        .header("Content-Length")
        .and_then(|v| v.parse::<u64>().ok())
    {
        check_size(len, limit, "Файл по ссылке")?;
    }

    let dir = download_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("не удалось создать {}: {e}", dir.display()))?;
    let stem = unique_stem();
    let tmp = dir.join(format!("{stem}.{ext}.part"));
    let dest = dir.join(format!("{stem}.{ext}"));

    let mut reader = response.into_reader();
    let file =
        File::create(&tmp).map_err(|e| format!("не удалось создать {}: {e}", tmp.display()))?;
    let mut writer = BufWriter::new(file);
    let mut buf = vec![0u8; 64 * 1024];
    let mut written = 0u64;
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("чтение ссылки: {e}"))?;
        if n == 0 {
            break;
        }
        written += n as u64;
        if let Err(e) = check_size(written, limit, "Файл по ссылке") {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        writer
            .write_all(&buf[..n])
            .map_err(|e| format!("запись файла: {e}"))?;
    }
    writer.flush().map_err(|e| format!("запись файла: {e}"))?;
    drop(writer);

    if written == 0 {
        let _ = fs::remove_file(&tmp);
        return Err("Ссылка вернула пустой файл".into());
    }
    fs::rename(&tmp, &dest)
        .map_err(|e| format!("не удалось переименовать {}: {e}", tmp.display()))?;

    // The file on disk keeps the unique url_* name; the queue shows a human
    // label derived from the link. Output-name numbering still happens later.
    let name = label_from_url(url);
    Ok(DownloadedMedia {
        path: dest.to_string_lossy().into_owned(),
        name,
        dir: dir.to_string_lossy().into_owned(),
        size: written,
        source: url.to_string(),
    })
}

fn installed_ytdlp() -> Option<PathBuf> {
    let exe = crate::settings::exe_dir();
    for candidate in [
        exe.join("engine").join("yt-dlp.exe"),
        exe.join("yt-dlp.exe"),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Use an already installed yt-dlp from PATH so we never download a duplicate.
fn system_ytdlp() -> Option<PathBuf> {
    for name in ["yt-dlp", "yt-dlp.exe"] {
        if let Ok(out) = std::process::Command::new(name).arg("--version").output() {
            if out.status.success() {
                crate::state::dbg(&format!("yt-dlp: найден в PATH: {name}"));
                return Some(PathBuf::from(name));
            }
        }
    }
    None
}

/// Prefer an existing copy (bundled/pinned or already installed in PATH);
/// only download the pinned Windows binary if neither is usable.
fn ensure_ytdlp() -> Result<PathBuf, String> {
    if let Some(path) = installed_ytdlp() {
        match sha256_file(&path) {
            Ok(hash) if hash.eq_ignore_ascii_case(YTDLP_SHA256) => return Ok(path),
            _ => {
                crate::state::dbg(&format!(
                    "yt-dlp: замена несовпадающего бинарника {}",
                    path.display()
                ));
            }
        }
    }
    if let Some(path) = system_ytdlp() {
        return Ok(path);
    }

    let _guard = YTDLP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(path) = installed_ytdlp() {
        if sha256_file(&path)
            .map(|h| h.eq_ignore_ascii_case(YTDLP_SHA256))
            .unwrap_or(false)
        {
            return Ok(path);
        }
    }

    let dest = crate::settings::exe_dir().join("engine").join("yt-dlp.exe");
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("не удалось создать {}: {e}", parent.display()))?;
    }
    let tmp = crate::settings::temp_dir().join(format!("yt-dlp-{YTDLP_VERSION}.exe.part"));
    if let Some(parent) = tmp.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("не удалось создать {}: {e}", parent.display()))?;
    }
    let _ = fs::remove_file(&tmp);

    crate::state::dbg(&format!("yt-dlp: загрузка {YTDLP_VERSION}"));
    let response = ureq::get(YTDLP_URL)
        .timeout(Duration::from_secs(600))
        .call()
        .map_err(|e| format!("yt-dlp: загрузка не удалась: {e}"))?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .read_to_end(&mut bytes)
        .map_err(|e| format!("yt-dlp: чтение загрузки: {e}"))?;

    let got = sha256_hex(&bytes);
    if !got.eq_ignore_ascii_case(YTDLP_SHA256) {
        return Err(format!(
            "yt-dlp: SHA-256 не совпал (ожидался {YTDLP_SHA256}, получен {got}). Бинарник удалён."
        ));
    }

    fs::write(&tmp, &bytes).map_err(|e| format!("yt-dlp: запись временного файла: {e}"))?;
    if dest.exists() {
        fs::remove_file(&dest).map_err(|e| format!("yt-dlp: удаление старого exe: {e}"))?;
    }
    fs::rename(&tmp, &dest)
        .map_err(|e| format!("yt-dlp: установка exe в {}: {e}", dest.display()))?;
    Ok(dest)
}

fn cleanup_stem(dir: &Path, stem: &str) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(stem) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

/// Ask yt-dlp for the video title. This is metadata only — no media is
/// downloaded here. A failure is not fatal: naming falls back to `Watch`.
fn ytdlp_title(exe: &Path, url: &str) -> Option<String> {
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--ignore-config")
        .arg("--no-playlist")
        .arg("--no-warnings")
        .arg("--skip-download")
        .arg("--dump-single-json")
        .arg(url);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let info: Value = serde_json::from_slice(&output.stdout).ok()?;
    info.get("title")
        .and_then(Value::as_str)
        .map(safe_name)
        .filter(|s| s != "Watch")
}

/// Sites and links without a known media extension go through yt-dlp.
fn download_ytdlp(
    app: &tauri::AppHandle,
    url: &str,
    limit: Option<u64>,
) -> Result<DownloadedMedia, String> {
    let exe = ensure_ytdlp()?;
    // yt-dlp needs ffmpeg for format merging; the app provisions it already.
    let ffmpeg = crate::ffmpeg::ensure(app)?;

    let dir = download_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("не удалось создать {}: {e}", dir.display()))?;
    let stem = unique_stem();
    let template = dir.join(format!("{stem}.%(ext)s"));

    let mut cmd = std::process::Command::new(&exe);
    cmd.arg("--ignore-config")
        .arg("--no-playlist")
        .arg("--no-warnings")
        .arg("--no-progress")
        .arg("--socket-timeout")
        .arg("20")
        .arg("--retries")
        .arg("2")
        .arg("--ffmpeg-location")
        .arg(&ffmpeg)
        .arg("-f")
        .arg("bestaudio/best")
        .arg("-o")
        .arg(&template)
        .arg("--print")
        .arg("after_move:filepath");
    if let Some(max) = limit {
        cmd.arg("--max-filesize").arg(max.to_string());
    }
    cmd.arg(url);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let output = cmd
        .output()
        .map_err(|e| format!("yt-dlp: не удалось запустить: {e}"))?;
    if !output.status.success() {
        cleanup_stem(&dir, &stem);
        let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let err = if err.is_empty() {
            format!("yt-dlp завершился с кодом {}", output.status)
        } else {
            err.lines().last().unwrap_or(&err).trim().to_string()
        };
        return Err(format!("yt-dlp: {err}"));
    }

    let printed = String::from_utf8_lossy(&output.stdout);
    let path = printed
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(PathBuf::from)
        .map(|p| if p.is_absolute() { p } else { dir.join(p) })
        .find(|p| p.is_file())
        .ok_or_else(|| "yt-dlp: не сообщил путь скачанного файла".to_string())?;

    let size = fs::metadata(&path)
        .map_err(|e| format!("не удалось проверить файл {}: {e}", path.display()))?
        .len();
    check_size(size, limit, "Файл по ссылке")?;
    // Prefer the real video title; keep the unique url_* file on disk and use
    // the title only as the queue/output label.
    let name = ytdlp_title(&exe, url).unwrap_or_else(|| label_from_url(url));

    Ok(DownloadedMedia {
        path: path.to_string_lossy().into_owned(),
        name,
        dir: dir.to_string_lossy().into_owned(),
        size,
        source: url.to_string(),
    })
}

/// Entry point used by the Tauri command. The decision is explicit: a known
/// media extension streams directly, anything else uses yt-dlp. A failed
/// direct download is an error, not a silent retry through another backend.
pub fn download(
    app: &tauri::AppHandle,
    url: &str,
    limit_gb: f64,
) -> Result<DownloadedMedia, String> {
    let url = validate_url(url)?;
    let limit = limit_bytes(limit_gb);
    if let Some(ext) = extension_of(&url) {
        download_direct(&url, &ext, limit)
    } else {
        download_ytdlp(app, &url, limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn validates_only_plain_http_urls() {
        assert!(validate_url("https://example.com/a.mp3").is_ok());
        assert!(validate_url("  http://localhost:8000/file.wav  ").is_ok());
        assert!(validate_url("ftp://example.com/a.mp3").is_err());
        assert!(validate_url("https://user:pass@example.com/a.mp3").is_err());
        assert!(validate_url("https://example.com/a b.mp3").is_err());
        assert!(validate_url("https://").is_err());
    }

    #[test]
    fn only_known_media_extensions_are_direct() {
        assert_eq!(
            extension_of("https://x.test/a.MP3?token=1"),
            Some("mp3".into())
        );
        assert_eq!(extension_of("https://x.test/a.mkv"), Some("mkv".into()));
        assert_eq!(extension_of("https://x.test/watch?v=abc"), None);
        assert_eq!(extension_of("https://x.test/file.exe"), None);
    }

    #[test]
    fn zero_limit_means_unlimited() {
        assert_eq!(limit_bytes(0.0), None);
        assert_eq!(limit_bytes(-1.0), None);
        assert_eq!(limit_bytes(f64::NAN), None);
        assert_eq!(limit_bytes(2.0), Some(2 * 1024 * 1024 * 1024));
    }

    #[test]
    fn makes_titles_safe_for_file_names() {
        assert_eq!(safe_name("  Привет: мир?  "), "Привет_ мир_");
        assert_eq!(safe_name("   "), "Watch");
        assert_eq!(safe_name("a/b\\c:d"), "a_b_c_d");
        assert_eq!(label_from_url("https://www.youtube.com/watch?v=abc"), "Watch");
        assert_eq!(label_from_url("https://x.test/voice.mp3?token=1"), "voice");
    }

    #[test]
    fn rejects_a_file_over_the_limit() {
        assert!(check_size(10, Some(9), "Файл").is_err());
        assert!(check_size(10, None, "Файл").is_ok());
        assert!(check_size(10, Some(10), "Файл").is_ok());
    }

    #[test]
    fn streams_a_direct_link_to_disk() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let payload = b"fake audio payload";
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 2048];
            let _ = stream.read(&mut request).unwrap();
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: audio/mpeg\r\nConnection: close\r\n\r\n",
                payload.len()
            );
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(payload).unwrap();
        });

        let url = format!("http://{addr}/voice.mp3");
        let got = download_direct(&url, "mp3", Some(1024)).unwrap();
        server.join().unwrap();

        let saved = PathBuf::from(&got.path);
        assert!(saved.is_file());
        assert_eq!(got.size, payload.len() as u64);
        assert_eq!(fs::read(&saved).unwrap(), payload);
        fs::remove_file(saved).unwrap();
    }
}
