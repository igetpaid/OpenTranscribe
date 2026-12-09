//! Subtitle formats and segment exchange between the engines and the UI.
//!
//! Only timestamps produced by a model are used here. There is deliberately no
//! "guess the timing" path: an engine without real timestamps must fail.

use serde_json::Value;

pub const SUBTITLE_FORMATS: &[&str] = &["srt", "vtt"];

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub speaker: Option<String>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Word {
    pub word: String,
    pub start: f64,
    pub end: f64,
}

pub fn is_subtitle(format: &str) -> bool {
    SUBTITLE_FORMATS.contains(&format)
}

/// File extension for any supported output format, not just subtitles.
pub fn extension(format: &str) -> &'static str {
    match format {
        "md" => "md",
        "vtt" => "vtt",
        "srt" => "srt",
        _ => "txt",
    }
}

/// Convert the `OPENTRANSCRIBE_SEGMENTS` JSON array into usable cues. Bad intervals are
/// dropped instead of being clamped into nonsense subtitles.
pub fn parse_segments(raw: &[Value]) -> Vec<Segment> {
    raw.iter()
        .filter_map(|v| {
            let start = v.get("start")?.as_f64()?;
            let end = v.get("end")?.as_f64()?;
            let text = v.get("text")?.as_str()?.trim().replace(['\r', '\n'], " ");
            if !start.is_finite() || !end.is_finite() || start < 0.0 || end <= start || text.is_empty() {
                return None;
            }
            let speaker = v
                .get("speaker")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            Some(Segment { start, end, text, speaker })
        })
        .collect()
}

/// Real word timings from an engine. Invalid intervals are dropped, never fixed.
pub fn parse_words(raw: &[Value]) -> Vec<Word> {
    raw.iter()
        .filter_map(|v| {
            let word = v.get("word")?.as_str()?.trim();
            let start = v.get("start")?.as_f64()?;
            let end = v.get("end")?.as_f64()?;
            if word.is_empty()
                || !start.is_finite()
                || !end.is_finite()
                || start < 0.0
                || end <= start
            {
                return None;
            }
            Some(Word { word: word.to_string(), start, end })
        })
        .collect()
}

/// Pull the machine-readable lines out of a tool's stdout. Everything else is
/// the plain transcript and is returned untouched, so txt/md output does not
/// change when subtitles are enabled.
pub fn split_meta(raw: &str) -> (Option<Value>, Option<Vec<Value>>, String) {
    let mut meta = None;
    let mut segments = None;
    let mut text = Vec::new();
    for line in raw.lines() {
        // Accept the legacy BOLTUN_* prefixes so an older engine build keeps working.
        let meta_rest = line
            .strip_prefix("OPENTRANSCRIBE_META:")
            .or_else(|| line.strip_prefix("BOLTUN_META:"));
        if let Some(rest) = meta_rest {
            if let Ok(v) = serde_json::from_str::<Value>(rest) {
                meta = Some(v);
                continue;
            }
        }
        let segments_rest = line
            .strip_prefix("OPENTRANSCRIBE_SEGMENTS:")
            .or_else(|| line.strip_prefix("BOLTUN_SEGMENTS:"));
        if let Some(rest) = segments_rest {
            if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(rest) {
                segments = Some(items);
                continue;
            }
        }
        text.push(line);
    }
    (meta, segments, text.join("\n"))
}

/// nemo-speech prints status lines before its JSON. Take the first object.
pub fn parse_nemo_json(raw: &str) -> Result<Value, String> {
    let start = raw
        .find('{')
        .ok_or_else(|| "nemo-speech returned no JSON".to_string())?;
    serde_json::from_str::<Value>(&raw[start..])
        .map_err(|e| format!("nemo-speech JSON: {e}"))
}

/// Build speaker-turn cues from `nemo-speech transcribe --format json
/// --word-times`. It reports words, not segments; consecutive words with the
/// same speaker become one cue.
pub fn parse_nemo_words(root: &Value) -> Vec<Segment> {
    let Some(words) = root.get("words").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut segments: Vec<Segment> = Vec::new();
    let mut current_speaker: Option<String> = None;
    let mut buf: Vec<String> = Vec::new();
    let mut start = 0.0;
    let mut end = 0.0;

    fn flush(
        segments: &mut Vec<Segment>,
        speaker: &Option<String>,
        buf: &mut Vec<String>,
        start: f64,
        end: f64,
    ) {
        if buf.is_empty() || end <= start {
            buf.clear();
            return;
        }
        let mut text = String::new();
        for word in buf.iter() {
            if !text.is_empty()
                && !word.starts_with(&['.', ',', '!', '?', ';', ':', ')', '»'][..])
            {
                text.push(' ');
            }
            text.push_str(word);
        }
        if !text.trim().is_empty() {
            segments.push(Segment {
                start,
                end,
                text: text.trim().to_string(),
                speaker: speaker.clone(),
            });
        }
        buf.clear();
    }

    for word in words {
        let Some(text) = word.get("word").and_then(Value::as_str) else {
            continue;
        };
        let (Some(w_start), Some(w_end)) = (
            word.get("start").and_then(Value::as_f64),
            word.get("end").and_then(Value::as_f64),
        ) else {
            continue;
        };
        let speaker = word
            .get("speaker")
            .map(|v| match v {
                Value::Number(n) => n.to_string(),
                Value::String(s) => s.clone(),
                _ => String::new(),
            })
            .filter(|s| !s.is_empty());
        if speaker != current_speaker {
            flush(&mut segments, &current_speaker, &mut buf, start, end);
            current_speaker = speaker;
            start = w_start;
        }
        end = w_end;
        buf.push(text.trim().to_string());
    }
    flush(&mut segments, &current_speaker, &mut buf, start, end);
    segments
}

/// Apply the user's speaker names. Both 0-based (Sortformer JSON) and 1-based
/// (NeMo/Whisper text) numbering are accepted; the first name always maps to
/// the first speaker.
pub fn rename_speakers(segments: &mut [Segment], names: Option<&[String]>) {
    let Some(names) = names else {
        return;
    };
    let zero_based = segments
        .iter()
        .filter_map(|s| s.speaker.as_deref())
        .any(|s| s.trim_start_matches(|c: char| !c.is_ascii_digit()).starts_with('0'));
    for seg in segments.iter_mut() {
        let Some(label) = seg.speaker.as_deref() else {
            continue;
        };
        // Engines report either a bare number («0», «1») or a labelled form
        // («Speaker 1», «Спикер 2»). Custom names are left untouched.
        let digits: String = label
            .trim_start_matches(|c: char| !c.is_ascii_digit())
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        let Ok(n) = digits.parse::<usize>() else {
            continue;
        };
        let idx = if zero_based { n } else { n.saturating_sub(1) };
        if let Some(custom) = names.get(idx) {
            if !custom.trim().is_empty() {
                seg.speaker = Some(custom.trim().to_string());
            }
        }
    }
}

/// Show numeric engine labels as `Speaker N` in cues, matching the text output.
/// Custom names (after `rename_speakers`) are left as-is.
pub fn label_speakers(segments: &mut [Segment]) {
    for seg in segments.iter_mut() {
        if let Some(label) = seg.speaker.clone() {
            if label.trim().parse::<usize>().is_ok() {
                seg.speaker = Some(format!("Speaker {}", label.trim()));
            }
        }
    }
}

fn stamp(seconds: f64, sep: char) -> String {
    let sec = seconds.max(0.0);
    let hours = (sec / 3600.0).floor() as u64;
    let minutes = ((sec % 3600.0) / 60.0).floor() as u64;
    let whole = (sec % 60.0).floor() as u64;
    let mut millis = ((sec - sec.floor()) * 1000.0).round() as u64;
    let (mut h, mut m, mut s) = (hours, minutes, whole);
    if millis == 1000 {
        millis = 0;
        s += 1;
        if s == 60 {
            s = 0;
            m += 1;
            if m == 60 {
                m = 0;
                h += 1;
            }
        }
    }
    format!("{h:02}:{m:02}:{s:02}{sep}{millis:03}")
}

fn cue_text(seg: &Segment) -> String {
    match seg.speaker.as_deref() {
        Some(name) if !name.is_empty() => format!("{name}: {}", seg.text),
        _ => seg.text.clone(),
    }
}

pub fn format_srt(segments: &[Segment]) -> String {
    let mut out = String::new();
    for (i, seg) in segments.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            i + 1,
            stamp(seg.start, ','),
            stamp(seg.end, ','),
            cue_text(seg)
        ));
    }
    out
}

pub fn format_vtt(segments: &[Segment]) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for seg in segments {
        out.push_str(&format!(
            "{} --> {}\n{}\n\n",
            stamp(seg.start, '.'),
            stamp(seg.end, '.'),
            cue_text(seg)
        ));
    }
    out
}

pub fn render(segments: &[Segment], format: &str) -> String {
    if format == "vtt" {
        format_vtt(segments)
    } else {
        format_srt(segments)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn segs() -> Vec<Segment> {
        vec![
            Segment {
                start: 1.234,
                end: 3.5,
                text: "Привет".into(),
                speaker: Some("Speaker 1".into()),
            },
            Segment {
                start: 3661.0,
                end: 3662.005,
                text: "Мир".into(),
                speaker: None,
            },
        ]
    }

    #[test]
    fn srt_timestamps_and_numbers() {
        let out = format_srt(&segs());
        assert!(out.starts_with("1\n00:00:01,234 --> 00:00:03,500\nSpeaker 1: Привет\n\n"));
        assert!(out.contains("2\n01:01:01,000 --> 01:01:02,005\nМир\n\n"));
    }

    #[test]
    fn vtt_header_and_timestamps() {
        let out = format_vtt(&segs());
        assert!(out.starts_with("WEBVTT\n\n00:00:01.234 --> 00:00:03.500\nSpeaker 1: Привет\n\n"));
        assert!(out.contains("01:01:01.000 --> 01:01:02.005\nМир\n\n"));
    }

    #[test]
    fn bad_segments_are_dropped() {
        let raw = vec![
            json!({"start": 0, "end": 1, "text": "ok"}),
            json!({"start": 2, "end": 2, "text": "zero length"}),
            json!({"start": -1, "end": 2, "text": "negative"}),
            json!({"start": 3, "end": 2, "text": "reversed"}),
        ];
        assert_eq!(parse_segments(&raw).len(), 1);
    }

    #[test]
    fn split_meta_keeps_plain_text() {
        let raw = "OPENTRANSCRIBE_META:{\"language\":\"ru\"}\nOPENTRANSCRIBE_SEGMENTS:[{\"start\":0,\"end\":1,\"text\":\"привет\"}]\nСтрока 1\nСтрока 2";
        let (meta, segments, text) = split_meta(raw);
        assert_eq!(meta.unwrap()["language"], "ru");
        assert_eq!(segments.unwrap().len(), 1);
        assert_eq!(text, "Строка 1\nСтрока 2");
    }

    #[test]
    fn nemo_words_become_speaker_cues() {
        let root = json!({"words": [
            {"word": "Привет,", "start": 0.0, "end": 0.5, "speaker": 1},
            {"word": "как", "start": 0.6, "end": 0.8, "speaker": 1},
            {"word": "дела?", "start": 0.9, "end": 1.2, "speaker": 2}
        ]});
        let cues = parse_nemo_words(&root);
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].text, "Привет, как");
        assert_eq!(cues[0].speaker.as_deref(), Some("1"));
        assert_eq!(cues[1].text, "дела?");
        assert_eq!(cues[1].start, 0.9);
    }

    #[test]
    fn nemo_json_skips_status_lines() {
        let raw = "[asr] loading\n{\"text\": \"x\", \"words\": []}\n";
        assert_eq!(parse_nemo_json(raw).unwrap()["text"], "x");
    }

    #[test]
    fn numeric_speakers_are_labelled_in_cues() {
        let mut cues = vec![
            Segment { start: 0.0, end: 1.0, text: "a".into(), speaker: Some("1".into()) },
            Segment { start: 1.0, end: 2.0, text: "b".into(), speaker: Some("Анна".into()) },
        ];
        label_speakers(&mut cues);
        assert_eq!(cues[0].speaker.as_deref(), Some("Speaker 1"));
        assert_eq!(cues[1].speaker.as_deref(), Some("Анна"));
    }

    #[test]
    fn speaker_renaming_supports_both_bases() {
        let mut one_based = segs();
        rename_speakers(
            &mut one_based,
            Some(&["Анна".to_string(), "Борис".to_string()]),
        );
        assert_eq!(one_based[0].speaker.as_deref(), Some("Анна"));

        let mut zero_based = vec![
            Segment {
                start: 0.0,
                end: 1.0,
                text: "x".into(),
                speaker: Some("0".into()),
            },
            Segment {
                start: 1.0,
                end: 2.0,
                text: "y".into(),
                speaker: Some("1".into()),
            },
        ];
        rename_speakers(
            &mut zero_based,
            Some(&["Анна".to_string(), "Борис".to_string()]),
        );
        assert_eq!(zero_based[0].speaker.as_deref(), Some("Анна"));
        assert_eq!(zero_based[1].speaker.as_deref(), Some("Борис"));
    }
}
