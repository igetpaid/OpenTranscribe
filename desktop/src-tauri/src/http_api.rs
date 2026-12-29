//! Loopback HTTP-транспорт для локального API.
//!
//! По умолчанию выключен. Слушает только `127.0.0.1`; от `Host` и `Origin`
//! требуется локальное значение — это закрывает путь DNS-rebinding из браузера.
//!
//! Основной путь — стандартный MCP Streamable HTTP (`POST /mcp`), один
//! JSON-RPC на POST. Дополнительно оставлен простой `POST /api` с той же
//! JSON-строкой, что и в pipe: `{"cmd":"status"}`. Ответ — `{"ok":true,...}`.
//! `GET /health` возвращает факт работы сервиса и список транспортов.
//!
//! Необязательный пароль из настроек проверяется для обоих путей; pipe и
//! stdio-MCP его не используют.

use crate::local_api;
use crate::mcp;
use crate::settings::Settings;
use crate::state;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Manager};

const MAX_HEAD: usize = 16 * 1024;
const MAX_JSON_BODY: usize = 1 << 20;
const MAX_AUDIO_BODY: usize = 64 << 20;
const IO_TIMEOUT: Duration = Duration::from_secs(30);
const HEAD_END: &[u8] = b"\r\n\r\n";
const LF_END: &[u8] = b"\n\n";

struct Listener {
    port: u16,
    stop: Arc<AtomicBool>,
}

static ACTIVE: OnceLock<Mutex<Option<Listener>>> = OnceLock::new();

fn active() -> &'static Mutex<Option<Listener>> {
    ACTIVE.get_or_init(|| Mutex::new(None))
}

/// Вызывается при старте приложения и при каждом сохранении настроек.
/// Старый слушатель останавливается, новый поднимается на новом порту.
pub fn sync(app: &AppHandle, old: Option<&Settings>, new: &Settings) {
    let changed = match old {
        None => true,
        Some(o) => {
            o.api_http_enabled != new.api_http_enabled || o.api_http_port != new.api_http_port
        }
    };
    if !changed {
        return;
    }
    stop_current();
    if new.api_http_enabled && new.api_http_port != 0 {
        start(app.clone(), new.api_http_port);
    }
}

fn stop_current() {
    let slot = active();
    let old = slot.lock().unwrap().take();
    if let Some(listener) = old {
        listener.stop.store(true, Ordering::SeqCst);
        // Разбудить accept() без ожидания клиента.
        if let Ok(mut s) = TcpStream::connect(("127.0.0.1", listener.port)) {
            let _ = s.write_all(
                b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            );
        }
        state::dbg(&format!(
            "HTTP API: stopping listener on 127.0.0.1:{}",
            listener.port
        ));
    }
}

fn start(app: AppHandle, port: u16) {
    let stop = Arc::new(AtomicBool::new(false));
    *active().lock().unwrap() = Some(Listener {
        port,
        stop: stop.clone(),
    });
    std::thread::spawn(move || serve(app, port, stop));
}

fn serve(app: AppHandle, port: u16, stop: Arc<AtomicBool>) {
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            state::dbg(&format!(
                "HTTP API: не удалось слушать 127.0.0.1:{port}: {e}"
            ));
            let mut guard = active().lock().unwrap();
            if guard
                .as_ref()
                .map(|l| Arc::ptr_eq(&l.stop, &stop))
                .unwrap_or(false)
            {
                *guard = None;
            }
            return;
        }
    };
    let _ = listener.set_nonblocking(true);
    state::dbg(&format!("HTTP API: listening on http://127.0.0.1:{port}/api"));

    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                let app = app.clone();
                let stop = stop.clone();
                std::thread::spawn(move || handle_client(stream, app, stop));
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(80));
            }
            Err(e) => {
                state::dbg(&format!("HTTP API: accept: {e}"));
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
    state::dbg(&format!("HTTP API: listener on {port} stopped"));
}

struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    fn query(&self) -> &str {
        self.path.split_once('?').map(|(_, q)| q).unwrap_or("")
    }
}

fn read_request(stream: &mut TcpStream) -> Result<Request, (&'static str, String)> {
    let mut raw = Vec::new();
    let mut byte = [0u8; 1];
    // Читаем шапку до CRLFCRLF (допускаем и LF-only).
    loop {
        match stream.read(&mut byte) {
            Ok(0) => break,
            Ok(_) => {
                raw.push(byte[0]);
                if raw.len() > MAX_HEAD {
                    return Err(("413 Request Entity Too Large", "headers too large".into()));
                }
                let n = raw.len();
                if (n >= 4 && &raw[n - 4..] == HEAD_END)
                    || (n >= 2 && &raw[n - 2..] == LF_END)
                {
                    break;
                }
            }
            Err(e) => return Err(("400 Bad Request", format!("read headers: {e}"))),
        }
    }
    let split = raw
        .windows(4)
        .position(|w| w == HEAD_END)
        .map(|p| p + 4)
        .or_else(|| raw.windows(2).position(|w| w == LF_END).map(|p| p + 2))
        .unwrap_or(raw.len());
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let mut lines = head.split("\r\n").flat_map(|l| l.split('\n'));
    let first = lines.next().unwrap_or("").trim();
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("/").to_string();
    if method.is_empty() || path.is_empty() {
        return Err(("400 Bad Request", "malformed request line".into()));
    }
    let mut headers = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let len: usize = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse().ok())
        .unwrap_or(0);
    // Audio uploads are much bigger than JSON commands, but still bounded.
    let limit = if path.starts_with("/v1/audio/") {
        MAX_AUDIO_BODY
    } else {
        MAX_JSON_BODY
    };
    if len > limit {
        return Err(("413 Request Entity Too Large", "body too large".into()));
    }
    let mut body = vec![0u8; len];
    if len > 0 {
        if let Err(e) = stream.read_exact(&mut body) {
            return Err(("400 Bad Request", format!("read body: {e}")));
        }
    }
    Ok(Request { method, path, headers, body })
}

/// Проверка `Host`/`Origin`: только loopback. Иначе браузер может через
/// DNS-rebinding заставить страницу с другого домена дёргать наш API.
fn check_origin(req: &Request) -> Result<Option<String>, String> {
    let host = req.header("Host").unwrap_or("").to_string();
    let host_only = host
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(&host)
        .split(':')
        .next()
        .unwrap_or("")
        .trim_matches(['[', ']'])
        .to_string();
    if !matches!(host_only.as_str(), "127.0.0.1" | "localhost" | "::1") {
        return Err(format!("Host не является loopback: {host}"));
    }

    let origin = req.header("Origin").unwrap_or("").trim().to_string();
    if origin.is_empty() || origin == "null" {
        return Ok(None);
    }
    let after = origin
        .split_once("://")
        .map(|(_, rest)| rest)
        .ok_or_else(|| format!("неверный Origin: {origin}"))?;
    let host_port = after.split('/').next().unwrap_or("");
    let o_host = host_port
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(host_port)
        .split(':')
        .next()
        .unwrap_or("")
        .trim_matches(['[', ']']);
    if matches!(o_host, "127.0.0.1" | "localhost" | "::1") {
        Ok(Some(origin))
    } else {
        Err(format!("Origin не является loopback: {origin}"))
    }
}

/// Необязательный пароль HTTP. Пусто в настройках = пускаем всех локальных
/// клиентов; заполнено = нужен `Authorization: Bearer <token>` (или
/// `X-OpenTranscribe-Token: <token>`). Pipe и stdio-MCP токен не используют.
fn check_token(req: &Request, settings: &Settings) -> Result<(), String> {
    let expected = settings.api_http_token.trim();
    if expected.is_empty() {
        return Ok(());
    }
    let provided = req
        .header("Authorization")
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .map(str::trim)
        .or_else(|| req.header("X-OpenTranscribe-Token").map(str::trim));
    if provided == Some(expected) {
        Ok(())
    } else {
        Err("неверный или отсутствующий токен HTTP API".into())
    }
}

/// Заголовки `Mcp-Name` и `Mcp-Param-*` могут прийти в Base64-обёртке
/// `=?base64?...?=` — specification требует её распаковать перед сравнением.
fn decode_mcp_header(value: &str) -> Option<String> {
    let value = value.trim();
    if let Some(encoded) = value
        .strip_prefix("=?base64?")
        .and_then(|v| v.strip_suffix("?="))
    {
        use base64::Engine as _;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .ok()?;
        String::from_utf8(bytes).ok()
    } else {
        Some(value.to_string())
    }
}

/// `POST /mcp` — стандартный Streamable HTTP (спека MCP 2026-07-28).
/// Один JSON-RPC на POST, ответ — `application/json`. SSE не нужен: наш API
/// синхронный, а уведомления клиенту мы не шлём.
fn handle_mcp(req: &Request, _app: &AppHandle, cors: Option<&str>, stream: &mut TcpStream) {
    let body = req.body_text();
    let parsed: Value = match serde_json::from_str(body.trim()) {
        Ok(v) => v,
        Err(e) => {
            let err = mcp::rpc_error(Value::Null, -32700, format!("Parse error: {e}"));
            write_json(stream, "400 Bad Request", &err, cors);
            return;
        }
    };
    let id = parsed.get("id").cloned().unwrap_or(Value::Null);
    let method = parsed
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let is_notification = parsed.get("id").is_none();
    let body_version = parsed
        .get("params")
        .and_then(|p| p.get("_meta"))
        .and_then(|m| m.get("io.modelcontextprotocol/protocolVersion"))
        .and_then(Value::as_str);
    let declared_version = body_version.or_else(|| {
        if method == "initialize" {
            parsed
                .get("params")
                .and_then(|p| p.get("protocolVersion"))
                .and_then(Value::as_str)
        } else {
            None
        }
    });
    let body_name = if method == "tools/call" {
        parsed
            .get("params")
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
    } else {
        None
    };

    // Server Validation: заголовки обязаны совпадать с телом (-32020).
    // У legacy-initialize (_meta ещё не было) и у уведомлений требование
    // заголовков не определено — для них проверка мягче.
    let header_version = req.header("MCP-Protocol-Version").map(str::trim);
    let header_method = req.header("Mcp-Method").map(str::trim);
    let header_name = req.header("Mcp-Name").map(str::trim);
    let legacy = is_notification
        || (method == "initialize" && header_version.is_none() && body_version.is_none());
    let version_ok = match (header_version, body_version) {
        (Some(h), Some(b)) => h == b,
        (None, None) => legacy,
        _ => false,
    };
    let method_ok = match header_method {
        Some(h) => h == method,
        None => legacy,
    };
    let name_ok = match (body_name, header_name) {
        (Some(b), Some(h)) => decode_mcp_header(h).as_deref() == Some(b),
        (None, _) => true,
        (Some(_), None) => legacy,
    };
    if !version_ok || !method_ok || !name_ok {
        let detail = if !version_ok {
            "MCP-Protocol-Version отсутствует или не совпадает с _meta"
        } else if !method_ok {
            "Mcp-Method отсутствует или не совпадает с method"
        } else {
            "Mcp-Name отсутствует или не совпадает с params.name"
        };
        let err = mcp::rpc_error(id, -32020, format!("Header mismatch: {detail}"));
        write_json(stream, "400 Bad Request", &err, cors);
        return;
    }

    if let Some(version) = declared_version {
        if !mcp::supported_versions().contains(&version) {
            let err = mcp::unsupported_version(id, version);
            write_json(stream, "400 Bad Request", &err, cors);
            return;
        }
    }
    if !matches!(
        method.as_str(),
        "initialize"
            | "server/discover"
            | "ping"
            | "tools/list"
            | "tools/call"
            | "notifications/initialized"
            | "notifications/cancelled"
    ) {
        let err = mcp::rpc_error(id, -32601, format!("Method not found: {method}"));
        write_json(stream, "404 Not Found", &err, cors);
        return;
    }
    // Notification: спецификация предписывает 202 Accepted без тела.
    if is_notification {
        write_empty(stream, "202 Accepted", cors);
        return;
    }
    let answer = match mcp::dispatch(&body) {
        Some(v) => v,
        None => {
            write_empty(stream, "202 Accepted", cors);
            return;
        }
    };
    write_json(stream, "200 OK", &answer, cors);
}

// ── OpenAI-совместимая загрузка аудио ─────────────────────────────────────

#[derive(Debug)]
struct Part {
    name: String,
    filename: Option<String>,
    data: Vec<u8>,
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn boundary_from_content_type(value: &str) -> Result<String, String> {
    for param in value.split(';').skip(1) {
        if let Some((key, raw)) = param.trim().split_once('=') {
            if key.eq_ignore_ascii_case("boundary") {
                let boundary = raw.trim().trim_matches('"');
                if !boundary.is_empty() {
                    return Ok(boundary.to_string());
                }
            }
        }
    }
    Err("Content-Type должен быть multipart/form-data с boundary".into())
}

fn disposition_attr(line: &str, key: &str) -> Option<String> {
    let (_, value) = line.split_once(';')?;
    for part in value.split(';') {
        let part = part.trim();
        if let Some((name, raw)) = part.split_once('=') {
            if name.trim().eq_ignore_ascii_case(key) {
                return Some(raw.trim().trim_matches('"').to_string());
            }
        }
    }
    None
}

fn parse_multipart(body: &[u8], boundary: &str) -> Result<Vec<Part>, String> {
    let delimiter = format!("--{boundary}").into_bytes();
    let mut cursor = 0usize;
    let mut parts = Vec::new();
    while cursor < body.len() {
        let relative = find_bytes(&body[cursor..], &delimiter)
            .ok_or_else(|| "multipart: граница не найдена".to_string())?;
        let after = cursor + relative + delimiter.len();
        if body.get(after..after + 2) == Some(b"--") {
            break;
        }
        let mut head_start = after;
        if body.get(head_start..head_start + 2) == Some(b"\r\n") {
            head_start += 2;
        } else if body.get(head_start..head_start + 1) == Some(b"\n") {
            head_start += 1;
        } else {
            return Err("multipart: нет перевода строки после границы".into());
        }
        let (head_end, sep_len) = if let Some(offset) = find_bytes(&body[head_start..], b"\r\n\r\n") {
            (head_start + offset, 4)
        } else if let Some(offset) = find_bytes(&body[head_start..], b"\n\n") {
            (head_start + offset, 2)
        } else {
            return Err("multipart: шапка части не завершена".into());
        };
        let headers = String::from_utf8_lossy(&body[head_start..head_end]).to_string();
        let disposition = headers
            .lines()
            .find(|line| line.to_ascii_lowercase().starts_with("content-disposition:"))
            .unwrap_or("");
        let name = disposition_attr(disposition, "name").unwrap_or_default();
        if name.is_empty() {
            return Err("multipart: у части нет name".into());
        }
        let filename = disposition_attr(disposition, "filename");
        let data_start = head_end + sep_len;
        let next = find_bytes(&body[data_start..], &delimiter)
            .ok_or_else(|| "multipart: нет закрывающей границы".to_string())?;
        let mut data_end = data_start + next;
        if data_end >= 2 && body.get(data_end - 2..data_end) == Some(b"\r\n") {
            data_end -= 2;
        } else if data_end >= 1 && body.get(data_end - 1..data_end) == Some(b"\n") {
            data_end -= 1;
        }
        parts.push(Part {
            name,
            filename,
            data: body[data_start..data_end].to_vec(),
        });
        cursor = data_end;
    }
    if parts.is_empty() {
        return Err("multipart: нет частей".into());
    }
    Ok(parts)
}

fn field<'a>(parts: &'a [Part], name: &str) -> Option<&'a str> {
    parts
        .iter()
        .rev()
        .find(|part| part.name == name)
        .map(|part| std::str::from_utf8(&part.data).unwrap_or("").trim())
}

const UPLOAD_EXTENSIONS: &[&str] = &[
    "wav", "mp3", "m4a", "aac", "flac", "ogg", "opus", "webm", "mp4", "avi", "mkv", "mov", "wma",
];
static UPLOAD_COUNTER: AtomicU64 = AtomicU64::new(0);

fn save_upload(part: &Part) -> Result<(std::path::PathBuf, std::path::PathBuf), String> {
    let filename = part.filename.as_deref().unwrap_or("upload.wav");
    let extension = std::path::Path::new(filename)
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !UPLOAD_EXTENSIONS.contains(&extension.as_str()) {
        return Err(format!("неподдерживаемое расширение аудио: .{extension}"));
    }
    // The user-supplied name is never used as a path — only its extension.
    let unique = UPLOAD_COUNTER.fetch_add(1, Ordering::SeqCst);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = crate::settings::temp_dir().join(format!(
        "oai_upload_{}_{}_{}",
        std::process::id(),
        nanos,
        unique
    ));
    std::fs::create_dir_all(&dir).map_err(|e| format!("temp dir: {e}"))?;
    let path = dir.join(format!("upload.{extension}"));
    std::fs::write(&path, &part.data).map_err(|e| {
        let _ = std::fs::remove_dir_all(&dir);
        format!("запись загруженного файла: {e}")
    })?;
    Ok((path, dir))
}

fn api_error(stream: &mut TcpStream, status: &str, message: String, cors: Option<&str>) {
    let body = json!({"error": {"message": message, "type": "invalid_request_error"}}).to_string();
    write_json(stream, status, &body, cors);
}

/// `A`, `B`, … then `AA`, `AB`, … — labels are assigned by first appearance,
/// not by the engine's numeric ids (OpenAI's `diarized_json` contract).
fn speaker_letter(index: usize) -> String {
    let mut n = index;
    let mut chars = Vec::new();
    loop {
        chars.push((b'A' + (n % 26) as u8) as char);
        if n < 26 {
            break;
        }
        n = n / 26 - 1;
    }
    chars.into_iter().rev().collect()
}

/// Build the OpenAI-shaped `diarized_json` body from real engine cues.
/// No word timings and no invented speakers: this format is segment-first.
fn build_diarized_json(first: &Value) -> Result<Value, String> {
    let raw = first
        .get("segments")
        .and_then(Value::as_array)
        .ok_or_else(|| "диаризация не вернула сегменты".to_string())?;
    let cues = crate::subtitles::parse_segments(raw);
    if cues.is_empty() {
        return Err("диаризация не вернула сегменты с реальными таймкодами".into());
    }

    let mut labels: Vec<String> = Vec::new();
    for cue in &cues {
        let label = cue.speaker.as_deref().unwrap_or("").trim();
        if label.is_empty() {
            return Err("у сегмента диаризации нет метки спикера".into());
        }
        if !labels.iter().any(|known| known == label) {
            labels.push(label.to_string());
        }
    }

    let segments = cues
        .iter()
        .enumerate()
        .map(|(i, cue)| {
            let raw_label = cue.speaker.as_deref().unwrap_or("");
            let pos = labels.iter().position(|known| known == raw_label).unwrap_or(0);
            json!({
                "id": format!("seg_{:03}", i + 1),
                "type": "transcript.text.segment",
                "start": cue.start,
                "end": cue.end,
                "speaker": speaker_letter(pos),
                "text": cue.text,
            })
        })
        .collect::<Vec<_>>();
    let text = cues.iter().map(|cue| cue.text.clone()).collect::<Vec<_>>().join("\n");
    let duration = cues.iter().map(|cue| cue.end).fold(0.0_f64, f64::max);

    Ok(json!({
        "task": "transcribe",
        "duration": duration,
        "text": text,
        "segments": segments,
    }))
}

fn write_raw(stream: &mut TcpStream, status: &str, content_type: &str, body: &[u8], cors: Option<&str>) {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\nVary: Origin\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type, Accept, Authorization, X-OpenTranscribe-Token\r\n",
        body.len()
    );
    head.push_str(&format!(
        "Access-Control-Allow-Origin: {}\r\n\r\n",
        cors.unwrap_or("http://127.0.0.1")
    ));
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn handle_transcriptions(req: &Request, app: &AppHandle, cors: Option<&str>, stream: &mut TcpStream) {
    let settings = app.state::<Arc<crate::state::AppState>>().settings.lock().unwrap().clone();

    let content_type = req.header("Content-Type").unwrap_or("");
    let boundary = match boundary_from_content_type(content_type) {
        Ok(v) => v,
        Err(e) => {
            api_error(stream, "400 Bad Request", e, cors);
            return;
        }
    };
    let parts = match parse_multipart(&req.body, &boundary) {
        Ok(v) => v,
        Err(e) => {
            api_error(stream, "400 Bad Request", e, cors);
            return;
        }
    };

    // Explicit refusals: never silently ignore an OpenAI parameter we cannot honour.
    let query = req.query();
    if query.contains("stream=true")
        || field(&parts, "stream").is_some_and(|v| v.eq_ignore_ascii_case("true"))
    {
        api_error(stream, "400 Bad Request", "stream не поддерживается".into(), cors);
        return;
    }
    let include = field(&parts, "include").unwrap_or("");
    if query.contains("include=logprobs")
        || include.to_ascii_lowercase().contains("logprobs")
        || parts
            .iter()
            .any(|p| p.name.to_ascii_lowercase().contains("logprobs"))
    {
        api_error(stream, "400 Bad Request", "include=logprobs не поддерживается".into(), cors);
        return;
    }
    const ALLOWED_PARAMS: &[&str] = &[
        "file", "model", "language", "prompt", "response_format", "temperature",
        "timestamp_granularities[]", "timestamp_granularities", "stream", "include",
    ];
    if let Some(unknown) = parts.iter().find(|p| !ALLOWED_PARAMS.contains(&p.name.as_str())) {
        api_error(
            stream,
            "400 Bad Request",
            format!("неподдерживаемый параметр OpenAI: {}", unknown.name),
            cors,
        );
        return;
    }
    let file = match parts.iter().find(|part| part.name == "file" && part.filename.is_some()) {
        Some(v) => v,
        None => {
            api_error(stream, "400 Bad Request", "нужна часть form-data «file»".into(), cors);
            return;
        }
    };
    let (upload, temp_dir) = match save_upload(file) {
        Ok(v) => v,
        Err(e) => {
            api_error(stream, "400 Bad Request", e, cors);
            return;
        }
    };

    let requested_model = field(&parts, "model").unwrap_or("").trim();
    let model = if requested_model.is_empty() || requested_model == "whisper-1" {
        let active = if settings.api_model.trim().is_empty() {
            settings.transcribe_model.clone()
        } else {
            settings.api_model.trim().to_string()
        };
        if !crate::models::MODELS.contains(&active.as_str()) {
            let _ = std::fs::remove_dir_all(&temp_dir);
            api_error(
                stream,
                "400 Bad Request",
                format!("активная модель «{active}» неизвестна; передайте model вручную"),
                cors,
            );
            return;
        }
        active
    } else if crate::models::MODELS.contains(&requested_model) {
        requested_model.to_string()
    } else {
        let _ = std::fs::remove_dir_all(&temp_dir);
        api_error(
            stream,
            "400 Bad Request",
            format!("неизвестная модель: {requested_model}"),
            cors,
        );
        return;
    };

    let format = field(&parts, "response_format").unwrap_or("json").trim();
    let supported = ["json", "text", "srt", "vtt", "verbose_json", "diarized_json"];
    if !supported.contains(&format) {
        let _ = std::fs::remove_dir_all(&temp_dir);
        api_error(
            stream,
            "400 Bad Request",
            format!("response_format «{format}» не поддерживается; доступны: {}", supported.join(", ")),
            cors,
        );
        return;
    }

    let prompt = field(&parts, "prompt").unwrap_or("");
    if !prompt.is_empty() && !settings.api_use_initial_prompt {
        let _ = std::fs::remove_dir_all(&temp_dir);
        api_error(
            stream,
            "400 Bad Request",
            "prompt запрещён: включите api_use_initial_prompt в настройках".into(),
            cors,
        );
        return;
    }

    let want_words = parts
        .iter()
        .filter(|part| part.name == "timestamp_granularities[]" || part.name == "timestamp_granularities")
        .any(|part| std::str::from_utf8(&part.data).unwrap_or("").trim() == "word");
    let temperature = field(&parts, "temperature").unwrap_or("");
    if !temperature.is_empty() && temperature.parse::<f64>().is_err() {
        let _ = std::fs::remove_dir_all(&temp_dir);
        api_error(stream, "400 Bad Request", "temperature должен быть числом".into(), cors);
        return;
    }
    // Groq returns neither cue timings nor word timings. Fail explicitly
    // instead of returning invented intervals or an empty `words` array.
    if format == "diarized_json" && !prompt.is_empty() {
        let _ = std::fs::remove_dir_all(&temp_dir);
        api_error(
            stream,
            "400 Bad Request",
            "prompt не поддерживается с diarized_json".into(),
            cors,
        );
        return;
    }
    if format == "diarized_json" && want_words {
        let _ = std::fs::remove_dir_all(&temp_dir);
        api_error(
            stream,
            "400 Bad Request",
            "timestamp_granularities[]=word не поддерживается с diarized_json; используйте verbose_json".into(),
            cors,
        );
        return;
    }

    if crate::models::is_groq(&model)
        && (format == "srt"
            || format == "vtt"
            || format == "verbose_json"
            || format == "diarized_json"
            || want_words)
    {
        let _ = std::fs::remove_dir_all(&temp_dir);
        let what = if want_words { "word timestamps" } else { format };
        api_error(
            stream,
            "400 Bad Request",
            format!("Groq не возвращает реальные таймкоды: {what} недоступен"),
            cors,
        );
        return;
    }

    let diarized = format == "diarized_json";
    // `diarized_json` uses the «По голосам» settings (ASR + diarizer), not the
    // single-file transcribe model: otherwise the two picker states diverge.
    let mut command = if diarized {
        json!({
            "cmd": "diarize",
            "input": upload.to_string_lossy(),
            // Real word/turn timings come from the engine even though the HTTP
            // response stays segment-first; SRT is never parsed back.
            "format": "srt",
            "output_dir": temp_dir.to_string_lossy(),
            "output_names": ["upload"],
        })
    } else {
        json!({
            "cmd": "transcribe",
            "input": upload.to_string_lossy(),
            "model": model,
            "format": if format == "srt" || format == "vtt" { format } else { "txt" },
            "output_dir": temp_dir.to_string_lossy(),
            "output_name": "upload",
            "word_timestamps": want_words,
        })
    };
    if let Some(obj) = command.as_object_mut() {
        let language = field(&parts, "language").unwrap_or("");
        if !language.is_empty() {
            obj.insert("language".into(), json!(language));
        }
        if !diarized {
            if !temperature.is_empty() {
                obj.insert("temperature".into(), json!(temperature));
            }
            if !prompt.is_empty() {
                obj.insert("initial_prompt".into(), json!(prompt));
                obj.insert("use_initial_prompt".into(), json!(true));
            }
        }
    }

    let answer = local_api::handle_line(app, &command.to_string());
    let value: Value = match serde_json::from_str(&answer) {
        Ok(v) => v,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&temp_dir);
            api_error(stream, "500 Internal Server Error", format!("ответ API: {e}"), cors);
            return;
        }
    };
    if value.get("ok").and_then(Value::as_bool) != Some(true) {
        let message = value
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("ошибка транскрипции")
            .to_string();
        let _ = std::fs::remove_dir_all(&temp_dir);
        api_error(stream, "400 Bad Request", message, cors);
        return;
    }
    let first = value
        .get("files")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .cloned()
        .unwrap_or(Value::Null);
    let text = first.get("text").and_then(Value::as_str).unwrap_or("").to_string();
    let language = first.get("language").cloned().unwrap_or(Value::Null);
    let duration = first.get("duration").cloned().unwrap_or(Value::Null);

    let (content_type, body) = match format {
        "text" => ("text/plain; charset=utf-8".to_string(), text.into_bytes()),
        "srt" | "vtt" => {
            let output = first
                .get("output_file")
                .and_then(Value::as_str)
                .unwrap_or("");
            let bytes = std::fs::read(output).unwrap_or_else(|_| text.as_bytes().to_vec());
            (
                if format == "vtt" { "text/vtt; charset=utf-8" } else { "application/x-subrip; charset=utf-8" }.to_string(),
                bytes,
            )
        }
        "verbose_json" => {
            let segments = first
                .get("segments")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .enumerate()
                        .map(|(i, item)| {
                            json!({
                                "id": i,
                                "start": item.get("start").cloned().unwrap_or(Value::Null),
                                "end": item.get("end").cloned().unwrap_or(Value::Null),
                                "text": item.get("text").cloned().unwrap_or(json!("")),
                                "speaker": item.get("speaker").cloned().unwrap_or(Value::Null),
                            })
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let mut result = json!({
                "text": text,
                "language": language,
                "duration": duration,
                "segments": segments,
            });
            if want_words {
                result["words"] = first.get("words").cloned().unwrap_or(json!([]));
            }
            ("application/json".to_string(), result.to_string().into_bytes())
        }
        "diarized_json" => match build_diarized_json(&first) {
            Ok(result) => ("application/json".to_string(), result.to_string().into_bytes()),
            Err(e) => {
                let _ = std::fs::remove_dir_all(&temp_dir);
                api_error(stream, "400 Bad Request", e, cors);
                return;
            }
        },
        _ => (
            "application/json".to_string(),
            json!({"text": text}).to_string().into_bytes(),
        ),
    };
    let _ = std::fs::remove_dir_all(&temp_dir);
    write_raw(stream, "200 OK", &content_type, &body, cors);
}

fn handle_client(mut stream: TcpStream, app: AppHandle, _stop: Arc<AtomicBool>) {
    // The listener is nonblocking so accept() can poll. On Windows the accepted
    // socket can inherit that flag; if it did, read_exact() would fail as soon
    // as a multipart body arrived in more than one packet.
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let req = match read_request(&mut stream) {
        Ok(r) => r,
        Err((status, msg)) => {
            state::dbg(&format!("HTTP API: read request failed: {status} {msg}"));
            write_json(&mut stream, status, &json!({"ok":false,"error":msg}).to_string(), None);
            return;
        }
    };
    let cors = match check_origin(&req) {
        Ok(v) => v,
        Err(e) => {
            write_json(&mut stream, "403 Forbidden", &json!({"ok":false,"error":e}).to_string(), None);
            return;
        }
    };

    if req.method == "OPTIONS" {
        write_empty(&mut stream, "204 No Content", cors.as_deref());
        return;
    }
    let route = req.path.split('?').next().unwrap_or("/");
    let is_mcp = route == "/mcp";
    let is_transcriptions = route == "/v1/audio/transcriptions";
    let is_audio = route.starts_with("/v1/audio/");
    // GET/DELETE от старых MCP-клиентов (2025-03-26 … 2025-11-25): в редакции
    // 2026-07-28 отдельного GET-потока и сессий больше нет.
    if is_mcp && (req.method == "GET" || req.method == "DELETE") {
        write_json(
            &mut stream,
            "405 Method Not Allowed",
            &mcp::rpc_error(Value::Null, -32601, "Используйте POST /mcp"),
            cors.as_deref(),
        );
        return;
    }
    if req.method == "GET" && (route == "/health" || route == "/") {
        write_json(
            &mut stream,
            "200 OK",
            &json!({
                "ok": true,
                "service": "OpenTranscribe",
                "transports": ["pipe", "http", "mcp"],
                "pipe": local_api::pipe_name(),
                "endpoints": {
                    "mcp": "POST /mcp",
                    "simple": "POST /api",
                    "openai_audio": "POST /v1/audio/transcriptions",
                    "health": "GET /health"
                },
            })
            .to_string(),
            cors.as_deref(),
        );
        return;
    }
    let supported = (req.method == "POST")
        && (is_mcp || is_audio || route == "/api" || route == "/");
    if !supported {
        write_json(
            &mut stream,
            "404 Not Found",
            &json!({"ok":false,"error":"используйте POST /mcp, POST /api, POST /v1/audio/transcriptions или GET /health"}).to_string(),
            cors.as_deref(),
        );
        return;
    }

    // На случай выключения галочки без вызова set_settings.
    let st = app.state::<Arc<crate::state::AppState>>();
    let settings = st.settings.lock().unwrap().clone();
    if !settings.api_http_enabled {
        if is_audio {
            api_error(&mut stream, "403 Forbidden", "HTTP API выключен в настройках".into(), cors.as_deref());
        } else {
            let body = if is_mcp {
                mcp::rpc_error(Value::Null, -32601, "HTTP API выключен в настройках")
            } else {
                json!({"ok":false,"error":"HTTP API выключен в настройках"}).to_string()
            };
            write_json(&mut stream, "200 OK", &body, cors.as_deref());
        }
        return;
    }
    if let Err(e) = check_token(&req, &settings) {
        if is_audio {
            api_error(&mut stream, "401 Unauthorized", e, cors.as_deref());
        } else {
            let body = if is_mcp {
                mcp::rpc_error(Value::Null, -32001, e)
            } else {
                json!({"ok":false,"error":e}).to_string()
            };
            write_json(&mut stream, "401 Unauthorized", &body, cors.as_deref());
        }
        return;
    }
    if is_audio && !is_transcriptions {
        api_error(
            &mut stream,
            "400 Bad Request",
            format!("endpoint {} не поддерживается; используйте /v1/audio/transcriptions", route),
            cors.as_deref(),
        );
        return;
    }

    if is_transcriptions {
        handle_transcriptions(&req, &app, cors.as_deref(), &mut stream);
    } else if is_mcp {
        handle_mcp(&req, &app, cors.as_deref(), &mut stream);
    } else {
        // Старый простой режим для скриптов: {"cmd":"status"} → тот же
        // dispatcher. Оставлен добавлением, стандартный путь — POST /mcp.
        let answer = local_api::handle_line(&app, req.body_text().trim());
        write_json(&mut stream, "200 OK", &answer, cors.as_deref());
    }
}

fn headers(status: &str, len: usize, cors: Option<&str>) -> String {
    let mut h = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {len}\r\nConnection: close\r\nVary: Origin\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type, Accept, Authorization, X-OpenTranscribe-Token, MCP-Protocol-Version, Mcp-Method, Mcp-Name\r\n"
    );
    if let Some(origin) = cors {
        h.push_str(&format!("Access-Control-Allow-Origin: {origin}\r\n"));
    } else {
        h.push_str("Access-Control-Allow-Origin: http://127.0.0.1\r\n");
    }
    h.push_str("\r\n");
    h
}

fn write_json(stream: &mut TcpStream, status: &str, body: &str, cors: Option<&str>) {
    let head = headers(status, body.as_bytes().len(), cors);
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let _ = stream.flush();
}

fn write_empty(stream: &mut TcpStream, status: &str, cors: Option<&str>) {
    let head = headers(status, 0, cors);
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(host: &str, origin: &str) -> Request {
        let mut headers = vec![("Host".into(), host.into())];
        if !origin.is_empty() {
            headers.push(("Origin".into(), origin.into()));
        }
        Request {
            method: "POST".into(),
            path: "/api".into(),
            headers,
            body: Vec::new(),
        }
    }

    #[test]
    fn loopback_only() {
        assert!(check_origin(&req("127.0.0.1:8765", "")).unwrap().is_none());
        assert_eq!(
            check_origin(&req("localhost:8765", "http://localhost:4321"))
                .unwrap()
                .as_deref(),
            Some("http://localhost:4321")
        );
        assert!(check_origin(&req("evil.example", "")).is_err());
        assert!(check_origin(&req("127.0.0.1:8765", "https://evil.example")).is_err());
    }

    #[test]
    fn http_is_off_by_default_and_token_is_optional() {
        let s = Settings::default();
        assert!(!s.api_http_enabled);
        assert!(s.api_http_token.is_empty());
        assert!(check_token(&req("127.0.0.1:8765", ""), &s).is_ok());
    }

    #[test]
    fn mcp_name_header_supports_base64_sentinel() {
        assert_eq!(
            decode_mcp_header("=?base64?dHJhbnNjcmliZQ==?=").as_deref(),
            Some("transcribe")
        );
        assert_eq!(decode_mcp_header("status").as_deref(), Some("status"));
        assert_eq!(decode_mcp_header("=?base64?!!!?="), None);
    }

    #[test]
    fn token_is_required_when_set() {
        let mut s = Settings::default();
        s.api_http_token = "secret".into();
        assert!(check_token(&req("127.0.0.1:8765", ""), &s).is_err());

        let mut r = req("127.0.0.1:8765", "");
        r.headers.push(("Authorization".into(), "Bearer secret".into()));
        assert!(check_token(&r, &s).is_ok());

        let mut r = req("127.0.0.1:8765", "");
        r.headers.push(("X-OpenTranscribe-Token".into(), "wrong".into()));
        assert!(check_token(&r, &s).is_err());
    }

    #[test]
    fn multipart_boundary_and_parts() {
        assert_eq!(
            boundary_from_content_type("multipart/form-data; boundary=\"abc123\"").unwrap(),
            "abc123"
        );
        assert!(boundary_from_content_type("application/json").is_err());
    }

    #[test]
    fn multipart_keeps_binary_data_intact() {
        let mut body = Vec::new();
        body.extend_from_slice(b"--X\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nwhisper-1\r\n");
        body.extend_from_slice(b"--X\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.wav\"\r\nContent-Type: audio/wav\r\n\r\n");
        body.extend_from_slice(&[0u8, 1, b'R', b'I', b'F', b'F', 2, 0xff]);
        body.extend_from_slice(b"\r\n--X--\r\n");
        let parts = parse_multipart(&body, "X").unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(field(&parts, "model"), Some("whisper-1"));
        let file = parts.iter().find(|p| p.name == "file").unwrap();
        assert_eq!(file.filename.as_deref(), Some("a.wav"));
        assert_eq!(file.data, vec![0u8, 1, b'R', b'I', b'F', b'F', 2, 0xff]);
    }

    #[test]
    fn diarized_speaker_labels_are_letters() {
        assert_eq!(speaker_letter(0), "A");
        assert_eq!(speaker_letter(25), "Z");
        assert_eq!(speaker_letter(26), "AA");
    }

    #[test]
    fn diarized_json_is_segment_first_without_words() {
        let first = json!({
            "segments": [
                {"start": 0.0, "end": 1.5, "text": "Привет,", "speaker": "0"},
                {"start": 1.5, "end": 3.25, "text": "как дела?", "speaker": "1"},
                {"start": 3.3, "end": 4.0, "text": "Нормально.", "speaker": "0"}
            ]
        });
        let body = build_diarized_json(&first).unwrap();
        assert_eq!(body["task"], "transcribe");
        assert_eq!(body["duration"], 4.0);
        assert_eq!(body["text"], "Привет,\nкак дела?\nНормально.");
        assert!(body.get("words").is_none());
        let segments = body["segments"].as_array().unwrap();
        assert_eq!(segments.len(), 3);
        assert_eq!(segments[0]["id"], "seg_001");
        assert_eq!(segments[0]["type"], "transcript.text.segment");
        assert_eq!(segments[0]["speaker"], "A");
        assert_eq!(segments[1]["speaker"], "B");
        assert_eq!(segments[2]["speaker"], "A");
        assert_eq!(segments[2]["end"], 4.0);
    }

    #[test]
    fn diarized_json_rejects_segments_without_speaker() {
        let first = json!({
            "segments": [{"start": 0.0, "end": 1.0, "text": "Привет", "speaker": null}]
        });
        assert!(build_diarized_json(&first).is_err());
        let empty = json!({"segments": []});
        assert!(build_diarized_json(&empty).is_err());
    }
}
