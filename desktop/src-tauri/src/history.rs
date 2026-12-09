use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct HistoryEntry {
    pub id: String,
    pub text: String,
    pub language: Option<String>,
    pub chars: usize,
    pub chars_per_sec: f64,
    pub asr_ms: u64,
    pub audio_duration: f64,
    pub model: String,
    pub created_at: u64,
    pub session_id: u64,
    pub has_audio: bool,
    pub error: Option<String>,
    /// Original recognized text before translation into the target language.
    pub source_text: Option<String>,
    /// Session kind: "transcribe" | "translate" (None = transcribe). Stored so
    /// "retry" can faithfully reproduce the session (e.g. re-translate).
    pub task: Option<String>,
    /// Target language for a translate session (ISO-639-1).
    pub translate_to: Option<String>,
}

impl Default for HistoryEntry {
    fn default() -> Self {
        HistoryEntry {
            id: String::new(),
            text: String::new(),
            language: None,
            chars: 0,
            chars_per_sec: 0.0,
            asr_ms: 0,
            audio_duration: 0.0,
            model: String::new(),
            created_at: 0,
            session_id: 0,
            has_audio: false,
            error: None,
            source_text: None,
            task: None,
            translate_to: None,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct HistoryStore {
    pub entries: Vec<HistoryEntry>,
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl HistoryStore {
    pub fn load() -> Self {
        let p = crate::settings::history_path();
        let mut store = if let Ok(text) = std::fs::read_to_string(&p) {
            if let Ok(s) = serde_json::from_str(&text) {
                s
            } else {
                HistoryStore::default()
            }
        } else {
            HistoryStore::default()
        };
        // Sync `has_audio` with reality: entries written before the audio-retention
        // change have has_audio=true but their wav files were pruned. Marking them
        // false lets the UI disable "Заново" instead of failing cryptically.
        let dir = crate::settings::temp_dir();
        for e in store.entries.iter_mut() {
            if e.has_audio {
                let audio_file = format!("{}_{}.wav", e.session_id, e.id);
                if !dir.join(&audio_file).exists() {
                    e.has_audio = false;
                }
            }
        }
        store
    }

    pub fn save(&self) {
        let dir = crate::settings::temp_dir();
        if std::fs::create_dir_all(&dir).is_ok() {
            if let Ok(text) = serde_json::to_string_pretty(self) {
                let _ = std::fs::write(crate::settings::history_path(), text);
            }
        }
    }

    pub fn push(&mut self, entry: HistoryEntry) {
        self.entries.insert(0, entry);
        if self.entries.len() > 200 {
            // Evicted entries drop their audio too, keeping temp in sync with
            // what the history can actually replay.
            let evicted: Vec<HistoryEntry> = self.entries.drain(200..).collect();
            for e in evicted {
                let audio_file = format!("{}_{}.wav", e.session_id, e.id);
                let _ = std::fs::remove_file(crate::settings::temp_dir().join(&audio_file));
            }
        }
        self.save();
    }

    pub fn remove(&mut self, id: &str) -> Option<HistoryEntry> {
        if let Some(idx) = self.entries.iter().position(|e| e.id == id) {
            let e = self.entries.remove(idx);
            self.save();
            return Some(e);
        }
        None
    }
}
