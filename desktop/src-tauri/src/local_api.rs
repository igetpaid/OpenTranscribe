//! Локальный API запущенного Open Transcribe — точка входа для других программ.
//!
//! Транспорты (все работают через один и тот же `handle_line`):
//!   - `\\.\pipe\LOCAL\OpenTranscribe-api` — именованный канал, всегда доступен локально;
//!   - `http://127.0.0.1:<port>/api` — loopback HTTP, включается в настройках;
//!   - `OpenTranscribe-mcp.exe` — stdio MCP-мост к тому же каналу (вторая модель не
//!     загружается).
//! В сеть наружу ничего не слушается: HTTP привязан к 127.0.0.1 и проверяет
//! `Host`/`Origin`. Канал дополнительно закрыт для удалённых клиентов ОС.
//!
//! Протокол — одна JSON-строка на запрос, одна на ответ. Все поля запроса
//! явные; absence поля означает «взять из настроек приложения».
//!
//!   {"cmd":"status"}
//!   {"cmd":"options"}
//!   {"cmd":"modules"}
//!   {"cmd":"transcribe","input":"C:\\a.ogg","language":"ru","format":"md"}
//!   {"cmd":"diarize","files":["C:\\a.mp3"],"asr_model":"gigaam-v3-e2e-rnnt-Q8_0.gguf"}
//!   {"cmd":"live_start","engine":"nemotron","mic":"","language":"ru"}
//!   {"cmd":"live_status","translate":false}
//!   {"cmd":"live_stop"}
//!   {"cmd":"live_clear"}
//!
//! Ответ всегда содержит `ok`; при ошибке — `error` с понятным сообщением.
//! Тихий фолбэк на другую модель/движок НЕ используется.

use crate::models;
use crate::state::{self, ApiTranscribeOpts, AppState};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Manager};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_PIPE_CONNECTED, HANDLE};
use windows_sys::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

/// `LOCAL\` ограничивает канал текущим сеансом Windows: клиенты из другого
/// сеанса (например, от другого пользователя или через RDP) его не увидят.
pub const PIPE_NAME: &str = r"\\.\pipe\LOCAL\OpenTranscribe-api";

/// Isolated pipe name for opt-in clean-PC tests so the test copy never
/// hijacks the local API of a real running instance.
pub fn pipe_name() -> String {
    if crate::settings::clean_test_mode() {
        r"\\.\pipe\LOCAL\OpenTranscribe-clean-test-api".to_string()
    } else {
        PIPE_NAME.to_string()
    }
}

const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
const PIPE_WAIT: u32 = 0x0000_0000;
const PIPE_UNLIMITED_INSTANCES: u32 = 255;
const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x0000_0008;
const INVALID: usize = usize::MAX;

// Один короткий opros live_status занимает экземпляр канала; 8 было мало.
const INSTANCES: usize = 64;
const MAX_REQUEST_BYTES: usize = 1 << 20;

const ASR_LANGS_TS: &str = include_str!("../../src/asrlangs.ts");
const TRANSLATE_LANGS_TS: &str = include_str!("../../src/langs.ts");

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Turn a path into a plain absolute Windows path (`D:\...`).
/// `fs::canonicalize` appends `\\?\`, which Python and ffmpeg handle
/// inconsistently — so it is stripped. Relative paths are resolved against
/// the current directory instead of the engine's working directory.
pub fn absolutize(input: &str) -> Option<PathBuf> {
    if input.trim().is_empty() {
        return None;
    }
    let raw = PathBuf::from(input);
    let candidate = if raw.is_absolute() {
        raw
    } else {
        std::env::current_dir().ok()?.join(raw)
    };
    let canonical = std::fs::canonicalize(&candidate).ok()?;
    let text = canonical.to_string_lossy().to_string();
    let plain = match text.strip_prefix(r"\\?\") {
        Some(rest) => match rest.strip_prefix(r"UNC\") {
            Some(unc) => format!(r"\\{unc}"),
            None => rest.to_string(),
        },
        None => text,
    };
    Some(PathBuf::from(plain))
}

/// Output folder may not exist yet — do not canonicalize it.
fn output_path(input: &str) -> PathBuf {
    let raw = PathBuf::from(input);
    if raw.is_absolute() {
        raw
    } else {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join(raw)
    }
}

/// Start the pipe listeners. Called once from `setup()`.
pub fn start(app: AppHandle) {
    for _ in 0..INSTANCES {
        let app = app.clone();
        std::thread::spawn(move || serve_loop(app));
    }
    state::dbg(&format!("local API: listening on {}", pipe_name()));
}

fn serve_loop(app: AppHandle) {
    let pipe = pipe_name();
    loop {
        let name = wide(&pipe);
        let handle = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                64 * 1024,
                64 * 1024,
                0,
                std::ptr::null(),
            )
        };
        if handle.is_null() || handle as usize == INVALID {
            let err = unsafe { GetLastError() };
            state::dbg(&format!("local API: CreateNamedPipeW failed (win32 error {err})"));
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        if let Err(e) = serve_one(&app, handle) {
            state::dbg(&format!("local API: connection: {e}"));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn serve_one(app: &AppHandle, handle: HANDLE) -> Result<(), String> {
    let ok = unsafe { ConnectNamedPipe(handle, std::ptr::null_mut()) };
    if ok == 0 {
        let err = unsafe { GetLastError() };
        if err != ERROR_PIPE_CONNECTED {
            unsafe { CloseHandle(handle) };
            return Err(format!("ConnectNamedPipe {err}"));
        }
    }

    // `File` takes ownership of the handle and closes it on drop.
    let file = unsafe { std::fs::File::from_raw_handle(handle as *mut std::ffi::c_void) };

    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        match (&file).read(&mut byte) {
            Ok(0) => break,
            Ok(_) => {
                if byte[0] == b'\n' {
                    break;
                }
                buf.push(byte[0]);
                if buf.len() > MAX_REQUEST_BYTES {
                    break;
                }
            }
            Err(_) => return Ok(()), // client went away
        }
    }

    if buf.is_empty() {
        return Ok(());
    }

    let line = String::from_utf8_lossy(&buf).to_string();
    let mut answer = handle_line(app, &line).into_bytes();
    answer.push(b'\n');
    let _ = (&file).write_all(&answer);
    let _ = (&file).flush();
    Ok(())
}

/// Отправить одну JSON-строку в уже запущенный Open Transcribe и прочитать один ответ.
/// Используется MCP-мостом (`OpenTranscribe-mcp.exe`): он не поднимает свой движок и
/// не трогает VRAM, а переиспользует загруженную модель основного процесса.
pub fn call(line: &str) -> Result<String, String> {
    use windows_sys::Win32::Foundation::{
        CloseHandle, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile, WriteFile,
    };

    let pipe = pipe_name();
    let name = wide(&pipe);
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        let err = unsafe { GetLastError() };
        return Err(format!(
            "не удалось открыть {pipe} (win32 error {err}). Запустите OpenTranscribe.exe"
        ));
    }
    struct OwnedHandle(HANDLE);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }
    let handle = OwnedHandle(handle);

    let mut request = line.as_bytes().to_vec();
    request.push(b'\n');
    let mut written = 0u32;
    if unsafe {
        WriteFile(
            handle.0,
            request.as_ptr(),
            request.len() as u32,
            &mut written,
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(format!("pipe write failed (win32 error {})", unsafe { GetLastError() }));
    }

    let mut answer = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let mut read = 0u32;
        if unsafe {
            ReadFile(
                handle.0,
                chunk.as_mut_ptr(),
                chunk.len() as u32,
                &mut read,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(format!("pipe read failed (win32 error {})", unsafe { GetLastError() }));
        }
        if read == 0 {
            break;
        }
        let part = &chunk[..read as usize];
        if let Some(pos) = part.iter().position(|b| *b == b'\n') {
            answer.extend_from_slice(&part[..pos]);
            break;
        }
        answer.extend_from_slice(part);
        if answer.len() > (16 << 20) {
            return Err("pipe response too large".into());
        }
    }
    String::from_utf8(answer).map_err(|e| format!("pipe response is not UTF-8: {e}"))
}

// ── Простые аксессоры запроса ────────────────────────────────────────────

fn error_response(message: &str) -> String {
    json!({ "ok": false, "error": message }).to_string()
}

fn ok_response(v: Value) -> String {
    match v {
        Value::Object(mut m) => {
            m.insert("ok".into(), json!(true));
            Value::Object(m).to_string()
        }
        other => json!({ "ok": true, "result": other }).to_string(),
    }
}

fn str_field(req: &Value, key: &str) -> String {
    req.get(key).and_then(Value::as_str).unwrap_or("").trim().to_string()
}

fn bool_field(req: &Value, key: &str, default: bool) -> bool {
    req.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn f64_field(req: &Value, key: &str) -> Option<f64> {
    req.get(key).and_then(Value::as_f64).filter(|v| v.is_finite())
}

fn u64_field(req: &Value, key: &str) -> Option<u64> {
    req.get(key).and_then(Value::as_u64)
}

fn array_field(req: &Value, key: &str) -> Vec<String> {
    match req.get(key) {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty())
            .collect(),
        Some(Value::String(s)) => s
            .split(',')
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

fn settings(app: &AppHandle) -> crate::settings::Settings {
    app.state::<Arc<AppState>>().settings.lock().unwrap().clone()
}

/// Папки в `input`/`files` раскрываются в медиафайлы. По умолчанию только
/// верхний уровень, `"recursive": true` — вместе с вложенными папками.
/// Явно указанные файлы принимаются как раньше (без проверки расширения).
fn input_files(req: &Value) -> Result<Vec<PathBuf>, String> {
    let raw: Vec<String> = {
        let single = str_field(req, "input");
        let list = array_field(req, "files").into_iter().chain(
            if single.is_empty() { Vec::new() } else { vec![single] },
        );
        list.collect()
    };
    if raw.is_empty() {
        return Err("нужен input (файл или папка) либо files (массив)".into());
    }
    let recursive = bool_field(req, "recursive", false);
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in raw {
        let path = absolutize(&item)
            .ok_or_else(|| format!("file not found: {item}"))?;
        if path.is_dir() {
            let mut found = Vec::new();
            scan_media_dir(&path, recursive, &mut found);
            found.sort();
            if found.is_empty() {
                return Err(format!("в папке нет аудио/видео файлов: {}", path.display()));
            }
            for file in found {
                if seen.insert(file.clone()) {
                    out.push(file);
                }
            }
        } else if path.is_file() {
            if seen.insert(path.clone()) {
                out.push(path);
            }
        } else {
            return Err(format!("file not found: {}", path.display()));
        }
    }
    Ok(out)
}

fn is_media_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| crate::commands::AUDIO_VIDEO_EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext)))
        .unwrap_or(false)
}

fn scan_media_dir(dir: &Path, recursive: bool, out: &mut Vec<PathBuf>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(v) => v,
        Err(e) => {
            state::dbg(&format!("local API: cannot read {}: {e}", dir.display()));
            return;
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if recursive {
                scan_media_dir(&path, true, out);
            }
        } else if path.is_file() && is_media_file(&path) {
            out.push(path);
        }
    }
}

// ── Имена файлов: та же логика, что в outputNames.ts ─────────────────────

fn local_now() -> (String, String) {
    let mut st: windows_sys::Win32::Foundation::SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut st) };
    (
        format!("{:04}-{:02}-{:02}", st.wYear, st.wMonth, st.wDay),
        format!("{:02}-{:02}-{:02}", st.wHour, st.wMinute, st.wSecond),
    )
}

fn safe_token(value: &str) -> String {
    let v: String = value
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let v = v.trim_matches('_');
    if v.is_empty() { "auto".into() } else { v.to_string() }
}

fn model_token(model: &str) -> String {
    let v = model.to_lowercase();
    if v.contains("gigaam") {
        "gigaam_v3".into()
    } else if v.contains("turbo") {
        "large_v3_turbo".into()
    } else if v.contains("large") && v.contains("v3") {
        "large_v3".into()
    } else if v.contains("parakeet") {
        "parakeet_v3".into()
    } else if v.contains("groq") {
        "groq".into()
    } else {
        safe_token(&v)
    }
}

fn voice_token(model: &str) -> String {
    let v = model.to_lowercase();
    if v.is_empty() {
        String::new()
    } else if v.contains("nemotron") {
        "nemo3".into()
    } else if v.contains("sortformer") && v.contains("v2.1") {
        "sortformer_v21".into()
    } else if v.contains("sortformer") {
        "sortformer".into()
    } else {
        safe_token(&v)
    }
}

fn expand_tokens(template: &str, md: &str, vm: &str, lang: &str, src: &str) -> String {
    let (date, time) = local_now();
    let lang = safe_token(if lang.trim().is_empty() { "auto" } else { lang });
    template
        .replace("%md%", &model_token(md))
        .replace("%vm%", &voice_token(vm))
        .replace("%lang%", &lang)
        .replace("%date%", &date)
        .replace("%time%", &time)
        .replace("%src%", src)
}

fn templated_stem(source: &Path, prefix: &str, suffix: &str, md: &str, vm: &str, lang: &str) -> String {
    let src = source
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| source.to_string_lossy().to_string());
    let value = format!(
        "{}{}{}",
        expand_tokens(prefix, md, vm, lang, &src),
        src,
        expand_tokens(suffix, md, vm, lang, &src)
    );
    state::output_stem_for("", Some(std::slice::from_ref(&value)), 0)
}

/// Reserve a unique stem, checking both the plain and translated result name.
fn unique_stem(
    base: &str,
    dir: &Path,
    ext: &str,
    used: &mut std::collections::HashSet<String>,
) -> String {
    let mut stem = base.to_string();
    let mut i = 2;
    loop {
        let plain = dir.join(format!("{stem}.{ext}"));
        let translated = dir.join(format!("translated_{stem}.{ext}"));
        if !plain.exists() && !translated.exists() && !used.contains(&stem) {
            break;
        }
        stem = format!("{base}_{i}");
        i += 1;
    }
    used.insert(stem.clone());
    stem
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string_lossy().to_string())
}

fn ensure_dir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("не удалось создать {}: {e}", dir.display()))
}

// ── Справочники ──────────────────────────────────────────────────────────

fn parse_lang_pairs(raw: &str) -> Vec<Value> {
    raw.lines()
        .filter_map(|line| {
            let line = line.trim();
            let rest = line.strip_prefix('[')?;
            let comma = rest.find("\", \"")?;
            let code = rest[..comma].strip_prefix('"')?;
            let name_start = comma + 4;
            let name_end = rest[name_start..].find("\"")? + name_start;
            Some(json!({ "code": code, "name": &rest[name_start..name_end] }))
        })
        .collect()
}

fn options(app: &AppHandle) -> String {
    let s = settings(app);
    let mut diarize_asr: Vec<String> = vec![crate::neo::GIGAAM_ASR_MODEL.to_string()];
    diarize_asr.extend(models::MODELS.iter().filter(|m| !crate::models::is_groq(m)).map(|m| m.to_string()));
    diarize_asr.push("parakeet-tdt-0.6b-v3.q8_0.gguf".into());
    ok_response(json!({
        "whisper": models::MODELS.iter().filter(|m| !crate::models::is_groq(m)).collect::<Vec<_>>(),
        "groq": models::MODELS.iter().filter(|m| crate::models::is_groq(m)).collect::<Vec<_>>(),
        "diarize_asr": diarize_asr,
        "voice": [
            "diar_streaming_sortformer_4spk-v2.1-Q8_0.gguf",
            "diar_streaming_sortformer_4spk-v2.q8_0.gguf",
            "Nemotron-3-Diarization.q8_0.gguf",
        ],
        "live_engines": ["whisper", "nemotron"],
        "formats": ["txt", "md", "srt", "vtt"],
        "mic_sources": ["", "__system__", "__both__"],
        "asr_languages": parse_lang_pairs(ASR_LANGS_TS),
        "translate_languages": parse_lang_pairs(TRANSLATE_LANGS_TS),
        "name_tokens": ["%md%", "%vm%", "%lang%", "%date%", "%time%", "%src%"],
        "defaults": {
            "transcribe_model": s.transcribe_model,
            "transcribe_format": s.transcribe_format,
            "transcribe_language": s.transcribe_language,
            "transcribe_translate": s.transcribe_translate,
            "transcribe_translate_to": s.transcribe_translate_to,
            "transcribe_name_prefix": s.transcribe_name_prefix,
            "transcribe_name_suffix": s.transcribe_name_suffix,
            "diarize_asr_model": s.diarize_asr_model,
            "diarize_model": s.diarize_model,
            "diarize_format": s.diarize_format,
            "diarize_language": s.diarize_language,
            "diarize_name_prefix": s.diarize_name_prefix,
            "diarize_name_suffix": s.diarize_name_suffix,
            "live_engine": s.live_engine,
            "live_model": s.live_model,
            "live_mic": s.live_mic,
            "live_language": s.live_language,
            "live_pause_sec": s.live_pause_sec,
            "live_paragraph": s.live_paragraph,
            "live_format": s.live_format,
            "live_with_time": s.live_with_time,
            "live_translate": s.live_translate,
            "live_translate_to": s.live_translate_to,
            "api_model": s.api_model,
            "api_use_hotwords": s.api_use_hotwords,
            "api_use_initial_prompt": s.api_use_initial_prompt,
            "api_use_groq_key": s.api_use_groq_key,
            "device": s.device,
            "compute_type": s.compute_type,
        }
    }))
}

// ── Транскрибация файлов ─────────────────────────────────────────────────

fn transcribe(app: &AppHandle, req: &Value) -> String {
    let files = match input_files(req) {
        Ok(v) => v,
        Err(e) => return error_response(&e),
    };
    let s = settings(app);
    let requested_model = str_field(req, "model");
    let model = if requested_model.is_empty() {
        let api_model = s.api_model.trim();
        if api_model.is_empty() { s.transcribe_model.clone() } else { api_model.to_string() }
    } else {
        requested_model
    };
    let format = {
        let v = str_field(req, "format");
        if v.is_empty() { s.transcribe_format.clone() } else { v }
    };
    let format = if crate::subtitles::is_subtitle(&format) {
        if format == "vtt" { "vtt" } else { "srt" }
    } else if format == "md" { "md" } else { "txt" };
    let language = {
        let v = str_field(req, "language");
        if v.is_empty() { s.transcribe_language.clone() } else { v }
    };
    let translate = bool_field(req, "translate", s.transcribe_translate);
    let translate_to = {
        let v = str_field(req, "translate_to");
        if v.is_empty() { s.transcribe_translate_to.clone() } else { v }
    };
    let keep_original = bool_field(req, "keep_original", s.transcribe_keep_original);
    let keep_temp_wav = bool_field(req, "keep_temp_wav", s.transcribe_keep_temp_wav);
    let merge = bool_field(req, "merge", s.transcribe_merge);
    if merge && crate::subtitles::is_subtitle(format) {
        // Merging plain texts into a `.srt` would produce fake cue timings.
        return error_response(
            "Объединение нескольких файлов в SRT/VTT пока не поддерживается — выключите «объединить»",
        );
    }
    let merge_filenames = bool_field(req, "merge_filenames", s.transcribe_merge_filenames);
    let merge_keep_separate = bool_field(req, "merge_keep_separate", s.transcribe_merge_keep_separate);
    let prefix = {
        let v = str_field(req, "name_prefix");
        if v.is_empty() { s.transcribe_name_prefix.clone() } else { v }
    };
    let suffix = {
        let v = str_field(req, "name_suffix");
        if v.is_empty() { s.transcribe_name_suffix.clone() } else { v }
    };
    let explicit_name = str_field(req, "output_name");
    let use_hotwords = bool_field(req, "use_hotwords", s.api_use_hotwords);
    let use_initial_prompt = bool_field(req, "use_initial_prompt", s.api_use_initial_prompt);
    drop(s);

    let dir = {
        let raw = str_field(req, "output_dir");
        if !raw.is_empty() {
            output_path(&raw)
        } else {
            let s = settings(app);
            if s.transcribe_output_locked && !s.transcribe_output_dir.trim().is_empty() {
                output_path(s.transcribe_output_dir.trim())
            } else {
                crate::settings::temp_dir().join("api_out")
            }
        }
    };
    if let Err(e) = ensure_dir(&dir) {
        return error_response(&e);
    }

    let mut used = std::collections::HashSet::new();
    let mut results = Vec::new();
    let mut merged_text = String::new();
    for (i, file) in files.iter().enumerate() {
        let base = if !explicit_name.is_empty() && files.len() == 1 {
            state::output_stem_for("", Some(std::slice::from_ref(&explicit_name)), 0)
        } else {
            templated_stem(file, &prefix, &suffix, &model, "", &language)
        };
        let stem = unique_stem(&base, &dir, format, &mut used);
        let opts = ApiTranscribeOpts {
            language: language.clone(),
            format: format.into(),
            model: model.clone(),
            translate,
            translate_to: translate_to.clone(),
            use_hotwords,
            use_initial_prompt,
            hotwords: array_field(req, "hotwords"),
            initial_prompt: str_field(req, "initial_prompt"),
            output_dir: dir.to_string_lossy().to_string(),
            output_name: stem.clone(),
            keep_original,
            keep_temp_wav,
            device: str_field(req, "device"),
            compute_type: str_field(req, "compute_type"),
            temperature: str_field(req, "temperature"),
            condition_on_previous_text: req.get("condition_on_previous_text").and_then(Value::as_bool),
            suppress_silence_hallucinations: req.get("suppress_silence_hallucinations").and_then(Value::as_bool),
            word_timestamps: bool_field(req, "word_timestamps", false),
            repetition_penalty: f64_field(req, "repetition_penalty"),
            no_speech_threshold: f64_field(req, "no_speech_threshold"),
            log_prob_threshold: f64_field(req, "log_prob_threshold"),
            compression_ratio_threshold: f64_field(req, "compression_ratio_threshold"),
            vad_enabled: req.get("vad_enabled").and_then(Value::as_bool),
            vad_min_silence_ms: u64_field(req, "vad_min_silence_ms"),
            hotword_limit: u64_field(req, "hotword_limit"),
            hotword_weight: u64_field(req, "hotword_weight"),
            api_key: str_field(req, "api_key"),
            groq_prompt: req.get("groq_prompt").and_then(Value::as_str).map(|v| v.to_string()),
            groq_temperature: f64_field(req, "groq_temperature"),
            groq_language: str_field(req, "groq_language"),
        };
        let path = file.to_string_lossy().to_string();
        match state::transcribe_file_via_script(app, &path, &opts) {
            Ok(mut v) => {
                if let Some(obj) = v.as_object_mut() {
                    obj.insert("input".into(), json!(path));
                    obj.insert("output_stem".into(), json!(stem));
                }
                if merge {
                    if !merged_text.is_empty() {
                        merged_text.push_str("\n\n");
                    }
                    if merge_filenames {
                        merged_text.push_str(&format!("{}\n\n", file_name(file)));
                    }
                    merged_text.push_str(v.get("text").and_then(Value::as_str).unwrap_or(""));
                }
                results.push(v);
            }
            Err(e) => return error_response(&format!("{}: {}", file_name(file), e)),
        }
        let _ = i;
    }

    let mut answer = json!({ "files": results, "output_dir": dir.to_string_lossy() });
    if merge {
        let base = str_field(req, "merged_name");
        let base = if base.is_empty() { "merged".to_string() } else { base };
        let stem = unique_stem(&base, &dir, format, &mut used);
        let out = dir.join(format!("{stem}.{format}"));
        let body = if format == "md" {
            format!("# {stem}\n\n{merged_text}\n")
        } else {
            format!("{merged_text}\n")
        };
        if let Err(e) = std::fs::write(&out, body) {
            return error_response(&e.to_string());
        }
        if !merge_keep_separate {
            let outputs: Vec<String> = answer["files"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|r| r.get("output_file").and_then(Value::as_str))
                        .map(|p| p.to_string())
                        .collect()
                })
                .unwrap_or_default();
            for p in outputs {
                let _ = std::fs::remove_file(p);
            }
        }
        if let Some(obj) = answer.as_object_mut() {
            obj.insert("merged".into(), json!({
                "output_file": out.to_string_lossy(),
                "text": merged_text,
            }));
        }
    }
    ok_response(answer)
}

// ── «По голосам» ─────────────────────────────────────────────────────────

fn diarize(app: &AppHandle, req: &Value) -> String {
    let files = match input_files(req) {
        Ok(v) => v,
        Err(e) => return error_response(&e),
    };
    let s = settings(app);
    let asr_model = {
        let v = str_field(req, "asr_model");
        if v.is_empty() { str_field(req, "model") } else { v }
    };
    let asr_model = if asr_model.is_empty() { s.diarize_asr_model.clone() } else { asr_model };
    let mut voice_model = {
        let v = str_field(req, "voice_model");
        if v.is_empty() { str_field(req, "diar_model") } else { v }
    };
    if voice_model.is_empty() {
        voice_model = s.diarize_model.clone();
    }
    if asr_model == crate::neo::GIGAAM_ASR_MODEL {
        voice_model = "diar_streaming_sortformer_4spk-v2.1-Q8_0.gguf".into();
    }
    let format = {
        let v = str_field(req, "format");
        if v.is_empty() { s.diarize_format.clone() } else { v }
    };
    let format = if crate::subtitles::is_subtitle(&format) {
        if format == "vtt" { "vtt" } else { "srt" }
    } else if format == "md" { "md" } else { "txt" };
    let language = {
        let v = str_field(req, "language");
        if v.is_empty() { s.diarize_language.clone() } else { v }
    };
    let translate = bool_field(req, "translate", s.diarize_translate);
    let translate_to = {
        let v = str_field(req, "translate_to");
        if v.is_empty() { s.diarize_translate_to.clone() } else { v }
    };
    let keep_original = bool_field(req, "keep_original", s.diarize_keep_original);
    let prefix = {
        let v = str_field(req, "name_prefix");
        if v.is_empty() { s.diarize_name_prefix.clone() } else { v }
    };
    let suffix = {
        let v = str_field(req, "name_suffix");
        if v.is_empty() { s.diarize_name_suffix.clone() } else { v }
    };
    let speaker_names = if req.get("speaker_names").is_some() {
        Some(array_field(req, "speaker_names"))
    } else {
        Some(s.diarize_speaker_names.clone())
    };
    drop(s);

    let dir = {
        let raw = str_field(req, "output_dir");
        if !raw.is_empty() {
            output_path(&raw)
        } else {
            let s = settings(app);
            if s.diarize_output_locked && !s.diarize_output_dir.trim().is_empty() {
                output_path(s.diarize_output_dir.trim())
            } else {
                files.first()
                    .and_then(|p| p.parent().map(|d| d.to_path_buf()))
                    .unwrap_or_else(|| crate::settings::temp_dir().join("api_out"))
            }
        }
    };
    if let Err(e) = ensure_dir(&dir) {
        return error_response(&e);
    }

    let explicit = array_field(req, "output_names");
    let mut used = std::collections::HashSet::new();
    let mut stems = Vec::new();
    for (i, file) in files.iter().enumerate() {
        let base = explicit
            .get(i)
            .filter(|s| !s.is_empty())
            .map(|s| state::output_stem_for("", Some(std::slice::from_ref(s)), 0))
            .unwrap_or_else(|| templated_stem(file, &prefix, &suffix, &asr_model, &voice_model, &language));
        stems.push(unique_stem(&base, &dir, format, &mut used));
    }
    let paths: Vec<String> = files.iter().map(|p| p.to_string_lossy().to_string()).collect();
    let segments_by_file = match crate::neo::diarize_files(
        app,
        &paths,
        &dir.to_string_lossy(),
        format,
        &language,
        translate,
        &translate_to,
        &asr_model,
        &voice_model,
        Some(&stems),
        keep_original,
        speaker_names.as_deref(),
    ) {
        Ok(v) => v,
        Err(e) => return error_response(&e),
    };

    let mut results = Vec::new();
    for (i, file) in files.iter().enumerate() {
        let stem = &stems[i];
        let plain = dir.join(format!("{stem}.{format}"));
        let translated = dir.join(format!("translated_{stem}.{format}"));
        let chosen = if translated.exists() { translated } else { plain };
        let text = std::fs::read(&chosen)
            .map(|b| String::from_utf8_lossy(&b).to_string())
            .unwrap_or_default();
        results.push(json!({
            "input": file.to_string_lossy(),
            "output_file": chosen.to_string_lossy(),
            "text": text,
            "asr_model": asr_model,
            "voice_model": voice_model,
            // Real engine cues with speaker labels; never parsed from SRT.
            "segments": segments_by_file.get(i).cloned().unwrap_or_default(),
        }));
    }
    ok_response(json!({
        "files": results,
        "output_dir": dir.to_string_lossy(),
        "asr_model": asr_model,
        "voice_model": voice_model,
    }))
}

// ── Live ─────────────────────────────────────────────────────────────────

fn live_active(app: &AppHandle) -> bool {
    let state = app.state::<Arc<AppState>>();
    state.live.lock().unwrap().is_some() || state.neo_live.lock().unwrap().is_some()
}

fn live_start(app: &AppHandle, req: &Value) -> String {
    if live_active(app) {
        return error_response("Live уже запущен");
    }
    let s = settings(app);
    let default_engine = s.live_engine.clone();
    let default_model = s.live_model.clone();
    let default_mic = s.live_mic.clone();
    let default_lang = s.live_language.clone();
    let default_keep = s.live_keep_dictation;
    let default_pause = s.live_pause_sec;
    let default_paragraph = s.live_paragraph;
    drop(s);

    let model = {
        let v = str_field(req, "model");
        if v.is_empty() { default_model } else { v }
    };
    let mic = {
        let v = str_field(req, "mic");
        if v.is_empty() { default_mic } else { v }
    };
    let language = {
        let v = str_field(req, "language");
        if v.is_empty() { default_lang } else { v }
    };
    let engine = {
        let v = str_field(req, "engine");
        if v.is_empty() { default_engine } else { v }
    };
    let pause_sec = f64_field(req, "pause_sec").unwrap_or(default_pause);
    let paragraph = bool_field(req, "paragraph", default_paragraph);
    let keep_dictation = bool_field(req, "keep_dictation", default_keep);

    let result = if engine == "nemotron" || model == "nemotron-live" {
        let neo_model = {
            let v = str_field(req, "neo_model");
            if v.is_empty() {
                settings(app).neo_model.clone()
            } else {
                v
            }
        };
        crate::neo::start_neo_live_with_options(
            app,
            mic,
            language,
            neo_model,
            Some(pause_sec),
            Some(paragraph),
        )
    } else {
        state::start_live_api(
            app,
            mic,
            keep_dictation,
            model,
            language,
            Some(pause_sec),
            Some(paragraph),
        )
    };
    match result {
        Ok(()) => ok_response(json!({"active": true, "engine": engine})),
        Err(e) => error_response(&e),
    }
}

fn live_stop(app: &AppHandle) -> String {
    let state = app.state::<Arc<AppState>>();
    let neo = state.neo_live.lock().unwrap().is_some();
    drop(state);
    if neo {
        crate::neo::stop_neo_live(app);
    } else {
        state::stop_live(app);
    }
    ok_response(json!({"active": false, "phase": "stopping"}))
}

fn live_clear(app: &AppHandle) -> String {
    state::clear_live_text(app);
    ok_response(json!({"text": ""}))
}

fn translate_via_engine(app: &AppHandle, text: &str, target: &str, source: &str) -> Result<String, String> {
    if text.trim().is_empty() || target.trim().is_empty() {
        return Ok(text.to_string());
    }
    let state = app.state::<Arc<AppState>>().inner().clone();
    let src = text.to_string();
    let tgt = target.to_string();
    let lang = source.to_string();
    let out = state.engine_call(|e| {
        e.call(&mut json!({
            "cmd": "translate_text",
            "text": src,
            "target_lang": tgt,
            "source_lang": if lang.is_empty() { Value::Null } else { json!(lang) },
        }))
    })?;
    Ok(out.get("text").and_then(Value::as_str).unwrap_or(text).to_string())
}

fn live_status(app: &AppHandle, req: &Value) -> String {
    let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();
    let s = state.settings.lock().unwrap();
    let default_lang = s.live_language.clone();
    let default_translate = s.live_translate;
    let default_translate_to = s.live_translate_to.clone();
    let default_format = s.live_format.clone();
    let default_with_time = s.live_with_time;
    let default_pause = s.live_pause_sec;
    let default_paragraph = s.live_paragraph;
    drop(s);

    let active = live_active(app);
    let text = state.live_text.lock().unwrap().clone();
    let language = {
        let v = str_field(req, "language");
        if v.is_empty() { default_lang } else { v }
    };
    let translate = bool_field(req, "translate", default_translate);
    let translate_to = {
        let v = str_field(req, "translate_to");
        if v.is_empty() { default_translate_to } else { v }
    };
    let translated = if translate {
        match translate_via_engine(app, &text, &translate_to, &language) {
            Ok(v) => Some(v),
            Err(e) => return error_response(&e),
        }
    } else {
        None
    };
    let with_time = bool_field(req, "with_time", default_with_time);
    ok_response(json!({
        "active": active,
        "text": text,
        "translated_text": translated,
        "language": language,
        "format": if str_field(req, "format").is_empty() { default_format } else { str_field(req, "format") },
        "with_time": with_time,
        "pause_sec": f64_field(req, "pause_sec").unwrap_or(default_pause),
        "paragraph": bool_field(req, "paragraph", default_paragraph),
    }))
}

fn live_save(app: &AppHandle, req: &Value) -> String {
    let s = settings(app);
    let default_format = s.live_format.clone();
    let default_with_time = s.live_with_time;
    let default_translate = s.live_translate;
    let default_translate_to = s.live_translate_to.clone();
    let default_lang = s.live_language.clone();
    let default_dir = s.live_save_dir.clone();
    drop(s);

    let text = str_field(req, "text");
    let text = if text.is_empty() {
        app.state::<Arc<AppState>>().live_text.lock().unwrap().clone()
    } else {
        text
    };
    if text.trim().is_empty() {
        return error_response("нет текста для сохранения");
    }
    let format = {
        let v = str_field(req, "format");
        if v.is_empty() { default_format } else { v }
    };
    // Live text has no word timings, so subtitle formats are not offered here.
    let format = if format == "md" { "md" } else { "txt" };
    let translate = bool_field(req, "translate", default_translate);
    let translate_to = {
        let v = str_field(req, "translate_to");
        if v.is_empty() { default_translate_to } else { v }
    };
    let language = {
        let v = str_field(req, "language");
        if v.is_empty() { default_lang } else { v }
    };
    let ready = if translate {
        match translate_via_engine(app, &text, &translate_to, &language) {
            Ok(v) => v,
            Err(e) => return error_response(&e),
        }
    } else {
        text
    };
    let with_time = bool_field(req, "with_time", default_with_time);
    let body = if with_time {
        let (date, time) = local_now();
        format!("[{date} {time}]\n\n{ready}\n")
    } else {
        format!("{ready}\n")
    };
    let dir = {
        let v = str_field(req, "output_dir");
        if v.is_empty() { default_dir } else { v }
    };
    let path = {
        let explicit = str_field(req, "path");
        if !explicit.is_empty() {
            output_path(&explicit)
        } else if dir.is_empty() {
            return error_response("нужен path или output_dir (либо настройка live_save_dir)");
        } else {
            let (_, time) = local_now();
            output_path(&dir).join(format!("live_{}.{}", time.replace(':', "-"), format))
        }
    };
    if let Some(parent) = path.parent() {
        if let Err(e) = ensure_dir(parent) {
            return error_response(&e);
        }
    }
    match crate::commands::save_text_file(path.to_string_lossy().to_string(), body) {
        Ok(()) => ok_response(json!({"output_file": path.to_string_lossy()})),
        Err(e) => error_response(&e),
    }
}

// ── Команды ──────────────────────────────────────────────────────────────

/// Единая точка обработки запроса для всех транспортов: pipe, HTTP и MCP.
pub fn handle_line(app: &AppHandle, line: &str) -> String {
    let req: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => return error_response(&format!("bad json: {e}")),
    };
    let cmd = str_field(&req, "cmd");
    let app_state = app.state::<Arc<AppState>>();
    if !app_state.settings.lock().unwrap().api_enabled {
        return error_response("локальный API выключен в настройках");
    }
    match cmd.as_str() {
        "status" => ok_response(json!({
            "status": state::engine_status(&app_state),
            "live_active": live_active(app),
            "api_enabled": true,
        })),
        "options" | "models" => options(app),
        "modules" => ok_response(json!({ "items": crate::modules::modules_list() })),
        "module_download" => {
            let id = str_field(&req, "id");
            if id.is_empty() {
                return error_response("id is required");
            }
            match crate::modules::download_sync(app, &id) {
                Ok(v) => ok_response(v),
                Err(e) => error_response(&e),
            }
        }
        "module_verify" => {
            let id = str_field(&req, "id");
            if id.is_empty() {
                return error_response("id is required");
            }
            match crate::modules::verify_sync(&id) {
                Ok(v) => ok_response(v),
                Err(e) => error_response(&e),
            }
        }
        "module_remove" => {
            let id = str_field(&req, "id");
            if id.is_empty() {
                return error_response("id is required");
            }
            match crate::modules::remove_sync(&id) {
                Ok(v) => ok_response(v),
                Err(e) => error_response(&e),
            }
        }
        "transcribe" => transcribe(app, &req),
        "diarize" => diarize(app, &req),
        "translate" => {
            let text = str_field(&req, "text");
            let target = {
                let v = str_field(&req, "target_lang");
                if v.is_empty() { str_field(&req, "translate_to") } else { v }
            };
            if target.is_empty() {
                return error_response("target_lang is required");
            }
            match translate_via_engine(app, &text, &target, &str_field(&req, "source_lang")) {
                Ok(v) => ok_response(json!({ "text": v, "target_lang": target })),
                Err(e) => error_response(&e),
            }
        }
        "live_start" => live_start(app, &req),
        "live_status" => live_status(app, &req),
        "live_stop" => live_stop(app),
        "live_clear" => live_clear(app),
        "live_save" => live_save(app, &req),
        "cancel" => {
            state::cancel_file_transcription(&app_state);
            ok_response(json!({ "cancelled": true }))
        }
        "cancel_diarize" => {
            let file = str_field(&req, "file");
            if file.is_empty() {
                crate::neo::cancel_diarize_all();
            } else {
                crate::neo::cancel_diarize_file(file);
            }
            ok_response(json!({ "cancelled": true }))
        }
        other => error_response(&format!("unknown cmd: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_input_expands_media_files() {
        let root = crate::settings::temp_dir()
            .join(format!("api-folder-test-{}", std::process::id()));
        let nested = root.join("nested");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(root.join("a.mp3"), b"x").unwrap();
        std::fs::write(root.join("b.wav"), b"x").unwrap();
        std::fs::write(root.join("notes.txt"), b"x").unwrap();
        std::fs::write(nested.join("c.flac"), b"x").unwrap();

        let folder = root.to_string_lossy().to_string();
        let top = input_files(&json!({"input": folder})).unwrap();
        assert_eq!(top.len(), 2, "txt must be ignored");
        let all = input_files(&json!({"input": folder, "recursive": true})).unwrap();
        assert_eq!(all.len(), 3, "nested flac must be included");

        let explicit = root.join("notes.txt").to_string_lossy().to_string();
        let one = input_files(&json!({"files": [explicit]})).unwrap();
        assert_eq!(one.len(), 1, "explicit files keep the old behaviour");
        assert!(input_files(&json!({"input": nested.to_string_lossy()})).is_ok());

        let _ = std::fs::remove_dir_all(&root);
    }
}
