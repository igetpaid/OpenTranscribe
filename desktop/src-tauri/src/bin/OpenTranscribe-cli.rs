// Tiny CLI bridge to the already running Open Transcribe GUI.
//
// No model is loaded here: every call goes through the same named pipe as the
// MCP bridge. If the GUI is not running, the error says so explicitly.
#![cfg_attr(not(debug_assertions), windows_subsystem = "console")]

use serde_json::{json, Map, Value};
use std::process::ExitCode;

const NUMERIC_KEYS: &[&str] = &[
    "temperature",
    "repetition_penalty",
    "no_speech_threshold",
    "log_prob_threshold",
    "compression_ratio_threshold",
    "vad_min_silence_ms",
    "hotword_limit",
    "hotword_weight",
    "groq_temperature",
    "duration",
];

fn usage() {
    println!(
        "Open Transcribe CLI — bridge to the running OpenTranscribe.exe (no second model load)\n\
         \n\
         Usage:\n\
           OpenTranscribe-cli.exe <command> [key=value ...] [file ...]\n\
           OpenTranscribe-cli.exe <command> --json '{{\"cmd\":\"...\",\"files\":[...]}}'\n\
         \n\
         Commands: status, options, modules, transcribe, diarize, translate,\n\
                   live_start, live_status, live_stop, live_clear, live_save,\n\
                   cancel, cancel_diarize, module_download, module_verify,\n\
                   module_remove\n\
         \n\
         Examples:\n\
           OpenTranscribe-cli.exe status\n\
           OpenTranscribe-cli.exe options\n\
           OpenTranscribe-cli.exe transcribe C:\\audio\\talk.mp3 format=srt language=ru\n\
           OpenTranscribe-cli.exe diarize C:\\audio\\call.mp3 --json '{{\"cmd\":\"diarize\",\"num_speakers\":2}}'\n\
         \n\
         Output is the JSON answer of the local API. Exit 1 means `ok:false`."
    );
}

fn value_from(key: &str, raw: &str) -> Value {
    match raw {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        _ if NUMERIC_KEYS.contains(&key) => raw
            .parse::<f64>()
            .map(Value::from)
            .unwrap_or_else(|_| Value::String(raw.to_string())),
        _ => Value::String(raw.to_string()),
    }
}

fn build_request(args: &[String]) -> Result<Value, String> {
    let command = args
        .first()
        .ok_or_else(|| "команда не указана; см. --help".to_string())?
        .clone();
    let mut map = Map::new();
    map.insert("cmd".into(), json!(command));
    let mut bare = Vec::new();
    let mut i = 1usize;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--json" {
            i += 1;
            let raw = args
                .get(i)
                .ok_or_else(|| "--json требует JSON-объект".to_string())?;
            let parsed: Value = serde_json::from_str(raw)
                .map_err(|e| format!("неверный JSON после --json: {e}"))?;
            let obj = parsed
                .as_object()
                .ok_or_else(|| "--json требует объект, не массив".to_string())?;
            for (key, value) in obj {
                map.insert(key.clone(), value.clone());
            }
        } else if let Some((key, raw)) = arg.split_once('=') {
            if key.is_empty() {
                return Err("пустой ключ в аргументе".into());
            }
            map.insert(key.to_string(), value_from(key, raw));
        } else {
            bare.push(arg.clone());
        }
        i += 1;
    }
    if !bare.is_empty() {
        match command.as_str() {
            "transcribe" => {
                map.insert("input".into(), json!(bare[0]));
                if bare.len() > 1 {
                    map.insert("files".into(), json!(bare));
                }
            }
            "diarize" => {
                map.insert("files".into(), json!(bare));
            }
            other => {
                return Err(format!(
                    "позиционные аргументы не поддерживаются для `{other}`; используйте key=value"
                ));
            }
        }
    }
    Ok(Value::Object(map))
}

fn run() -> Result<bool, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        usage();
        return Ok(true);
    }
    let request = build_request(&args)?;
    let answer = open_transcribe_lib::local_api::call(&request.to_string())?;
    let parsed: Value = serde_json::from_str(&answer)
        .map_err(|e| format!("API вернул не JSON: {e}; ответ: {answer}"))?;
    println!("{answer}");
    let ok = parsed.get("ok").and_then(Value::as_bool).unwrap_or(true);
    if !ok {
        let message = parsed
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("неизвестная ошибка API");
        eprintln!("OpenTranscribe: {message}");
    }
    Ok(ok)
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("OpenTranscribe: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positional_file_becomes_input() {
        let args = vec![
            "transcribe".into(),
            "C:\\a.wav".into(),
            "format=srt".into(),
        ];
        let req = build_request(&args).unwrap();
        assert_eq!(req["cmd"], "transcribe");
        assert_eq!(req["input"], "C:\\a.wav");
        assert_eq!(req["format"], "srt");
    }

    #[test]
    fn booleans_and_numbers_are_typed() {
        let args = vec![
            "diarize".into(),
            "a.wav".into(),
            "b.wav".into(),
            "vad_enabled=true".into(),
            "temperature=0.0".into(),
        ];
        let req = build_request(&args).unwrap();
        assert_eq!(req["files"][0], "a.wav");
        assert_eq!(req["files"][1], "b.wav");
        assert_eq!(req["vad_enabled"], true);
        assert_eq!(req["temperature"], 0.0);
    }

    #[test]
    fn json_override_is_merged() {
        let args = vec![
            "diarize".into(),
            "a.wav".into(),
            "--json".into(),
            "{\"cmd\":\"diarize\",\"num_speakers\":2}".into(),
        ];
        let req = build_request(&args).unwrap();
        assert_eq!(req["files"][0], "a.wav");
        assert_eq!(req["num_speakers"], 2);
    }
}
