// Model registry: friendly names -> faster-whisper HF ids.
// Order = by descending power (online first, then local): the pickers show
// models in exactly this order everywhere.
pub const MODELS: &[&str] = &[
    "groq-large-v3-turbo",
    "groq-large-v3",
    "gigaam-v3",
    "large-v3-turbo",
    "large-v3",
    "medium",
    "small",
    "base",
    "tiny",
];

// ----------------------------------------------------------------------------
// Online (Groq) models. These are real entries in the model picker, each maps
// to a Groq cloud model id. The old single "groq(online)" id is kept as legacy
// so existing settings/history keep working (it maps to the turbo model).
// ----------------------------------------------------------------------------
pub const GROQ_TURBO_MODEL: &str = "groq-large-v3-turbo";
pub const GROQ_V3_MODEL: &str = "groq-large-v3";
pub const GROQ_MODEL: &str = "groq(online)"; // legacy alias

/// GigaAM-v3 Q8 GGUF — local ASR via transcribe.cpp (not faster-whisper).
pub const GIGAAM_V3_MODEL: &str = "gigaam-v3";

pub fn is_groq(model: &str) -> bool {
    model == GROQ_TURBO_MODEL || model == GROQ_V3_MODEL || model == GROQ_MODEL
}

pub fn is_gigaam(model: &str) -> bool {
    model == GIGAAM_V3_MODEL
}

/// Map an Open Transcribe model id to the Groq API model name (None for local models).
pub fn groq_api_model(model: &str) -> Option<&'static str> {
    match model {
        GROQ_TURBO_MODEL | GROQ_MODEL => Some("whisper-large-v3-turbo"),
        GROQ_V3_MODEL => Some("whisper-large-v3"),
        _ => None,
    }
}

pub fn hf_id(name: &str) -> String {
    if is_groq(name) {
        return name.to_string();
    }
    match name {
        "tiny" => "Systran/faster-whisper-tiny",
        "base" => "Systran/faster-whisper-base",
        "small" => "Systran/faster-whisper-small",
        "medium" => "Systran/faster-whisper-medium",
        "large-v3" => "Systran/faster-whisper-large-v3",
        "large-v3-turbo" => "deepdml/faster-whisper-large-v3-turbo-ct2",
        other => other,
    }
    .to_string()
}

/// Prefer a local copy under the storage dir; fall back to the HF id.
pub fn resolve_model_path(name: &str, storage_dir: Option<&str>) -> String {
    if is_groq(name) {
        // No local model exists for the online service — the id is a marker only.
        return name.to_string();
    }
    if let Some(dir) = storage_dir {
        let cand = std::path::Path::new(dir).join(name);
        if cand.join("model.bin").exists() || cand.join("config.json").exists() {
            return cand.to_string_lossy().to_string();
        }
    }
    hf_id(name)
}