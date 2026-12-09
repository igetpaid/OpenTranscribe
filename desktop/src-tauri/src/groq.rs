//! Online transcription via the Groq API (whisper-large-v3-turbo in the cloud).
//!
//! Used by mic dictation and history retry (small local wav files are sent
//! directly). File transcription uses engine/transcribe_groq.py instead, which
//! handles video->audio->mp3 conversion and outputs the same JSON-line events.

use serde_json::{json, Value};

const GROQ_ENDPOINT: &str = "https://api.groq.com/openai/v1/audio/transcriptions";
const MODELS_ENDPOINT: &str = "https://api.groq.com/openai/v1/models";
/// Groq speech models selectable in the Online-service settings.
pub const GROQ_MODELS: &[&str] = &["whisper-large-v3-turbo", "whisper-large-v3"];
const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Safari/537.36";

struct ApiError {
    code: u16,
    message: String,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

/// Explain a single HTTP status code in user-friendly Russian (output is shown
/// in the app UI / history).
fn explain_status(code: u16) -> String {
    match code {
        401 => "Неверный API-ключ (401). Проверьте ключ: Настройки → Groq.".to_string(),
        403 => "403 Forbidden — похоже, сервис недоступен в вашей стране. Попробуйте включить VPN.".to_string(),
        429 => "Исчерпан лимит Groq (429): примерно 8 часов аудио в сутки. Подождите или используйте локальную модель.".to_string(),
        413 => "Файл слишком большой (413). Groq принимает максимум 25 МБ. Разбейте файл на части.".to_string(),
        code => format!("Groq вернул ошибку {code}."),
    }
}

fn build_multipart(
    file_path: &str,
    model: &str,
    language: Option<&str>,
    prompt: Option<&str>,
    temperature: Option<f64>,
) -> Result<(String, Vec<u8>), String> {
    let audio = std::fs::read(file_path).map_err(|e| format!("не удалось прочитать аудио: {e}"))?;
    let boundary = format!(
        "----OpenTranscribe{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );

    let mut body: Vec<u8> = Vec::new();
    let mut field = |name: &str, value: &str| {
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
                .as_bytes(),
        );
    };
    field("model", model);
    field("response_format", "json");
    if let Some(lang) = language {
        if !lang.trim().is_empty() {
            field("language", lang);
        }
    }
    if let Some(p) = prompt {
        if !p.trim().is_empty() {
            field("prompt", p);
        }
    }
    if let Some(temp) = temperature {
        field("temperature", &format!("{temp}"));
    }
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(&audio);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    Ok((boundary, body))
}

/// Send a wav file to Groq and parse the text result.
/// Returns JSON shaped like the engine "transcribe" response:
/// `{ "event": "ok", "text": ..., "language": ..., "process_ms": ... }`
pub fn transcribe_wav(
    wav_path: &str,
    api_key: &str,
    model: &str,
    language: Option<&str>,
    prompt: Option<&str>,
    temperature: Option<f64>,
) -> Result<Value, String> {
    let (boundary, body) = build_multipart(wav_path, model, language, prompt, temperature)?;
    let t0 = std::time::Instant::now();

    let req = ureq::post(GROQ_ENDPOINT)
        .timeout(std::time::Duration::from_secs(600))
        .set("Authorization", &format!("Bearer {api_key}"))
        .set("Content-Type", &format!("multipart/form-data; boundary={boundary}"))
        .set("User-Agent", BROWSER_UA);

    let result = match req.send_bytes(&body) {
        Ok(resp) => resp,
        Err(ureq::Error::Status(code, resp)) => {
            let message = resp
                .into_string()
                .unwrap_or_default()
                .chars()
                .take(300)
                .collect::<String>();
            let err = ApiError {
                code,
                message: explain_status(code) + &format!(" (детали: {message})"),
            };
            return Err(err.to_string());
        }
        Err(ureq::Error::Transport(t)) => {
            return Err(format!(
                "НЕТ СОЕДИНЕНИЯ с api.groq.com: {t}. \
                 Доступ к сервису может быть заблокирован в вашей стране — попробуйте включить VPN."
            ));
        }
    };

    let text = result.into_string().map_err(|e| format!("ответ Groq не прочитался: {e}"))?;
    let data: Value = serde_json::from_str(&text).map_err(|_| format!("ответ Groq в неожиданном формате: {text}"))?;
    let recognized = data.get("text").and_then(Value::as_str).unwrap_or("").to_string();

    let lang = language.map(|s| s.to_string());
    Ok(json!({
        "event": "ok",
        "text": recognized,
        "language": lang,
        "process_ms": t0.elapsed().as_millis() as u64,
    }))
}

/// Check whether the Groq service is reachable from this network — no API key
/// needed. Returns a user-facing status for the Online-service settings tab:
/// `{ ok: bool, code: int, message: str }`.
pub fn test_service() -> Value {
    let t0 = std::time::Instant::now();
    let alive = || format!(" ~{} мс", t0.elapsed().as_millis());

    match ureq::get(MODELS_ENDPOINT)
        .timeout(std::time::Duration::from_secs(20))
        .set("User-Agent", BROWSER_UA)
        .call()
    {
        Ok(_) => json!({
            "ok": true,
            "code": 200,
            "message": format!("Сервис Groq доступен.{}", alive()),
        }),
        Err(ureq::Error::Status(code, _resp)) => match code {
            // 401 means the request reached Groq itself — the service is
            // reachable, only a key is missing (expected without one).
            401 => json!({
                "ok": true,
                "code": 401,
                "message": format!("Сервис Groq доступен. Ключ не проверялся (запрос без ключа).{}", alive()),
            }),
            // Cloudflare / geo block: the whole API is unreachable from this country.
            403 => json!({
                "ok": false,
                "code": 403,
                "message": format!("403 Forbidden — сервис Groq недоступен в вашей стране или блокируется. Попробуйте включить VPN.{}", alive()),
            }),
            code => json!({
                "ok": false,
                "code": code,
                "message": format!("Сервис Groq вернул ответ {code}.{}", alive()),
            }),
        },
        Err(ureq::Error::Transport(t)) => json!({
            "ok": false,
            "code": 0,
            "message": format!("Нет соединения с api.groq.com: {t}. Проверьте интернет или включите VPN.{}", alive()),
        }),
    }
}