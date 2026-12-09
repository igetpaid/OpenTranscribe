//! MCP (Model Context Protocol) поверх уже существующего локального API.
//!
//! Отдельный процесс `OpenTranscribe-mcp.exe` говорит по stdio (JSON-RPC 2.0, одна
//! строка на сообщение) и пересылает каждый `tools/call` в именованный канал
//! работающего Open Transcribe. Свой движок здесь не поднимается — модель не грузится
//! второй раз и VRAM не расходуется.
//!
//! Поддерживаются оба handshake-варианта:
//!   - классический `initialize` → `notifications/initialized`;
//!   - новый `server/discover` (протокол 2026-07-28 и старше).

use crate::local_api;
use serde_json::{json, Map, Value};
use std::io::{BufRead, Write};

const PROTOCOL_VERSION: &str = "2026-07-28";
const SUPPORTED_VERSIONS: &[&str] = &[
    "2026-07-28",
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
];
const SERVER_NAME: &str = "OpenTranscribe";
const SERVER_VERSION: &str = "1.0.0";
const INSTRUCTIONS: &str = "Open Transcribe transcribes audio with the models already loaded in the running desktop app. Call status/options first; pass absolute file paths or folders to transcribe/diarize. The app must be running with its local API enabled.";

/// Точка входа бинарника `OpenTranscribe-mcp.exe`.
pub fn run_stdio() {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(v) => v,
            Err(e) => {
                eprintln!("OpenTranscribe-mcp: stdin: {e}");
                break;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(answer) = dispatch(&line) {
            if writeln!(out, "{answer}").is_err() || out.flush().is_err() {
                break;
            }
        }
    }
}

/// Один JSON-RPC запрос. `None` означает notification — ответ не требуется.
/// Используется и stdio-мостом, и Streamable HTTP (`/mcp`).
pub(crate) fn dispatch(line: &str) -> Option<String> {
    let req: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            return Some(rpc_error(
                Value::Null,
                -32700,
                format!("Parse error: {e}"),
            ))
        }
    };
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let method = req
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    // Спека 2026-07-28: версия объявляется на каждом запросе; неподдержанная
    // версия — UnsupportedProtocolVersionError (-32022) со списком наших версий.
    // Это относится и к server/discover: клиент всё равно получит список
    // поддерживаемых версий в `data.supported` и сможет повторить запрос.
    if let Some(version) = requested_version(&req) {
        if !SUPPORTED_VERSIONS.contains(&version) {
            return Some(unsupported_version(id, version));
        }
    }

    let result = match method.as_str() {
        // Notifications — ответ строго не шлём (иначе клиент сломается).
        "notifications/initialized" | "notifications/cancelled" | "notifications/progress" => {
            return None
        }
        "initialize" => Ok(initialize_result(&req)),
        "server/discover" => Ok(discover_result()),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(tools_list_result()),
        "tools/call" => tools_call(&req),
        other => Err((-32601, format!("Method not found: {other}"))),
    };

    match result {
        Ok(v) => Some(json!({ "jsonrpc": "2.0", "id": id, "result": with_common(v) }).to_string()),
        Err((code, msg)) => Some(rpc_error(id, code, msg)),
    }
}

/// Каждый result обязан нести `resultType: "complete"` (2026-07-28), а сервер
/// SHOULD идентифицировать себя в `_meta` каждого результата. Одно место на все
/// методы — чтобы не забыть ни в одном.
fn with_common(value: Value) -> Value {
    let mut value = value;
    if let Value::Object(map) = &mut value {
        map.entry("resultType").or_insert_with(|| json!("complete"));
        let meta = map.entry("_meta").or_insert_with(|| json!({}));
        if let Value::Object(meta) = meta {
            meta.entry("io.modelcontextprotocol/serverInfo")
                .or_insert_with(server_info);
        }
    }
    value
}

pub(crate) fn supported_versions() -> &'static [&'static str] {
    SUPPORTED_VERSIONS
}

pub(crate) fn unsupported_version(id: Value, requested: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": -32022,
            "message": "Unsupported protocol version",
            "data": { "supported": SUPPORTED_VERSIONS, "requested": requested },
        },
    })
    .to_string()
}

pub(crate) fn rpc_error(id: Value, code: i64, message: impl Into<String>) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message.into() },
    })
    .to_string()
}

fn capabilities() -> Value {
    json!({ "tools": { "listChanged": false } })
}

fn server_info() -> Value {
    json!({ "name": SERVER_NAME, "version": SERVER_VERSION })
}

fn requested_version(req: &Value) -> Option<&str> {
    let meta_key = "io.modelcontextprotocol/protocolVersion";
    req.get("params")
        .and_then(|p| p.get("protocolVersion"))
        .and_then(Value::as_str)
        .or_else(|| {
            req.get("params")
                .and_then(|p| p.get("_meta"))
                .and_then(|m| m.get(meta_key))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            req.get("_meta")
                .and_then(|m| m.get(meta_key))
                .and_then(Value::as_str)
        })
}

fn initialize_result(req: &Value) -> Value {
    let version = requested_version(req)
        .filter(|v| SUPPORTED_VERSIONS.contains(v))
        .unwrap_or(PROTOCOL_VERSION);
    json!({
        "protocolVersion": version,
        "capabilities": capabilities(),
        "serverInfo": server_info(),
        "instructions": INSTRUCTIONS,
    })
}

fn discover_result() -> Value {
    json!({
        "resultType": "complete",
        "supportedVersions": SUPPORTED_VERSIONS,
        "capabilities": capabilities(),
        "_meta": { "io.modelcontextprotocol/serverInfo": server_info() },
        "instructions": INSTRUCTIONS,
        "ttlMs": 3_600_000,
        "cacheScope": "public",
    })
}

/// Список инструментов кэшируется клиентом (SEP-2549), поэтому отдаём TTL.
fn tools_list_result() -> Value {
    json!({
        "tools": tools(),
        "ttlMs": 3_600_000,
        "cacheScope": "public",
    })
}

/// Вызов инструмента = тот же JSON-запрос, что и в pipe/HTTP: `cmd` = имя
/// инструмента, остальное — его аргументы.
fn tools_call(req: &Value) -> Result<Value, (i64, String)> {
    let params = req.get("params");
    let name = params
        .and_then(|p| p.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if !tools().iter().any(|t| t["name"].as_str() == Some(name)) {
        return Err((-32602, format!("Unknown tool: {name}")));
    }
    let mut body = params
        .and_then(|p| p.get("arguments"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_else(Map::new);
    body.insert("cmd".into(), json!(name));
    let line = serde_json::to_string(&Value::Object(body))
        .map_err(|e| (-32602, format!("bad arguments: {e}")))?;

    let answer = match local_api::call(&line) {
        Ok(v) => v,
        Err(e) => {
            return Ok(json!({
                "content": [{ "type": "text", "text": e }],
                "isError": true,
            }))
        }
    };
    let parsed = serde_json::from_str::<Value>(&answer).ok();
    let is_error = parsed
        .as_ref()
        .map(|v| v.get("ok") == Some(&Value::Bool(false)))
        .unwrap_or(true);
    // Структурированный результат отдельно от текста: клиенты и LLM могут
    // разбирать поля напрямую, текст оставляем для обратной совместимости.
    let mut result = json!({
        "content": [{ "type": "text", "text": answer }],
        "isError": is_error,
    });
    if let Some(v) = parsed {
        if let Value::Object(map) = &mut result {
            map.insert("structuredContent".into(), v);
        }
    }
    Ok(result)
}

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    // Спека рекомендует для инструментов без параметров
    // { "type": "object", "additionalProperties": false }.
    let schema = if properties.as_object().map(|m| m.is_empty()).unwrap_or(true) {
        json!({ "type": "object", "additionalProperties": false })
    } else if required.is_empty() {
        json!({ "type": "object", "properties": properties })
    } else {
        json!({
            "type": "object",
            "properties": properties,
            "required": required,
        })
    };
    json!({
        "name": name,
        "description": description,
        "inputSchema": schema,
    })
}

fn s() -> Value {
    json!({ "type": "string" })
}
fn b() -> Value {
    json!({ "type": "boolean" })
}
fn n() -> Value {
    json!({ "type": "number" })
}
fn arr() -> Value {
    json!({ "type": "array", "items": { "type": "string" } })
}

fn tools() -> Vec<Value> {
    vec![
        tool("status", "Engine, GPU, Live and API status. Call this first.", json!({}), &[]),
        tool("options", "Available models, languages and ASR engines from the running app.", json!({}), &[]),
        tool("modules", "List downloadable modules (models and runtime) with SHA-256 and paths.", json!({}), &[]),
        tool("module_download", "Download and verify a module by id. Explicit error on hash mismatch.", json!({ "id": s() }), &["id"]),
        tool("module_verify", "Verify SHA-256 of an installed module by id.", json!({ "id": s() }), &["id"]),
        tool("module_remove", "Remove an installed module by id (no confirmation dialog).", json!({ "id": s() }), &["id"]),
        tool(
            "transcribe",
            "Transcribe audio/video files into text. 'input' or an item of 'files' may be a folder; set recursive=true for nested folders. Results are written next to the sources unless output_dir is given.",
            json!({
                "input": s(), "files": arr(), "recursive": b(),
                "model": s(), "language": s(), "format": s(),
                "translate": b(), "translate_to": s(),
                "output_dir": s(), "output_name": s(),
                "name_prefix": s(), "name_suffix": s(),
                "merge": b(), "merged_name": s(),
                "keep_original": b(), "keep_temp_wav": b(),
                "use_hotwords": b(), "use_initial_prompt": b(),
                "hotwords": arr(), "initial_prompt": s(),
                "device": s(), "compute_type": s(), "temperature": s(),
                "condition_on_previous_text": b(), "suppress_silence_hallucinations": b(),
                "repetition_penalty": n(), "vad_enabled": b(), "vad_min_silence_ms": n(),
            }),
            &[],
        ),
        tool(
            "diarize",
            "Speaker diarization: who said what. Uses GigaAM by default. Folders are accepted like in transcribe.",
            json!({
                "input": s(), "files": arr(), "recursive": b(),
                "asr_model": s(), "voice_model": s(), "model": s(),
                "language": s(), "format": s(),
                "translate": b(), "translate_to": s(),
                "speaker_names": arr(), "output_dir": s(),
                "name_prefix": s(), "name_suffix": s(), "keep_original": b(),
            }),
            &[],
        ),
        tool(
            "translate",
            "Translate arbitrary text with the app's translation backend.",
            json!({ "text": s(), "target_lang": s(), "source_lang": s() }),
            &["text", "target_lang"],
        ),
        tool(
            "live_start",
            "Start live transcription from microphone/system audio in the running app.",
            json!({
                "engine": s(), "model": s(), "mic": s(), "language": s(),
                "neo_model": s(), "pause_sec": n(), "paragraph": b(),
                "keep_dictation": b(),
            }),
            &[],
        ),
        tool(
            "live_status",
            "Poll current live transcript. Returns text produced since the previous poll.",
            json!({
                "language": s(), "translate": b(), "translate_to": s(),
                "with_time": b(), "format": s(), "pause_sec": n(), "paragraph": b(),
            }),
            &[],
        ),
        tool("live_stop", "Stop live transcription.", json!({}), &[]),
        tool("live_clear", "Clear accumulated live text.", json!({}), &[]),
        tool(
            "live_save",
            "Save the current live transcript to a file.",
            json!({
                "format": s(), "path": s(), "output_dir": s(),
                "with_time": b(), "translate": b(), "translate_to": s(), "language": s(),
            }),
            &[],
        ),
        tool("cancel", "Cancel file transcription.", json!({}), &[]),
        tool(
            "cancel_diarize",
            "Cancel diarization: all jobs when 'file' is omitted, otherwise one file.",
            json!({ "file": s() }),
            &[],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialize_and_discover() {
        let init = dispatch(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
        )
        .unwrap();
        let v: Value = serde_json::from_str(&init).unwrap();
        assert_eq!(v["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(v["result"]["serverInfo"]["name"], "OpenTranscribe");

        let disc = dispatch(r#"{"jsonrpc":"2.0","id":2,"method":"server/discover","params":{}}"#)
            .unwrap();
        let v: Value = serde_json::from_str(&disc).unwrap();
        assert_eq!(v["result"]["resultType"], "complete");
    }

    #[test]
    fn notifications_have_no_answer() {
        assert!(dispatch(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
    }

    #[test]
    fn tool_list_is_complete() {
        let list = tools();
        assert_eq!(list.len(), 16);
        assert!(list.iter().all(|t| t["inputSchema"]["type"] == "object"));
        let response = dispatch(r#"{"jsonrpc":"2.0","id":7,"method":"tools/list","params":{}}"#)
            .unwrap();
        let v: Value = serde_json::from_str(&response).unwrap();
        assert_eq!(v["result"]["resultType"], "complete");
        assert_eq!(v["result"]["ttlMs"], 3_600_000);
        assert_eq!(
            v["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
            "OpenTranscribe"
        );
    }

    #[test]
    fn unknown_version_is_rejected() {
        let r = dispatch(
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"1900-01-01"}}}"#,
        )
        .unwrap();
        let v: Value = serde_json::from_str(&r).unwrap();
        assert_eq!(v["error"]["code"], -32022);
        assert_eq!(v["error"]["data"]["requested"], "1900-01-01");
        assert!(v["error"]["data"]["supported"].as_array().unwrap().len() >= 1);
    }

    #[test]
    fn discover_rejects_unknown_version() {
        let r = dispatch(
            r#"{"jsonrpc":"2.0","id":4,"method":"server/discover","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"1900-01-01"}}}"#,
        )
        .unwrap();
        let v: Value = serde_json::from_str(&r).unwrap();
        assert_eq!(v["error"]["code"], -32022);
        assert!(v["error"]["data"]["supported"]
            .as_array()
            .unwrap()
            .contains(&json!("2026-07-28")));
    }

    #[test]
    fn every_result_has_result_type() {
        for method in ["ping", "initialize"] {
            let r = dispatch(&format!(
                r#"{{"jsonrpc":"2.0","id":1,"method":"{method}","params":{{}}}}"#
            ))
            .unwrap();
            let v: Value = serde_json::from_str(&r).unwrap();
            assert_eq!(v["result"]["resultType"], "complete", "method {method}");
        }
    }
}
