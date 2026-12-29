use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

/// fast-whisper `temperature` accepts a float or a comma-separated list of
/// floats (a "fallback ladder"). We store it as a string so old numeric values
/// keep deserializing: "0.0" or "0.0, 0.2, 0.4, ...".
fn de_temperature<'de, D>(d: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = serde_json::Value::deserialize(d)?;
    match v {
        serde_json::Value::Number(n) => Ok(n.to_string()),
        serde_json::Value::String(s) => Ok(s),
        _ => Ok("0.0".to_string()),
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    /// "system" | "ru" | "en"
    pub language: String,
    /// Interface language of the app: "system" (follow OS) | "ru" | "en".
    pub ui_language: String,
    /// "dark" | "light" | "system"
    pub theme: String,
    /// model name as shown in the registry (tiny, base, small, medium, large-v3, large-v3-turbo)
    pub model: String,
    /// model storage mode: "default" | "program" | "custom"
    pub model_storage: String,
    /// custom model storage directory (used only when model_storage == "custom")
    pub model_storage_dir: Option<String>,
    /// "auto" | "cuda" | "cpu"
    pub device: String,
    /// "auto" | "float16" | "float32" | "int8"
    pub compute_type: String,
    /// hotkey strings, e.g. "F8", "F9", "Control+Shift+K"
    pub hold_key: String,
    pub toggle_key: String,
    /// hotkey for translate mode (hold); empty = disabled
    pub translate_hold_key: String,
    /// hotkey for translate mode (toggle); empty = disabled
    pub translate_toggle_key: String,
    /// target language code for translations, e.g. "en", "de", "fr" (ISO-639-1)
    pub translate_to: String,
    /// "clipboard" | "direct"
    pub input_method: String,
    /// microphone device name; empty means system default
    pub microphone: String,
    /// Daily-use app: autostart is on unless the user explicitly disables it.
    #[serde(default = "default_true")]
    pub auto_start: bool,
    /// When auto_start is on, launch the autostart shortcut with `--tray`
    /// (the app starts hidden in the system tray instead of showing a window).
    pub auto_start_tray: bool,
    pub show_overlay: bool,
    /// Where to show the overlay window: "follow_cursor" (moves to the monitor
    /// under the mouse during the whole recording) or "fixed_on_start"
    /// (positioned once on the monitor active when recording starts).
    pub overlay_position: String,
    /// Overlay background: color (hex) and opacity (0..=100; 82 = current
    /// look). Applied to the dark card behind the live text.
    #[serde(default = "default_overlay_bg_color")]
    pub overlay_bg_color: String,
    #[serde(default = "default_overlay_bg_opacity")]
    pub overlay_bg_opacity: u32,
    pub ducking: bool,
    pub hotwords: Vec<String>,
    /// Phrases removed from the recognized text (case-insensitive substring).
    pub exclusions: Vec<String>,
    pub initial_prompt: String,
    /// Decoding knobs — exposed in Settings so the user can tune them against
    /// hallucination / repetition loops. Applied to mic dictation, file
    /// transcription and retry.
    pub condition_on_previous_text: bool,
    pub repetition_penalty: f64,
    pub no_speech_threshold: f64,
    pub log_prob_threshold: f64,
    pub compression_ratio_threshold: f64,
    /// Comma-separated decoding temperatures (fallback ladder). "0.0" = fixed;
    /// "0.0, 0.2, 0.4, 0.6, 0.8, 1.0" = faster-whisper stock ladder.
    #[serde(deserialize_with = "de_temperature")]
    pub temperature: String,
    /// Cut silent gaps before possible end-of-audio hallucinations
    /// ("Спасибо." on trailing silence) via word_timestamps + hallucination
    /// silence threshold. Costs a little decode speed.
    pub suppress_silence_hallucinations: bool,
    /// Use the Silero VAD to drop non-speech before transcription.
    pub vad_enabled: bool,
    /// VAD: minimum silence (ms) that splits the audio into segments.
    /// 500 = reference app; 2000 = faster-whisper stock default.
    #[serde(default = "default_vad_min_silence_ms")]
    pub vad_min_silence_ms: u32,
    /// How many hotwords are injected into the initial prompt glossary
    /// (capped so the prompt stays inside the 224-token window).
    #[serde(default = "default_hotword_limit")]
    pub hotword_limit: u32,
    /// How many times each hotword is repeated inside the glossary.
    /// Whisper has no numeric weights — repetition biases it more strongly.
    #[serde(default = "default_hotword_weight")]
    pub hotword_weight: u32,
    /// Groq (online) settings — applied wherever the virtual Groq model is
    /// used: mic dictation, file transcription and history retry.
    /// Prompt mode: "off" (don't send) | "default" (recommended — uses the
    /// same recognition context as the local engine, or the built-in sample).
    #[serde(default = "default_groq_prompt_mode")]
    pub groq_prompt_mode: String,
    /// Inject the recognition hot words glossary into the Groq prompt.
    #[serde(default = "default_true")]
    pub groq_use_hotwords: bool,
    /// Groq decoding temperature 0..1 (single value; API default is 0).
    #[serde(default = "default_groq_temperature")]
    pub groq_temperature: f64,
    /// Language forced on the Groq service ("auto" = let Groq detect it per
    /// chunk). Setting e.g. "ru" fixes every chunk to that language.
    #[serde(default = "default_groq_language")]
    pub groq_language: String,
    /// Settings the user asked to RESET to defaults on every app start
    /// (the "Сохранение настроек" panel). Holds logic keys matching the
    /// fields ("model", "transcribe_model", "last_view", ...). Empty = save
    /// everything (current behavior).
    #[serde(default)]
    pub persist_resets: Vec<String>,
    /// engine launcher (dev only); None => use bundled engine exe
    pub engine_python: Option<String>,
    pub engine_script: Option<String>,
    pub github_link: String,
    pub vk_link: String,
    /// Clear history on app start.
    pub auto_clear_on_start: bool,
    /// Delete entries older than N days on app start (0 = disabled).
    pub auto_clear_days: u32,
    /// Groq API key for the online transcription service (stays local;
    /// optionally excluded from exported config, see export_include_groq_key).
    pub groq_api_key: String,
    /// Models to show in every model picker. Empty = all enabled. Contains the
    /// model ids from the registry (tiny..large-v3-turbo, groq-large-v3-*).
    pub enabled_models: Vec<String>,
    /// Exclude groq_api_key from the exported config file (safe by default).
    pub export_include_groq_key: bool,
    /// Last selected local (non-online) model — the automatic fallback target
    /// when the online service is unreachable/errors. Updated automatically.
    pub default_model: String,
    /// Persisted "Распознать из файла" selections — they must survive app
    /// restarts, not just navigation (the user's settings philosophy).
    pub transcribe_model: String,
    pub transcribe_format: String,
    pub transcribe_language: String,
    pub transcribe_translate: bool,
    pub transcribe_translate_to: String,
    pub transcribe_keep_original: bool,
    pub transcribe_keep_temp_wav: bool,
    pub transcribe_output_dir: String,
    /// Only keep `transcribe_output_dir` across restarts when the user pinned
    /// it with the lock button in the Output section.
    /// Effective mode of the «Сохранение» dropdown: true = keep the chosen
    /// folder, false = results follow the dropped files.
    #[serde(default)]
    pub transcribe_output_locked: bool,
    /// Remember whether the «Дополнительно» / «Перевод» sections were open.
    #[serde(default = "default_true")]
    pub transcribe_additional_open: bool,
    #[serde(default = "default_true")]
    pub transcribe_translate_open: bool,
    #[serde(default)]
    pub transcribe_name_prefix: String,
    #[serde(default)]
    pub transcribe_name_suffix: String,
    /// Maximum size of one file downloaded from a pasted URL, in GiB.
    /// 0 = unlimited. Used when the batch starts, not when links are added.
    #[serde(default = "default_url_download_limit_gb")]
    pub url_download_limit_gb: f64,
    /// Model used for realtime/overlay (interim) recognition during mic
    /// recording. Separate from `transcribe_model` (files) and `model`
    /// (final mic transcription). Online models are not usable here.
    #[serde(default = "default_realtime_model")]
    pub realtime_model: String,
    /// Combine all transcribed files into a single output file.
    pub transcribe_merge: bool,
    /// When merging, prefix each fragment with its source file name.
    pub transcribe_merge_filenames: bool,
    /// When merging, also keep the individual per-file result files.
    #[serde(default = "default_merge_keep_separate")]
    pub transcribe_merge_keep_separate: bool,
    /// Last selected tab; restored on app start so the view never resets.
    #[serde(default = "default_last_view")]
    pub last_view: String,
    /// Локальный API: принимать запросы от других программ (VK-бот, скрипты).
    #[serde(default = "default_true")]
    pub api_enabled: bool,
    /// Дополнительный HTTP-транспорт на 127.0.0.1. По умолчанию ВЫКЛЮЧЕН:
    /// именованный канал всегда доступен, а открывать порт без нужды не надо.
    #[serde(default = "default_false")]
    pub api_http_enabled: bool,
    /// Порт loopback HTTP. Должен быть свободен; смена применяется сразу.
    #[serde(default = "default_api_http_port")]
    pub api_http_port: u16,
    /// Необязательный «пароль» HTTP API. Если заполнен, без заголовка
    /// `Authorization: Bearer < token>` запросы отклоняются с 401.
    #[serde(default)]
    pub api_http_token: String,
    /// Отдавать внешним программам горячие слова пользователя через API.
    /// Выключено по умолчанию: личные слова не должны утекать наружу.
    #[serde(default)]
    pub api_use_hotwords: bool,
    /// То же самое для начального промпта. Выключено по умолчанию.
    #[serde(default)]
    pub api_use_initial_prompt: bool,
    /// Модель по умолчанию для запросов API. Пустая строка = как во вкладке
    /// «Распознать из файла» (transcribe_model). Конкретный запрос может
    /// передать свою модель и переопределить это значение.
    #[serde(default)]
    pub api_model: String,
    /// Разрешить API использовать API-ключ Groq из настроек приложения.
    /// По умолчанию выключено: запрос может передать свой `api_key` явно.
    #[serde(default)]
    pub api_use_groq_key: bool,
    // ── Live tab ──────────────────────────────────────────────────────
    /// Microphone device selected for the Live tab (empty = system default).
    #[serde(default)]
    pub live_mic: String,
    /// Keep ordinary hotkey dictation available during a Live session. When
    /// true the Live tab uses the (higher quality) file model, so the dictation
    /// model stays loaded; when false the mic/realtime model is used instead.
    #[serde(default)]
    pub live_keep_dictation: bool,
    /// Insert a new paragraph after a pause longer than this many seconds.
    #[serde(default = "default_live_pause")]
    pub live_pause_sec: f64,
    /// Enable pause-based paragraph breaks.
    #[serde(default)]
    pub live_paragraph: bool,
    // ── Neo subprograms (Live streaming / diarization) ────────────────
    /// Live recognition backend: "whisper" (unchanged old path) | "nemotron".
    #[serde(default = "default_live_engine")]
    pub live_engine: String,
    /// Device for the bundled NeMo-Speech.cpp runtime: "cuda" | "cpu".
    #[serde(default = "default_neo_device")]
    pub neo_device: String,
    /// ASR model file name inside engine/neo/live/.
    #[serde(default = "default_neo_model")]
    pub neo_model: String,
    /// Attach speaker tags to the Live transcript (needs the diarization model).
    #[serde(default)]
    pub neo_diarize: bool,
    // ── New UI selections (Live tab / «По голосам» tab) ────────────────
    /// Model picked in the Live tab: "nemotron-live" or a Whisper model id.
    #[serde(default = "default_live_model")]
    pub live_model: String,
    #[serde(default = "default_live_language")]
    pub live_language: String,
    #[serde(default = "default_live_format")]
    pub live_format: String,
    #[serde(default)]
    pub live_with_time: bool,
    #[serde(default)]
    pub live_translate: bool,
    #[serde(default = "default_translate_to")]
    pub live_translate_to: String,
    #[serde(default)]
    pub live_save_dir: String,
    /// ASR model file name inside engine/neo/live/ used by the «По голосам» tab.
    /// Independent of `neo_model` so Live keeps its own model choice.
    #[serde(default = "default_diarize_asr_model")]
    pub diarize_asr_model: String,
    /// Diarization model file name inside engine/neo/diarize/.
    #[serde(default = "default_diarize_model")]
    pub diarize_model: String,
    #[serde(default = "default_transcribe_format")]
    pub diarize_format: String,
    #[serde(default = "default_diarize_language")]
    pub diarize_language: String,
    #[serde(default)]
    pub diarize_translate: bool,
    #[serde(default = "default_translate_to")]
    pub diarize_translate_to: String,
    /// Save the untranslated diarized text next to the translated result —
    /// the same «По голосам» counterpart of `transcribe_keep_original`.
    #[serde(default = "default_true")]
    pub diarize_keep_original: bool,
    #[serde(default)]
    pub diarize_output_dir: String,
    /// The «По голосам» output folder is session-only until pinned with the
    /// lock button. Never restore a stale folder from a previous run.
    /// Same meaning as `transcribe_output_locked`, for «По голосам».
    #[serde(default)]
    pub diarize_output_locked: bool,
    /// Remember whether the «Перевод» section was open in «По голосам».
    #[serde(default = "default_true")]
    pub diarize_translate_open: bool,
    /// «Дополнительно» (speaker renaming) starts collapsed, like the other
    /// optional sections, and remembers its last position.
    #[serde(default)]
    pub diarize_additional_open: bool,
    /// The per-file «Заново» button in «По голосам» is off until enabled in
    /// «Дополнительно». The handler stays in the code for future use.
    #[serde(default)]
    pub diarize_show_retry: bool,
    #[serde(default)]
    pub diarize_name_prefix: String,
    #[serde(default)]
    pub diarize_name_suffix: String,
    /// Custom names for `Speaker_1` … `Speaker_8`; empty entries keep the
    /// original label. Extra names for speakers missing in a file are ignored.
    #[serde(default)]
    pub diarize_speaker_names: Vec<String>,
    /// Persisted decisions for auxiliary UI prompts (e.g. "cuda_addon": "never").
    /// Keyed by prompt id so any future one-time hints reuse the same storage.
    #[serde(default)]
    pub prompt_flags: std::collections::BTreeMap<String, String>,
}

impl Settings {
    /// Value saved for an auxiliary prompt key, if the user ever decided.
    pub fn prompt_flag(&self, key: &str) -> Option<&str> {
        self.prompt_flags.get(key).map(|s| s.as_str())
    }

    /// Remember an auxiliary prompt decision across launches.
    pub fn set_prompt_flag(&mut self, key: &str, decision: &str) {
        self.prompt_flags.insert(key.to_string(), decision.to_string());
    }

    /// "never" suppresses this prompt permanently; "cancel" (or no flag) lets
    /// the prompt appear again on the next launch.
    pub fn prompt_suppressed(&self, key: &str) -> bool {
        self.prompt_flag(key) == Some("never")
    }
}

fn default_live_engine() -> String {
    "whisper".into()
}

fn default_neo_device() -> String {
    "cuda".into()
}

fn default_neo_model() -> String {
    "nemotron-3.5-asr-streaming-0.6b.q8_0.gguf".into()
}

fn default_diarize_asr_model() -> String {
    "gigaam-v3-e2e-rnnt-Q8_0.gguf".into()
}

fn default_diarize_model() -> String {
    "Nemotron-3-Diarization.q8_0.gguf".into()
}

fn default_live_model() -> String {
    "nemotron-live".into()
}

fn default_live_language() -> String {
    "ru".into()
}

fn default_diarize_language() -> String {
    // Same as the file tab: let the recognizer detect the language itself.
    "auto".into()
}

fn default_live_format() -> String {
    "txt".into()
}

fn default_transcribe_format() -> String {
    "txt".into()
}

fn default_translate_to() -> String {
    "en".into()
}

fn default_live_pause() -> f64 {
    2.0
}

fn default_last_view() -> String {
    "history".into()
}

fn default_merge_keep_separate() -> bool {
    false
}

fn default_realtime_model() -> String {
    "large-v3-turbo".into()
}

fn default_vad_min_silence_ms() -> u32 {
    500
}

fn default_hotword_limit() -> u32 {
    100
}

fn default_hotword_weight() -> u32 {
    1
}

/// Punctuation sample injected into the prompt whenever the user did not set
/// one — Whisper/Groq imitate the prompt style, so the sample brings back
/// capitals and dots. Mirrors `DEFAULT_PROMPT_SAMPLE` in the engine scripts.
pub const DEFAULT_PROMPT_SAMPLE: &str = "Привет. Здравствуйте! Hello, how are you?";

fn default_groq_prompt_mode() -> String {
    "default".into()
}

fn default_groq_temperature() -> f64 {
    0.0
}

fn default_overlay_bg_opacity() -> u32 {
    82
}

fn default_overlay_bg_color() -> String {
    "#18191C".into()
}

fn default_groq_language() -> String {
    "auto".into()
}

fn default_true() -> bool {
    true
}

fn default_false() -> bool {
    false
}

fn default_api_http_port() -> u16 {
    8765
}

fn default_url_download_limit_gb() -> f64 {
    2.0
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            language: "auto".into(),
            ui_language: "system".into(),
            theme: "system".into(),
            model: "large-v3-turbo".into(),
            model_storage: "default".into(),
            model_storage_dir: None,
            device: "auto".into(),
            compute_type: "auto".into(),
            hold_key: "F8".into(),
            toggle_key: "F9".into(),
            translate_hold_key: String::new(),
            translate_toggle_key: String::new(),
            translate_to: "en".into(),
            input_method: "clipboard".into(),
            microphone: String::new(),
            auto_start: true,
            auto_start_tray: true,
            show_overlay: true,
            overlay_position: "follow_cursor".into(),
            overlay_bg_color: "#18191C".into(),
            overlay_bg_opacity: 82,
            ducking: false,
            hotwords: Vec::new(),
            exclusions: Vec::new(),
            initial_prompt: String::new(),
            condition_on_previous_text: false,
            repetition_penalty: 1.2,
            no_speech_threshold: 0.72,
            log_prob_threshold: -1.0,
            compression_ratio_threshold: 2.4,
            temperature: "0.0".to_string(),
            suppress_silence_hallucinations: true,
            vad_enabled: true,
            vad_min_silence_ms: 500,
            hotword_limit: 100,
            hotword_weight: 1,
            groq_prompt_mode: "default".to_string(),
            groq_use_hotwords: true,
            groq_temperature: 0.0,
            groq_language: "auto".to_string(),
            persist_resets: Vec::new(),
            engine_python: None,
            engine_script: None,
            github_link: "https://github.com/igetpaid".into(),
            vk_link: "https://vk.ru/club239672881".into(),
            auto_clear_on_start: false,
            auto_clear_days: 0,
            groq_api_key: String::new(),
            enabled_models: Vec::new(),
            export_include_groq_key: false,
            default_model: "large-v3-turbo".into(),
            transcribe_model: "large-v3-turbo".into(),
            transcribe_format: "txt".into(),
            transcribe_language: "auto".into(),
            transcribe_translate: false,
            transcribe_translate_to: "en".into(),
            transcribe_keep_original: true,
            transcribe_keep_temp_wav: false,
            transcribe_output_dir: String::new(),
            transcribe_output_locked: false,
            transcribe_additional_open: true,
            transcribe_translate_open: true,
            transcribe_name_prefix: String::new(),
            transcribe_name_suffix: String::new(),
            url_download_limit_gb: 2.0,
            realtime_model: "large-v3-turbo".into(),
            transcribe_merge: false,
            transcribe_merge_filenames: false,
            transcribe_merge_keep_separate: false,
            last_view: "history".into(),
            api_enabled: true,
            api_http_enabled: false,
            api_http_port: 8765,
            api_http_token: String::new(),
            api_use_hotwords: false,
            api_use_initial_prompt: false,
            api_model: String::new(),
            api_use_groq_key: false,
            live_mic: String::new(),
            live_keep_dictation: false,
            live_pause_sec: 2.0,
            live_paragraph: false,
            live_engine: "whisper".into(),
            neo_device: "cuda".into(),
            neo_model: "nemotron-3.5-asr-streaming-0.6b.q8_0.gguf".into(),
            neo_diarize: false,
            live_model: "nemotron-live".into(),
            live_language: "ru".into(),
            live_format: "txt".into(),
            live_with_time: false,
            live_translate: false,
            live_translate_to: "en".into(),
            live_save_dir: String::new(),
            diarize_asr_model: "gigaam-v3-e2e-rnnt-Q8_0.gguf".into(),
            diarize_model: "Nemotron-3-Diarization.q8_0.gguf".into(),
            diarize_format: "txt".into(),
            diarize_language: "auto".into(),
            diarize_translate: false,
            diarize_translate_to: "en".into(),
            diarize_keep_original: true,
            diarize_output_dir: String::new(),
            diarize_output_locked: false,
            diarize_translate_open: true,
            diarize_additional_open: false,
            diarize_show_retry: false,
            diarize_name_prefix: String::new(),
            diarize_name_suffix: String::new(),
            diarize_speaker_names: Vec::new(),
            prompt_flags: std::collections::BTreeMap::new(),
        }
    }
}

impl Settings {
    /// Decoding params shared by all transcription paths (mic dictation,
    /// file transcription, retry). Merged into engine / transcribe_file.py
    /// calls so every knob stays tunable from the Settings UI.
    pub fn recognition_json(&self) -> serde_json::Value {
        serde_json::json!({
            "condition_on_previous_text": self.condition_on_previous_text,
            "repetition_penalty": self.repetition_penalty,
            "no_speech_threshold": self.no_speech_threshold,
            "log_prob_threshold": self.log_prob_threshold,
            "compression_ratio_threshold": self.compression_ratio_threshold,
            "temperature": self.temperature,
            "suppress_silence_hallucinations": self.suppress_silence_hallucinations,
            "vad_enabled": self.vad_enabled,
            "vad_min_silence_ms": self.vad_min_silence_ms,
            "hotword_limit": self.hotword_limit,
            "hotword_weight": self.hotword_weight,
        })
    }

    pub fn effective_groq_prompt(&self, hotwords: &[String]) -> Option<String> {
        let base = match self.groq_prompt_mode.as_str() {
            "off" => return None,
            _ => {
                let ip = self.initial_prompt.trim();
                if ip.is_empty() {
                    DEFAULT_PROMPT_SAMPLE.to_string()
                } else {
                    ip.to_string()
                }
            }
        };
        let glossary = if self.groq_use_hotwords && !hotwords.is_empty() {
            let limit = self.hotword_limit.max(1) as usize;
            let weight = self.hotword_weight.max(1) as usize;
            let words: Vec<&String> = hotwords
                .iter()
                .filter(|w| !w.trim().is_empty())
                .take(limit)
                .collect();
            if words.is_empty() {
                None
            } else {
                let repeated: Vec<&str> = words
                    .iter()
                    .flat_map(|w| std::iter::repeat(w.as_str()).take(weight))
                    .collect();
                Some(repeated.join(", "))
            }
        } else {
            None
        };
        let prompt = match glossary {
            Some(g) => format!("Glossary: {g}. {base}"),
            None => base,
        };
        // Groq caps the prompt at ~224 tokens; a rough character guard keeps
        // the request within limits instead of erroring out.
        Some(prompt.chars().take(1500).collect())
    }

    /// Reset every setting listed in `persist_resets` to its default value.
    /// Called on app start. Returns true if at least one reset was applied.
    pub fn apply_persistence_resets(&mut self) -> bool {
        if self.persist_resets.is_empty() {
            return false;
        }
        let keys = self.persist_resets.clone();
        let d = Settings::default();
        for k in keys {
            match k.as_str() {
                "last_view" => self.last_view = d.last_view.clone(),
                "theme" => self.theme = d.theme.clone(),
                "ui_language" => self.ui_language = d.ui_language.clone(),
                "show_overlay" => self.show_overlay = d.show_overlay,
                "overlay_position" => self.overlay_position = d.overlay_position.clone(),
                "overlay_bg" => {
                    self.overlay_bg_color = d.overlay_bg_color.clone();
                    self.overlay_bg_opacity = d.overlay_bg_opacity;
                }
                "groq_api_key" => self.groq_api_key = d.groq_api_key.clone(),
                "model" => self.model = d.model.clone(),
                "language" => self.language = d.language.clone(),
                "device" => self.device = d.device.clone(),
                "compute_type" => self.compute_type = d.compute_type.clone(),
                "condition_on_previous_text" => {
                    self.condition_on_previous_text = d.condition_on_previous_text
                }
                "suppress_silence_hallucinations" => {
                    self.suppress_silence_hallucinations = d.suppress_silence_hallucinations
                }
                "repetition_penalty" => self.repetition_penalty = d.repetition_penalty,
                "no_speech_threshold" => self.no_speech_threshold = d.no_speech_threshold,
                "log_prob_threshold" => self.log_prob_threshold = d.log_prob_threshold,
                "compression_ratio_threshold" => {
                    self.compression_ratio_threshold = d.compression_ratio_threshold
                }
                "temperature" => self.temperature = d.temperature.clone(),
                "vad_enabled" => self.vad_enabled = d.vad_enabled,
                "vad_min_silence_ms" => self.vad_min_silence_ms = d.vad_min_silence_ms,
                "hotword_limit" => self.hotword_limit = d.hotword_limit,
                "hotword_weight" => self.hotword_weight = d.hotword_weight,
                "initial_prompt" => self.initial_prompt = d.initial_prompt.clone(),
                "translate_to" => self.translate_to = d.translate_to.clone(),
                "transcribe_model" => self.transcribe_model = d.transcribe_model.clone(),
                "transcribe_language" => self.transcribe_language = d.transcribe_language.clone(),
                "transcribe_format" => self.transcribe_format = d.transcribe_format.clone(),
                "transcribe_translate" => self.transcribe_translate = d.transcribe_translate,
                "transcribe_keep_original" => {
                    self.transcribe_keep_original = d.transcribe_keep_original
                }
                "diarize_keep_original" => self.diarize_keep_original = d.diarize_keep_original,
                "diarize_show_retry" => self.diarize_show_retry = d.diarize_show_retry,
                "transcribe_output_dir" => {
                    self.transcribe_output_dir = d.transcribe_output_dir.clone()
                }
                "transcribe_keep_temp_wav" => {
                    self.transcribe_keep_temp_wav = d.transcribe_keep_temp_wav
                }
                "transcribe_merge" => self.transcribe_merge = d.transcribe_merge,
                "transcribe_merge_filenames" => {
                    self.transcribe_merge_filenames = d.transcribe_merge_filenames
                }
                "transcribe_merge_keep_separate" => {
                    self.transcribe_merge_keep_separate = d.transcribe_merge_keep_separate
                }
                "groq_prompt_mode" => self.groq_prompt_mode = d.groq_prompt_mode.clone(),
                "groq_use_hotwords" => self.groq_use_hotwords = d.groq_use_hotwords,
                "groq_temperature" => self.groq_temperature = d.groq_temperature,
                "groq_language" => self.groq_language = d.groq_language.clone(),
                "realtime_model" => self.realtime_model = d.realtime_model.clone(),
                _ => {}
            }
        }
        true
    }

    /// Map the recognition language setting to a faster-whisper language code.
    /// "auto"/empty/"system" (legacy) => None (auto-detect), otherwise the
    /// chosen ISO code.
    pub fn language_override(&self) -> Option<String> {
        let v = self.language.trim().to_lowercase();
        if v.is_empty() || v == "auto" || v == "system" {
            None
        } else {
            Some(v)
        }
    }

    /// Effective model storage directory based on the selected mode:
    /// "default" => None (engine uses the standard Faster Whisper cache),
    /// "program" => the program's `models` folder,
    /// "custom"  => the user-provided path (empty is treated as None).
    pub fn effective_model_storage_dir(&self) -> Option<String> {
        match self.model_storage.as_str() {
            "program" => Some(models_program_dir().to_string_lossy().to_string()),
            "custom" => {
                let d = self.model_storage_dir.clone().unwrap_or_default();
                if d.trim().is_empty() {
                    None
                } else {
                    Some(d)
                }
            }
            _ => None,
        }
    }
}

/// Directory containing the current executable (the program folder).
pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Portable static data dir: a `data` folder next to the executable
/// (settings.json — changes rarely).
pub fn app_data_dir() -> PathBuf {
    exe_dir().join("data")
}

/// Portable temp dir: a `temp` folder next to the executable, on par with
/// `data` and `engine` (history.json, debug.log, mic recordings — changes constantly).
pub fn temp_dir() -> PathBuf {
    exe_dir().join("temp")
}

/// Standard Faster Whisper model cache used by the engine when no custom
/// storage is configured (e.g. C:\Users\<user>\.cache\huggingface).
pub fn default_model_storage_dir() -> PathBuf {
    dirs::home_dir()
        .map(|h| h.join(".cache").join("huggingface"))
        .unwrap_or_default()
}

/// Models folder inside the program folder (mode "program").
pub fn models_program_dir() -> PathBuf {
    exe_dir().join("models")
}

/// Legacy location used before the portable layout (%APPDATA%\Boltun).
fn legacy_data_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("Boltun"))
}

/// One-time migration: if the portable `data` folder has no settings yet but a
/// legacy `%APPDATA%\Boltun` exists, copy settings -> data, history/temp -> temp
/// so nothing is lost when switching to the portable layout.
pub fn migrate_from_legacy() {
    if settings_path().exists() {
        return;
    }
    let old_dir = match legacy_data_dir() {
        Some(d) if d.join("settings.json").exists() => d,
        _ => return,
    };
    let _ = std::fs::create_dir_all(app_data_dir());
    let _ = std::fs::create_dir_all(temp_dir());
    let _ = std::fs::copy(old_dir.join("settings.json"), settings_path());
    if old_dir.join("history.json").exists() {
        let _ = std::fs::copy(old_dir.join("history.json"), history_path());
    }
    if let Ok(rd) = std::fs::read_dir(old_dir.join("temp")) {
        for f in rd.flatten() {
            let src = f.path();
            if src.is_file() {
                let _ = std::fs::copy(&src, temp_dir().join(f.file_name()));
            }
        }
    }
}

/// Opt-in isolation for automated clean-PC tests: when set, the launched copy
/// uses its own pipe, skips the global single-instance mutex and never writes
/// the shared Startup shortcut. Normal user launches are unaffected.
pub fn clean_test_mode() -> bool {
    std::env::var_os("OPEN_TRANSCRIBE_CLEAN_TEST").is_some()
}

pub fn settings_path() -> PathBuf {
    app_data_dir().join("settings.json")
}

pub fn history_path() -> PathBuf {
    temp_dir().join("history.json")
}

pub fn debug_log_path() -> PathBuf {
    temp_dir().join("debug.log")
}

pub fn load_settings() -> Settings {
    let p = settings_path();
    if let Ok(text) = std::fs::read_to_string(&p) {
        if let Ok(v) = serde_json::from_str::<Value>(&text) {
            let mut s: Settings = match serde_json::from_str(&text) {
                Ok(s) => s,
                Err(_) => return Settings::default(),
            };
            let mut dirty = false;
            // Migration from the pre-2026-08-26 schema: a single `translate_key`
            // field is now split into hold + toggle key.
            if v.get("translate_key").is_some() {
                if let Some(k) = v.get("translate_key").and_then(Value::as_str) {
                    if !k.is_empty() && s.translate_hold_key.is_empty() {
                        s.translate_hold_key = k.to_string();
                        dirty = true;
                    }
                }
            }
            // Split the old combined language setting: it used to drive BOTH the
            // interface language and the dictation recognition language. Now
            // `ui_language` is purely the interface, `language` is the recognition
            // override ("auto" = auto-detect). Triggered when the raw JSON has no
            // `ui_language` key (old schema) — `serde(default)` can't be used to
            // detect this because ui_language fills from Settings::default().
            if v.get("ui_language").is_none() {
                let old = v
                    .get("language")
                    .and_then(Value::as_str)
                    .unwrap_or("system")
                    .to_string();
                s.ui_language = if matches!(old.as_str(), "system" | "ru" | "en") {
                    old.clone()
                } else {
                    "system".into()
                };
                s.language = if old == "ru" || old == "en" {
                    old
                } else {
                    "auto".into()
                };
                dirty = true;
            }
            // Safety net: a leftover "system" in the recognition language equals auto.
            if s.language == "system" {
                s.language = "auto".into();
                dirty = true;
            }
            // Old builds stored placeholder text in the link fields. Replace it
            // with the real project/community URLs so "О программе" is not a stub.
            if s.github_link.contains("Заглушка")
                || s.github_link == "https://github.com/boltun-app"
            {
                s.github_link = "https://github.com/igetpaid".into();
                dirty = true;
            }
            if s.vk_link.contains("Заглушка") || s.vk_link == "https://vk.com/boltun" {
                s.vk_link = "https://vk.ru/club239672881".into();
                dirty = true;
            }
            // Output folders belong to the current drag&drop session only.
            // Restore them after a restart ONLY if the user pinned them with
            // the lock in the Output section.
            if !s.transcribe_output_locked && !s.transcribe_output_dir.is_empty() {
                s.transcribe_output_dir.clear();
                dirty = true;
            }
            if !s.diarize_output_locked && !s.diarize_output_dir.is_empty() {
                s.diarize_output_dir.clear();
                dirty = true;
            }
            let reset_applied = s.apply_persistence_resets();
            if dirty || reset_applied {
                let _ = save_settings(&s);
            }
            return s;
        }
    }
    Settings::default()
}

pub fn save_settings(s: &Settings) -> Result<(), String> {
    let dir = app_data_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    std::fs::write(settings_path(), text).map_err(|e| e.to_string())
}
