// Neo subprograms: Nemotron streaming ASR and speaker diarization.
//
// We call the C ABI exported by nemo_speech_asr.dll directly. No HTTP server,
// no WebSocket client, no new crate dependencies: the bundled runtime already
// ships a stable, size-prefixed C contract (see include/nemo_speech/asr.h in
// the release archive). This keeps the old Whisper path completely untouched —
// these are separate commands and a separate Live session.

use crate::audio::{self, CaptureState};
use crate::settings;
use crate::state::{self, AppState};
use serde_json::json;
use std::ffi::{c_char, c_void, CStr, CString, OsStr};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use windows_sys::Win32::Foundation::FreeLibrary;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW};

type Status = i32;
const OK: Status = 0;

/// ASR model id of the GigaAM-v3 module. It uses a different runtime
/// (transcribe.cpp) and is routed to the bundled engine script instead of
/// nemo-speech.exe. Kept as the filename so existing settings/history work.
pub(crate) const GIGAAM_ASR_MODEL: &str = "gigaam-v3-e2e-rnnt-Q8_0.gguf";

/// Count distinct speaker labels in an already-diaraized text. Both the Neo
/// CLI and the Whisper alignment write `Speaker N:` / `Спикер N:` prefixes, so
/// this needs no extra model run and no extra process.
fn count_speakers(text: &str) -> usize {
    let mut ids = std::collections::HashSet::new();
    for line in text.lines() {
        let line = line.trim_start();
        for prefix in ["Speaker_", "Speaker ", "Спикер ", "спикер "] {
            if let Some(rest) = line.strip_prefix(prefix) {
                let id: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                if !id.is_empty() {
                    ids.insert(id);
                    break;
                }
            }
        }
    }
    ids.len()
}

/// Replace only line-leading diarization labels (`Speaker_2:`, `Speaker 2:`,
/// `Спикер 2:`). A plain «Speaker 2» inside the recognized sentence is left
/// untouched — the Whisper engine writes the underscore form precisely so this
/// check can never collide with ordinary speech.
pub(crate) fn apply_speaker_names(text: &str, names: Option<&[String]>) -> String {
    let Some(names) = names else {
        return text.to_string();
    };
    let had_newline = text.ends_with('\n');
    // Older JSON diarizers number speakers from 0; the text CLI and the
    // normalized Whisper path number from 1. Detect the zero label so the UI's
    // first name still maps to the first speaker either way.
    let zero_based = text.lines().any(|line| {
        let t = line.trim_start();
        t.strip_prefix("Speaker_0").is_some_and(|r| r.starts_with(':'))
            || t.strip_prefix("Speaker 0").is_some_and(|r| r.starts_with(':'))
    });
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        let indent = &line[..line.len() - trimmed.len()];
        let mut replaced = None;
        for prefix in ["Speaker_", "Speaker ", "Спикер ", "спикер "] {
            let Some(rest) = trimmed.strip_prefix(prefix) else {
                continue;
            };
            let id: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if id.is_empty() {
                continue;
            }
            let after = rest[id.len()..].trim_start();
            if !after.starts_with(':') {
                continue;
            }
            if let Ok(n) = id.parse::<usize>() {
                let idx = if zero_based { n } else { n.saturating_sub(1) };
                if idx < names.len() {
                    let custom = names[idx].trim();
                    if !custom.is_empty() {
                        let body = after[1..].trim_start();
                        replaced = Some(format!("{}{}: {}", indent, custom, body));
                    }
                }
            }
            if replaced.is_some() {
                break;
            }
        }
        out.push(replaced.unwrap_or_else(|| line.to_string()));
    }
    let mut result = out.join("\n");
    if had_newline {
        result.push('\n');
    }
    result
}

/// Cheap ETA source: a 16 kHz mono s16le WAV has exactly 32000 data bytes per
/// second. No ffprobe process and no GPU work is needed for a batch estimate.
fn wav_duration(path: &Path) -> f64 {
    let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    bytes.saturating_sub(44) as f64 / 32000.0
}

/// Per-file metrics carried from the blocking worker to the `done` event.
struct DiarResult {
    output: String,
    chars: usize,
    language: String,
    duration_s: f64,
    asr_s: f64,
    translate_to: String,
    translate_s: f64,
    model: String,
    diar_model: String,
    speakers: usize,
    /// Real engine cues with speaker labels, for the API. Not parsed from SRT.
    segments: Vec<crate::subtitles::Segment>,
}

/// Split engine metadata/cues from the plain transcript. Older engines print
/// no machine-readable lines, so their text is returned byte-for-byte intact.
fn split_whisper_segments(
    raw: &str,
) -> (Option<serde_json::Value>, Option<Vec<serde_json::Value>>, String) {
    let (meta, segments, text) = crate::subtitles::split_meta(raw.trim());
    if meta.is_some() || segments.is_some() {
        return (meta, segments, text);
    }
    (None, None, raw.trim().to_string())
}

/// Build SRT/VTT bodies. Translation is done per cue (not on the joined text)
/// so translated words keep the original timestamps. Returns the main body,
/// the untranslated original, the translation flag and its duration.
fn subtitle_bodies(
    segments: Vec<crate::subtitles::Segment>,
    format: &str,
    speaker_names: Option<&[String]>,
    translate: bool,
    translate_to: &str,
    source_lang: &str,
) -> Result<(String, String, bool, f64), String> {
    let mut source = segments;
    if source.is_empty() {
        return Err("у модели нет временных меток — SRT/VTT недоступны".into());
    }
    crate::subtitles::rename_speakers(&mut source, speaker_names);
    crate::subtitles::label_speakers(&mut source);
    let original = crate::subtitles::render(&source, format);
    let mut translated_segments = source.clone();
    let mut translate_s = 0.0;
    let translated = if translate {
        let t0 = std::time::Instant::now();
        for seg in translated_segments.iter_mut() {
            let done = google_translate(&seg.text, translate_to, source_lang)?;
            if !done.trim().is_empty() {
                seg.text = done.trim().to_string();
            }
        }
        translate_s = t0.elapsed().as_secs_f64();
        true
    } else {
        false
    };
    let body = if translated {
        crate::subtitles::render(&translated_segments, format)
    } else {
        original.clone()
    };
    Ok((body, original, translated, translate_s))
}

// ── ABI structs (must match include/nemo_speech/asr.h) ─────────────────

#[repr(C)]
struct BackendConfig {
    size: usize,
    gpu: i32,
}

#[repr(C)]
struct ModelConfig {
    size: usize,
    path: *const c_char,
    name: *const c_char,
}

#[repr(C)]
struct EndpointingConfig {
    size: usize,
    enable: bool,
    vad_based: bool,
    stop_history_eou_ms: i32,
}

#[repr(C)]
struct DiarConfig {
    size: usize,
    model_path: *const c_char,
    chunk_frames: i32,
    right_context_frames: i32,
    left_context_frames: i32,
    fifo_frames: i32,
    spkcache_frames: i32,
    update_period_frames: i32,
}

#[repr(C)]
struct RecognizerConfig {
    size: usize,
    backend: *const BackendConfig,
    model: *const ModelConfig,
    streaming: *const c_void,
    decoder: *const c_void,
    vad: *const c_void,
    endpointing: *const EndpointingConfig,
    postproc: *const c_void,
    diar: *const DiarConfig,
    batching: *const c_void,
    salm: *const c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RecognitionOptions {
    size: usize,
    request_id: *const c_char,
    language_code: *const c_char,
    interim_results: bool,
    enable_word_time_offsets: bool,
    enable_automatic_punctuation: bool,
    verbatim_transcripts: bool,
    profanity_filter: bool,
    stop_history_eou_ms: i32,
    speech_contexts: *const c_void,
    speech_context_count: usize,
    max_alternatives: i32,
    enable_speaker_diarization: bool,
    max_speaker_count: i32,
}

// ── Function pointer table ─────────────────────────────────────────────

type CreateFn = unsafe extern "C" fn(*const RecognizerConfig, *mut *mut c_void) -> Status;
type DestroyFn = unsafe extern "C" fn(*mut c_void);
type OptionsDefaultFn = unsafe extern "C" fn() -> RecognitionOptions;
type StreamingRecognizeFn =
    unsafe extern "C" fn(*mut c_void, *const RecognitionOptions, *mut *mut c_void) -> Status;
type StreamPushFn = unsafe extern "C" fn(*mut c_void, *const f32, usize, i32) -> Status;
type StreamFinishFn = unsafe extern "C" fn(*mut c_void) -> Status;
type StreamNextFn = unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> Status;
type StreamCloseFn = unsafe extern "C" fn(*mut c_void);
type ResultTranscriptFn = unsafe extern "C" fn(*const c_void, usize) -> *const c_char;
type ResultIsFinalFn = unsafe extern "C" fn(*const c_void) -> bool;
type ResultWordCountFn = unsafe extern "C" fn(*const c_void, usize) -> usize;
type ResultWordSpeakerFn = unsafe extern "C" fn(*const c_void, usize, usize) -> i32;
type ResultDestroyFn = unsafe extern "C" fn(*mut c_void);
type LastErrorFn = unsafe extern "C" fn() -> *const c_char;

#[derive(Clone, Copy)]
struct Fns {
    create: CreateFn,
    destroy: DestroyFn,
    options_default: OptionsDefaultFn,
    streaming_recognize: StreamingRecognizeFn,
    push: StreamPushFn,
    finish: StreamFinishFn,
    next: StreamNextFn,
    close: StreamCloseFn,
    transcript: ResultTranscriptFn,
    is_final: ResultIsFinalFn,
    word_count: ResultWordCountFn,
    word_speaker: ResultWordSpeakerFn,
    result_destroy: ResultDestroyFn,
    last_error: LastErrorFn,
}

unsafe fn symbol<T: Copy>(lib: *mut c_void, name: &str) -> Result<T, String> {
    let n = CString::new(name).unwrap();
    let p = GetProcAddress(lib, n.as_ptr() as *const u8)
        .ok_or_else(|| format!("Neo: в DLL нет функции {name}"))?;
    Ok(std::mem::transmute_copy(&p))
}

fn cstr(s: &str) -> Result<CString, String> {
    CString::new(s).map_err(|e| format!("Neo: плохой путь: {e}"))
}

fn last_error(f: &Fns) -> String {
    unsafe {
        let p = (f.last_error)();
        if p.is_null() {
            return "неизвестная ошибка Neo".into();
        }
        CStr::from_ptr(p).to_string_lossy().into_owned()
    }
}

// ── Paths ──────────────────────────────────────────────────────────────

fn neo_root() -> PathBuf {
    settings::exe_dir().join("engine").join("neo")
}

fn runtime_dll(device: &str) -> Result<PathBuf, String> {
    let sub = if device == "cpu" { "cpu" } else { "cuda" };
    let p = neo_root()
        .join("bin")
        .join(sub)
        .join("bin")
        // The C ABI lives in the small shim DLL, not in the big C++ core DLL.
        .join("nemo_speech_asr_c.dll");
    if p.exists() {
        Ok(p)
    } else {
        Err(format!("Не найден рантайм Neo: {}", p.display()))
    }
}

fn asr_model_path(name: &str) -> Result<PathBuf, String> {
    let p = neo_root().join("live").join(name);
    if p.exists() {
        Ok(p)
    } else {
        Err(format!("Не найдена модель Live: {}", p.display()))
    }
}

fn diar_model_path(name: &str) -> Result<PathBuf, String> {
    let p = neo_root().join("diarize").join(name);
    if p.exists() {
        Ok(p)
    } else {
        Err(format!("Не найдена модель диаризации: {}", p.display()))
    }
}

/// Same resolution the header GPU/CPU chip uses: explicit setting wins, "auto"
/// follows detected NVIDIA hardware + the CUDA addon. No separate device knob
/// exists in the new UI any more.
fn active_device() -> String {
    let s = settings::load_settings();
    match s.device.as_str() {
        "cpu" => "cpu".into(),
        "cuda" => "cuda".into(),
        _ => {
            if state::detect_gpu().is_nvidia() && crate::provision::cuda_ready() {
                "cuda".into()
            } else {
                "cpu".into()
            }
        }
    }
}

/// Free Google Translate endpoint — the same one engine/translate.py uses.
/// Used only by the new Nemotron paths; the old Whisper pipeline is untouched.
fn google_translate(text: &str, target: &str, source: &str) -> Result<String, String> {
    if text.trim().is_empty() {
        return Ok(String::new());
    }
    let resp = ureq::get("https://translate.googleapis.com/translate_a/single")
        .query("client", "dict-chrome-ex")
        .query("sl", if source.is_empty() { "auto" } else { source })
        .query("tl", target)
        .query("dt", "t")
        .query("q", text)
        .set("User-Agent", "Mozilla/5.0")
        .timeout(Duration::from_secs(20))
        .call()
        .map_err(|e| format!("перевод недоступен: {e}"))?;
    let data: serde_json::Value = resp
        .into_json()
        .map_err(|e| format!("перевод: плохой ответ: {e}"))?;
    let mut parts = Vec::new();
    if let Some(chunks) = data.get(0).and_then(|v| v.as_array()) {
        for chunk in chunks {
            if let Some(s) = chunk.get(0).and_then(|v| v.as_str()) {
                parts.push(s.to_string());
            }
        }
    }
    if parts.is_empty() {
        if let Some(s) = data.get(0).and_then(|v| v.as_str()) {
            return Ok(s.to_string());
        }
        return Err("перевод: пустой результат".into());
    }
    Ok(parts.concat())
}

// ── Recognizer / stream wrappers ───────────────────────────────────────

struct Asr {
    lib: *mut c_void,
    rec: *mut c_void,
    f: Fns,
}

impl Asr {
    fn new(device: &str, model: &Path, diar: Option<&Path>) -> Result<Self, String> {
        let dll = runtime_dll(device)?;
        let wide: Vec<u16> = OsStr::new(&dll)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // LOAD_WITH_ALTERED_SEARCH_PATH: find cublas/ggml next to this DLL.
        let lib = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), 0x8) };
        if lib.is_null() {
            return Err(format!(
                "Не удалось загрузить {} (нужны DLL из того же каталога)",
                dll.display()
            ));
        }
        let f = unsafe {
            Fns {
                create: symbol(lib, "nemo_speech_asr_create")?,
                destroy: symbol(lib, "nemo_speech_asr_destroy")?,
                options_default: symbol(lib, "nemo_speech_asr_recognition_options_default")?,
                streaming_recognize: symbol(lib, "nemo_speech_asr_streaming_recognize")?,
                push: symbol(lib, "nemo_speech_asr_stream_push_f32")?,
                finish: symbol(lib, "nemo_speech_asr_stream_finish")?,
                next: symbol(lib, "nemo_speech_asr_stream_next")?,
                close: symbol(lib, "nemo_speech_asr_stream_close")?,
                transcript: symbol(lib, "nemo_speech_asr_result_transcript")?,
                is_final: symbol(lib, "nemo_speech_asr_result_is_final")?,
                word_count: symbol(lib, "nemo_speech_asr_result_word_count")?,
                word_speaker: symbol(lib, "nemo_speech_asr_result_word_speaker_tag")?,
                result_destroy: symbol(lib, "nemo_speech_asr_result_destroy")?,
                last_error: symbol(lib, "nemo_speech_asr_last_error")?,
            }
        };
        let model_s = cstr(&model.to_string_lossy())?;
        let backend = BackendConfig {
            size: std::mem::size_of::<BackendConfig>(),
            gpu: if device == "cpu" { -1 } else { 0 },
        };
        let model_cfg = ModelConfig {
            size: std::mem::size_of::<ModelConfig>(),
            path: model_s.as_ptr(),
            name: std::ptr::null(),
        };
        let endpointing = EndpointingConfig {
            size: std::mem::size_of::<EndpointingConfig>(),
            enable: true,
            vad_based: false,
            stop_history_eou_ms: 800,
        };
        let diar_cfg = match diar {
            Some(p) => {
                let s = cstr(&p.to_string_lossy())?;
                Some((
                    DiarConfig {
                        size: std::mem::size_of::<DiarConfig>(),
                        model_path: s.as_ptr(),
                        chunk_frames: 0,
                        right_context_frames: 0,
                        left_context_frames: -1, // negative = model default
                        fifo_frames: 0,
                        spkcache_frames: 0,
                        update_period_frames: 0,
                    },
                    s,
                ))
            }
            None => None,
        };
        let cfg = RecognizerConfig {
            size: std::mem::size_of::<RecognizerConfig>(),
            backend: &backend,
            model: &model_cfg,
            streaming: std::ptr::null(),
            decoder: std::ptr::null(),
            vad: std::ptr::null(),
            endpointing: &endpointing,
            postproc: std::ptr::null(),
            diar: diar_cfg
                .as_ref()
                .map(|(c, _)| c as *const DiarConfig)
                .unwrap_or(std::ptr::null()),
            batching: std::ptr::null(),
            salm: std::ptr::null(),
        };
        let mut rec: *mut c_void = std::ptr::null_mut();
        let st = unsafe { (f.create)(&cfg, &mut rec) };
        if st != OK || rec.is_null() {
            let msg = last_error(&f);
            unsafe {
                FreeLibrary(lib);
            }
            return Err(format!("Не удалось создать распознаватель Neo: {msg}"));
        }
        Ok(Self { lib, rec, f })
    }

    fn stream(&self, language: &str, diarize: bool) -> Result<Stream, String> {
        let lang = cstr(language)?;
        let mut opts = unsafe { (self.f.options_default)() };
        opts.language_code = lang.as_ptr();
        // The C API returns the *cumulative* current utterance in both interim
        // and final results (see asr.h + NVIDIA's transcribe_live.cpp). We
        // request interims and render them as a replaceable preview; only
        // is_final results are committed to the transcript.
        opts.interim_results = true;
        opts.enable_automatic_punctuation = true;
        opts.enable_word_time_offsets = diarize;
        opts.enable_speaker_diarization = diarize;
        opts.stop_history_eou_ms = 800;
        let mut handle: *mut c_void = std::ptr::null_mut();
        let st = unsafe { (self.f.streaming_recognize)(self.rec, &opts, &mut handle) };
        if st != OK || handle.is_null() {
            return Err(format!(
                "Не удалось открыть поток Neo: {}",
                last_error(&self.f)
            ));
        }
        Ok(Stream {
            f: self.f,
            handle,
            _lang: lang,
        })
    }
}

impl Drop for Asr {
    fn drop(&mut self) {
        unsafe {
            if !self.rec.is_null() {
                (self.f.destroy)(self.rec);
            }
            FreeLibrary(self.lib);
        }
    }
}

struct Piece {
    text: String,
    speaker: i32,
    /// true = final transcript of the utterance; false = cumulative interim
    /// transcript that may be replaced by a newer one before the final.
    is_final: bool,
}

struct Stream {
    f: Fns,
    handle: *mut c_void,
    _lang: CString,
}

impl Stream {
    fn push(&self, pcm: &[i16]) -> Result<(), String> {
        if pcm.is_empty() {
            return Ok(());
        }
        let f32s: Vec<f32> = pcm.iter().map(|&s| s as f32 / 32768.0).collect();
        let st = unsafe { (self.f.push)(self.handle, f32s.as_ptr(), f32s.len(), 16_000) };
        if st != OK {
            return Err(format!("Neo push: {}", last_error(&self.f)));
        }
        Ok(())
    }

    fn finish(&self) -> Result<(), String> {
        let st = unsafe { (self.f.finish)(self.handle) };
        if st != OK {
            return Err(format!("Neo finish: {}", last_error(&self.f)));
        }
        Ok(())
    }

    fn next(&mut self) -> Result<Option<Piece>, String> {
        let mut out: *mut c_void = std::ptr::null_mut();
        let st = unsafe { (self.f.next)(self.handle, &mut out) };
        if st != OK {
            return Err(format!("Neo next: {}", last_error(&self.f)));
        }
        if out.is_null() {
            return Ok(None);
        }
        let piece = unsafe {
            let p = (self.f.transcript)(out, 0);
            let text = if p.is_null() {
                String::new()
            } else {
                CStr::from_ptr(p).to_string_lossy().into_owned()
            };
            let is_final = (self.f.is_final)(out);
            let speaker = {
                let n = (self.f.word_count)(out, 0);
                if n == 0 {
                    0
                } else {
                    (self.f.word_speaker)(out, 0, n - 1)
                }
            };
            (self.f.result_destroy)(out);
            Piece {
                text,
                speaker,
                is_final,
            }
        };
        Ok(Some(piece))
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        unsafe {
            if !self.handle.is_null() {
                (self.f.close)(self.handle);
            }
        }
    }
}

// ── Live session ───────────────────────────────────────────────────────

pub struct ActiveNeoLive {
    pub stop: Arc<AtomicBool>,
}

pub fn start_neo_live(app: &AppHandle, mic: String, language: String) -> Result<(), String> {
    let model = {
        let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();
        let model = state.settings.lock().unwrap().neo_model.clone();
        model
    };
    start_neo_live_with_options(app, mic, language, model, None, None)
}

/// Full-parameter Nemotron Live start used by the local API.
pub fn start_neo_live_with_options(
    app: &AppHandle,
    mic: String,
    language: String,
    model: String,
    pause_sec: Option<f64>,
    paragraph: Option<bool>,
) -> Result<(), String> {
    let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();
    let source = {
        let s = state.settings.lock().unwrap();
        if mic.trim().is_empty() {
            s.live_mic.clone()
        } else {
            mic
        }
    };
    {
        let mut neo = state.neo_live.lock().unwrap();
        if neo.is_some() {
            return Ok(());
        }
        if state.live.lock().unwrap().is_some() {
            return Err("Сначала остановите обычный Live".into());
        }
        if state.is_recording() {
            return Err("Сначала остановите обычную запись с микрофона".into());
        }
        *neo = Some(ActiveNeoLive {
            stop: Arc::new(AtomicBool::new(false)),
        });
        state.live_text.lock().unwrap().clear();
        state.live_reset.store(false, Ordering::SeqCst);
        state.live_block_hotkeys.store(true, Ordering::SeqCst);
    }
    // Make the loading stage visible immediately: Stop must be available while
    // the 700 MB model is being created, and the UI must not say «listening».
    let _ = app.emit(
        "live-state",
        json!({"active": true, "phase": "starting", "engine": "nemotron"}),
    );
    let (device, model, pause, paragraph) = {
        let s = state.settings.lock().unwrap();
        (
            active_device(),
            model,
            pause_sec.unwrap_or(s.live_pause_sec).max(0.2),
            paragraph.unwrap_or(s.live_paragraph),
        )
    };
    // Live never splits voices — that is a separate file-only subprogram.
    let diarize = false;
    // "Авто" maps to Russian for this streaming model (its language_code
    // expects a concrete ISO code, not "auto").
    let language = if language.is_empty() || language == "auto" {
        "ru".to_string()
    } else {
        language
    };
    let stop = state.neo_live.lock().unwrap().as_ref().unwrap().stop.clone();
    let st2 = state.clone();
    let ap2 = app.clone();
    std::thread::spawn(move || {
        neo_live_thread(st2, ap2, source, device, diarize, model, language, pause, paragraph, stop);
    });
    Ok(())
}

pub fn stop_neo_live(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    if let Some(neo) = state.neo_live.lock().unwrap().as_ref() {
        neo.stop.store(true, Ordering::SeqCst);
    }
    state.live_block_hotkeys.store(false, Ordering::SeqCst);
    // Keep the button in «Stop» mode until the recognition thread really ends;
    // otherwise it flips back to «Start» while the stream is still flushing.
    let _ = app.emit("live-state", json!({"active": true, "phase": "stopping", "engine": "nemotron"}));
}

/// «Clear text» may happen while an interim preview is on screen. Drop both
/// the committed text and the preview so the next result starts from scratch.
fn honor_live_reset(app: &AppHandle, state: &AppState, full: &mut String, preview: &mut String) {
    if state.live_reset.swap(false, Ordering::SeqCst) {
        full.clear();
        preview.clear();
        let _ = app.emit("live-text", json!({"text": "", "delta": ""}));
    }
}

/// Render committed finals plus the current cumulative interim as a preview.
/// The preview is *not* written to `live_text`, so copy/save always use finals.
fn live_display(committed: &str, preview: &str, hard_break: bool) -> String {
    if preview.is_empty() {
        return committed.to_string();
    }
    let mut out = committed.to_string();
    if !out.is_empty() {
        if hard_break {
            if !out.ends_with("\n\n") {
                out.push_str("\n\n");
            }
        } else if !out.ends_with(' ') && !out.ends_with('\n') {
            out.push(' ');
        }
    }
    out.push_str(preview);
    out
}

/// One streaming result. `is_final=false` is the cumulative current utterance:
/// replace the preview. `is_final=true` is the completed utterance: commit it
/// once and clear the preview. This is the contract documented in `asr.h` and
/// used by NVIDIA's `examples/transcribe_live.cpp`.
fn handle_neo_result(
    app: &AppHandle,
    state: &Arc<AppState>,
    full: &mut String,
    preview: &mut String,
    piece: Piece,
    hard_break: bool,
    diarize: bool,
    last_speaker: &mut i32,
) {
    honor_live_reset(app, state, full, preview);
    let text = piece.text.trim();

    if !piece.is_final {
        if !text.is_empty() && preview != text {
            preview.clear();
            preview.push_str(text);
            let display = live_display(full, preview, hard_break);
            let _ = app.emit("live-text", json!({"text": display, "delta": ""}));
        }
        return;
    }

    preview.clear();
    let mut out = text.to_string();
    if diarize && piece.speaker > 0 && piece.speaker != *last_speaker {
        out = format!("Спикер {}: {}", piece.speaker, out);
        *last_speaker = piece.speaker;
    }
    if out.trim().is_empty() {
        // An empty final still ends the preview (e.g. an empty forced EOU).
        let _ = app.emit("live-text", json!({"text": full.clone(), "delta": ""}));
        return;
    }
    state::append_live_sentence(app, state, full, &out, hard_break);
}

fn neo_live_thread(
    state: Arc<AppState>,
    app: AppHandle,
    source: String,
    device: String,
    diarize: bool,
    model: String,
    language: String,
    pause: f64,
    paragraph: bool,
    stop: Arc<AtomicBool>,
) {
    let result = (|| -> Result<(), String> {
        // Same source semantics as the old Live tab: default mic, a named mic,
        // WASAPI loopback (system audio), or mic + loopback together.
        let system = source == "__system__";
        let both = source == "__both__";
        let mic_name = if system || both { "" } else { source.as_str() };
        let capture = Arc::new(Mutex::new(CaptureState::default()));
        let _recorder = if system {
            None
        } else {
            Some(
                audio::start_recorder(
                    if mic_name.is_empty() { None } else { Some(mic_name) },
                    capture.clone(),
                )
                .map_err(|e| format!("микрофон недоступен: {e}"))?,
            )
        };
        let _loopback = if system || both {
            Some(audio_loopback_guard(capture.clone())?)
        } else {
            None
        };

        let model_path = asr_model_path(&model)?;
        let diar_path = if diarize {
            Some(diar_model_path("Nemotron-3-Diarization.q8_0.gguf")?)
        } else {
            None
        };
        let asr = Asr::new(&device, &model_path, diar_path.as_deref())?;
        let mut stream = asr.stream(&language, diarize)?;

        let _ = app.emit(
            "live-state",
            json!({"active": true, "phase": "listening", "engine": "nemotron"}),
        );
        let mut full = String::new();
        let mut preview = String::new();
        let mut last_voice = std::time::Instant::now();
        let mut last_speaker: i32 = 0;
        while !stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(100));
            let chunk = {
                let mut c = capture.lock().unwrap();
                std::mem::take(&mut c.pcm16)
            };
            if !chunk.is_empty() {
                last_voice = std::time::Instant::now();
                stream.push(&chunk)?;
            }
            loop {
                match stream.next()? {
                    None => break,
                    Some(piece) => {
                        let hard = paragraph && last_voice.elapsed().as_secs_f64() >= pause;
                        handle_neo_result(
                            &app,
                            &state,
                            &mut full,
                            &mut preview,
                            piece,
                            hard,
                            diarize,
                            &mut last_speaker,
                        );
                    }
                }
            }
        }
        stream.finish()?;
        loop {
            match stream.next()? {
                None => break,
                Some(piece) => handle_neo_result(
                    &app,
                    &state,
                    &mut full,
                    &mut preview,
                    piece,
                    false,
                    diarize,
                    &mut last_speaker,
                ),
            }
        }
        Ok(())
    })();
    // Whatever happened (stop or error), drop a preview that was never
    // committed. The authoritative text is what copy/save must see.
    let committed = state.live_text.lock().unwrap().clone();
    let _ = app.emit("live-text", json!({"text": committed, "delta": ""}));
    state.live_block_hotkeys.store(false, Ordering::SeqCst);
    if let Err(e) = result {
        let _ = app.emit(
            "live-state",
            json!({"active": false, "phase": "error", "error": e}),
        );
    } else {
        let _ = app.emit("live-state", json!({"active": false, "phase": "idle"}));
    }
    let mut neo = state.neo_live.lock().unwrap();
    *neo = None;
}

fn audio_loopback_guard(
    capture: Arc<Mutex<CaptureState>>,
) -> Result<crate::audio_loopback::LoopbackGuard, String> {
    crate::audio_loopback::start_loopback(capture)
}

// ── File diarization (CLI is fine: not latency-critical) ───────────────

static DIARIZE_CANCEL_ALL: AtomicBool = AtomicBool::new(false);
static DIARIZE_CANCEL_FILE: Mutex<Option<String>> = Mutex::new(None);

pub fn cancel_diarize_all() {
    DIARIZE_CANCEL_ALL.store(true, Ordering::SeqCst);
}

pub fn cancel_diarize_file(file: String) {
    *DIARIZE_CANCEL_FILE.lock().unwrap() = Some(file);
}

fn reset_diarize_cancel() {
    DIARIZE_CANCEL_ALL.store(false, Ordering::SeqCst);
    *DIARIZE_CANCEL_FILE.lock().unwrap() = None;
}

fn diarize_cancelled(file: &str) -> bool {
    if DIARIZE_CANCEL_ALL.load(Ordering::SeqCst) {
        return true;
    }
    // A per-file request is one-shot: consuming it here prevents the next
    // file in the batch from being cancelled by the same click.
    let mut guard = DIARIZE_CANCEL_FILE.lock().unwrap();
    if guard.as_deref() == Some(file) {
        *guard = None;
        true
    } else {
        false
    }
}

/// Same as `Command::output()` but polls the child so a running file can be
/// cancelled without freezing the UI or leaving an orphan CLI process.
fn diarize_run(mut cmd: Command, file: &str) -> Result<std::process::Output, String> {
    use std::io::Read;
    use std::process::Stdio;

    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("Не удалось запустить диаризацию: {e}"))?;
    loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|e| format!("Не удалось дождаться диаризации: {e}"))?
        {
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            if let Some(mut out) = child.stdout.take() {
                let _ = out.read_to_end(&mut stdout);
            }
            if let Some(mut err) = child.stderr.take() {
                let _ = err.read_to_end(&mut stderr);
            }
            return Ok(std::process::Output { status, stdout, stderr });
        }
        if diarize_cancelled(file) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Cancelled".into());
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

pub fn diarize_file(path: &str) -> Result<String, String> {
    let device = active_device();
    let root = neo_root();
    let exe = root.join("bin").join(&device).join("bin").join("nemo-speech.exe");
    let s = settings::load_settings();
    let asr = asr_model_path(&s.diarize_asr_model)?;
    let diar = diar_model_path(&s.diarize_model)?;
    if !exe.exists() {
        return Err(format!("Не найден nemo-speech: {}", exe.display()));
    }
    let mut cmd = Command::new(exe);
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW — no console flash
    cmd.arg("transcribe")
        .arg(path)
        .arg("--model")
        .arg(asr)
        .arg("--diar-model")
        .arg(diar)
        .arg("--device")
        .arg(device)
        .arg("-l")
        .arg("ru")
        .arg("--format")
        .arg("text");
    let out = cmd
        .output()
        .map_err(|e| format!("Не удалось запустить диаризацию: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Public helper for the Live tab: translate copied/saved text without
/// involving the old Python path.
pub fn translate_text(text: &str, target: &str, source: &str) -> Result<String, String> {
    google_translate(text, target, source)
}

/// Batch version used by the «По голосам» tab. It runs the bundled runtime,
/// writes one result file per input and reports per-file progress with the same
/// event name shape the file view already understands.
pub fn diarize_files(
    app: &AppHandle,
    files: &[String],
    output_dir: &str,
    format: &str,
    language: &str,
    translate: bool,
    translate_to: &str,
    asr_model: &str,
    diar_model: &str,
    output_names: Option<&[String]>,
    keep_original: bool,
    speaker_names: Option<&[String]>,
) -> Result<Vec<Vec<crate::subtitles::Segment>>, String> {
    // GigaAM uses the second runtime (transcribe.cpp) and the bundled engine
    // script. Everything after this call — cancellation, progress, file names,
    // translation, speaker renaming — is shared with the Neo path below.
    if asr_model == GIGAAM_ASR_MODEL {
        return diarize_files_gigaam(
            app, files, output_dir, format, language, translate, translate_to,
            output_names, keep_original, speaker_names,
        );
    }
    let device = active_device();
    let root = neo_root();
    let exe = root.join("bin").join(&device).join("bin").join("nemo-speech.exe");
    let asr = asr_model_path(asr_model)?;
    let diar = diar_model_path(diar_model)?;
    if !exe.exists() {
        return Err(format!("Не найден nemo-speech: {}", exe.display()));
    }
    let lang = if language.is_empty() || language == "auto" {
        "ru"
    } else {
        language
    };
    let ext = if crate::subtitles::is_subtitle(format) {
        crate::subtitles::extension(format)
    } else if format == "md" {
        "md"
    } else {
        "txt"
    };
    let total = files.len();
    // The UI claims names before starting (empty placeholder on disk), so no
    // collision resolution is needed here — re-checking would bump our own
    // placeholder and leave it empty.

    reset_diarize_cancel();
    let mut all_segments: Vec<Vec<crate::subtitles::Segment>> = Vec::new();

    for (i, file) in files.iter().enumerate() {
        let name = Path::new(file)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| file.clone());
        if diarize_cancelled(&name) {
            let _ = app.emit(
                "diarize-progress",
                json!({"index": i, "total": total, "file": &name, "phase": "error", "error": "Cancelled"}),
            );
            all_segments.push(Vec::new());
            continue;
        }
        let _ = app.emit(
            "diarize-progress",
            json!({"index": i, "total": total, "file": &name, "phase": "transcribing"}),
        );

        let result = (|| -> Result<DiarResult, String> {
            let file_t0 = std::time::Instant::now();
            let out_stem = state::output_stem_for(file, output_names, i);
            // WAV can go straight into the runtime; everything else is decoded
            // with the already-provisioned ffmpeg into a 16 kHz mono temp wav.
            let wav = if file.to_lowercase().ends_with(".wav") {
                PathBuf::from(file)
            } else {
                let ffmpeg = crate::ffmpeg::ensure(app)?;
                let tmp = settings::temp_dir().join(format!(
                    "neo_diar_{}_{}.wav",
                    std::process::id(),
                    i
                ));
                let mut cmd = Command::new(ffmpeg);
                cmd.creation_flags(0x0800_0000);
                cmd.arg("-y").arg("-i").arg(file).arg("-ar").arg("16000")
                    .arg("-ac").arg("1").arg("-c:a").arg("pcm_s16le").arg(&tmp);
                let out = cmd.output().map_err(|e| format!("ffmpeg: {e}"))?;
                if !out.status.success() {
                    return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
                }
                tmp
            };
            // A cheap duration from the WAV we already have feeds the same
            // batch ETA calculation the «Распознать из файла» tab uses.
            let _ = app.emit(
                "diarize-progress",
                json!({"index": i, "total": total, "file": &name,
                       "phase": "transcribing", "duration_s": wav_duration(&wav)}),
            );
            let subtitle = crate::subtitles::is_subtitle(format);
            let mut cmd = Command::new(&exe);
            cmd.creation_flags(0x0800_0000);
            cmd.arg("transcribe")
                .arg(&wav)
                .arg("--model").arg(&asr)
                .arg("--diar-model").arg(&diar)
                .arg("--device").arg(&device)
                .arg("-l").arg(lang)
                .arg("--format").arg(if subtitle { "json" } else { "text" });
            if subtitle {
                // The speaker-labelled words are the only honest source of
                // cue timings here; no timing is synthesized from the text.
                cmd.arg("--word-times");
            }
            let asr_t0 = std::time::Instant::now();
            let out = diarize_run(cmd, &name)?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
            }
            if diarize_cancelled(&name) {
                return Err("Cancelled".into());
            }
            let asr_s = asr_t0.elapsed().as_secs_f64();
            let stdout = String::from_utf8_lossy(&out.stdout);
            let (sub_segments, raw_text) = if subtitle {
                let root = crate::subtitles::parse_nemo_json(&stdout)?;
                let cues = crate::subtitles::parse_nemo_words(&root);
                let text = cues.iter().map(|s| s.text.clone()).collect::<Vec<_>>().join("\n\n");
                (cues, text)
            } else {
                (Vec::new(), stdout.trim().to_string())
            };
            // Keep a copy for the API before the cues move into the subtitle body.
            let api_segments = sub_segments.clone();
            let speakers = if subtitle {
                let mut ids: Vec<String> = sub_segments.iter()
                    .filter_map(|s| s.speaker.clone()).collect();
                ids.sort(); ids.dedup(); ids.len().max(1)
            } else {
                count_speakers(&raw_text)
            };
            // Rename only line-leading labels, before translation, so the
            // translated file keeps the same speaker names.
            let source_text = if subtitle {
                String::new()
            } else {
                apply_speaker_names(&raw_text, speaker_names)
            };
            let mut text = source_text.clone();
            let (body, original_body, translated, translate_s) = if subtitle {
                subtitle_bodies(
                    sub_segments, format, speaker_names, translate, translate_to, lang,
                )?
            } else {
                let mut translate_s = 0.0;
                let translated = if translate {
                    let tr_t0 = std::time::Instant::now();
                    text = google_translate(&text, translate_to, lang)?;
                    translate_s = tr_t0.elapsed().as_secs_f64();
                    !text.trim().is_empty()
                } else {
                    false
                };
                let body = if format == "md" {
                    format!("# {}\n\n{}\n", out_stem, text)
                } else {
                    format!("{}\n", text)
                };
                let original_body = if format == "md" {
                    format!("# {}\n\n{}\n", out_stem, source_text)
                } else {
                    format!("{}\n", source_text)
                };
                (body, original_body, translated, translate_s)
            };
            let _ = std::fs::create_dir_all(output_dir);
            let out_path = if translated {
                let primary = Path::new(output_dir).join(format!("translated_{}.{}", out_stem, ext));
                std::fs::write(&primary, &body)
                    .map_err(|e| format!("Не удалось записать результат: {e}"))?;
                if keep_original && (subtitle || source_text.trim() != text.trim()) {
                    std::fs::write(
                        Path::new(output_dir).join(format!("{}.{}", out_stem, ext)),
                        original_body,
                    )
                    .map_err(|e| format!("Не удалось сохранить оригинал: {e}"))?;
                }
                primary
            } else {
                let p = Path::new(output_dir).join(format!("{}.{}", out_stem, ext));
                std::fs::write(&p, &body)
                    .map_err(|e| format!("Не удалось записать результат: {e}"))?;
                p
            };
            Ok(DiarResult {
                output: out_path.to_string_lossy().to_string(),
                chars: if subtitle { body.chars().count() } else { text.chars().count() },
                language: lang.to_string(),
                duration_s: file_t0.elapsed().as_secs_f64(),
                asr_s,
                translate_to: if translated { translate_to.to_string() } else { String::new() },
                translate_s,
                model: asr_model.to_string(),
                diar_model: diar_model.to_string(),
                speakers,
                segments: api_segments,
            })
        })();

        match result {
            Ok(r) => {
                all_segments.push(r.segments);
                let _ = app.emit(
                    "diarize-progress",
                    json!({"index": i, "total": total, "file": &name, "phase": "done",
                           "output": r.output, "chars": r.chars, "language": r.language,
                           "duration_s": r.duration_s, "asr_s": r.asr_s,
                           "translate_to": r.translate_to, "translate_s": r.translate_s,
                           "model": r.model, "diar_model": r.diar_model, "speakers": r.speakers}),
                );
            }
            Err(e) => {
                all_segments.push(Vec::new());
                let _ = app.emit(
                    "diarize-progress",
                    json!({"index": i, "total": total, "file": &name, "phase": "error", "error": e}),
                );
            }
        }
    }
    let _ = app.emit("diarize-progress", json!({"phase": "all_done"}));
    Ok(all_segments)
}

/// «По голосам» with GigaAM-v3 as the text model. The ASR and the diarizer both
/// run in the second runtime (transcribe.cpp) inside the bundled Python engine;
/// the module catalog guarantees their files are present (auto-download).
fn diarize_files_gigaam(
    app: &AppHandle,
    files: &[String],
    output_dir: &str,
    format: &str,
    language: &str,
    translate: bool,
    translate_to: &str,
    output_names: Option<&[String]>,
    keep_original: bool,
    speaker_names: Option<&[String]>,
) -> Result<Vec<Vec<crate::subtitles::Segment>>, String> {
    // Missing modules are downloaded here with progress events. A failure is a
    // hard error with an explicit message — never a silent fallback to Parakeet.
    crate::modules::ensure_sync(
        app,
        &["gigaam-v3", "sortformer-v21", "transcribe-runtime"],
    )?;
    let asr = crate::modules::module_path("gigaam-v3")?;
    let diar = crate::modules::module_path("sortformer-v21")?;
    let python = {
        let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();
        let synced = state.python_path.lock().unwrap().clone();
        match synced {
            Some(p) if p.exists() => p,
            _ => state::resolve_python_fallback(),
        }
    };

    let lang = if language.is_empty() || language == "auto" {
        "ru"
    } else {
        language
    };
    let ext = if crate::subtitles::is_subtitle(format) {
        crate::subtitles::extension(format)
    } else if format == "md" {
        "md"
    } else {
        "txt"
    };
    let total = files.len();
    reset_diarize_cancel();
    let mut all_segments: Vec<Vec<crate::subtitles::Segment>> = Vec::new();

    for (i, file) in files.iter().enumerate() {
        let name = Path::new(file)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| file.clone());
        if diarize_cancelled(&name) {
            let _ = app.emit(
                "diarize-progress",
                json!({"index": i, "total": total, "file": &name, "phase": "error", "error": "Cancelled"}),
            );
            all_segments.push(Vec::new());
            continue;
        }
        let _ = app.emit(
            "diarize-progress",
            json!({"index": i, "total": total, "file": &name, "phase": "transcribing"}),
        );

        let result = (|| -> Result<DiarResult, String> {
            let file_t0 = std::time::Instant::now();
            let out_stem = state::output_stem_for(file, output_names, i);
            let wav = if file.to_lowercase().ends_with(".wav") {
                PathBuf::from(file)
            } else {
                let ffmpeg = crate::ffmpeg::ensure(app)?;
                let tmp = settings::temp_dir().join(format!(
                    "neo_diar_gigaam_{}_{}.wav",
                    std::process::id(),
                    i
                ));
                let mut cmd = Command::new(ffmpeg);
                cmd.creation_flags(0x0800_0000);
                cmd.arg("-y").arg("-i").arg(file).arg("-ar").arg("16000")
                    .arg("-ac").arg("1").arg("-c:a").arg("pcm_s16le").arg(&tmp);
                let out = cmd.output().map_err(|e| format!("ffmpeg: {e}"))?;
                if !out.status.success() {
                    return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
                }
                tmp
            };
            let _ = app.emit(
                "diarize-progress",
                json!({"index": i, "total": total, "file": &name,
                       "phase": "transcribing", "duration_s": wav_duration(&wav)}),
            );

            let mut cmd =
                state::file_transcribe_command("--diarize-gigaam", "diarize_gigaam.py", &python);
            cmd.creation_flags(0x0800_0000);
            cmd.arg("--asr-model").arg(&asr)
                .arg("--diar-model").arg(&diar)
                .arg("--audio").arg(&wav)
                .arg("--language").arg(lang);
            let asr_t0 = std::time::Instant::now();
            let out = diarize_run(cmd, &name)?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
            }
            if diarize_cancelled(&name) {
                return Err("Cancelled".into());
            }
            let asr_s = asr_t0.elapsed().as_secs_f64();
            let subtitle = crate::subtitles::is_subtitle(format);
            let (meta, raw_segments, raw_text) =
                split_whisper_segments(&String::from_utf8_lossy(&out.stdout));
            let raw_text = raw_text.trim().to_string();
            // The engine emits real cues even for text output. Keep them for
            // the API instead of parsing an SRT file back into timestamps.
            let all_cues = crate::subtitles::parse_segments(&raw_segments.unwrap_or_default());
            let detected_lang = meta
                .as_ref()
                .and_then(|m| m.get("language"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(lang)
                .to_string();
            let speakers = meta
                .as_ref()
                .and_then(|m| m.get("speakers"))
                .and_then(|v| v.as_u64())
                .map(|v| v as usize)
                .unwrap_or_else(|| count_speakers(&raw_text));
            let meta_asr_s = meta
                .as_ref()
                .and_then(|m| m.get("asr_s"))
                .and_then(|v| v.as_f64())
                .unwrap_or(asr_s);
            let source_text = if subtitle {
                String::new()
            } else {
                apply_speaker_names(&raw_text, speaker_names)
            };
            let mut text = source_text.clone();
            let (body, original_body, translated, translate_s) = if subtitle {
                let cues = all_cues.clone();
                text = cues.iter().map(|s| s.text.clone()).collect::<Vec<_>>().join("\n\n");
                subtitle_bodies(
                    cues, format, speaker_names, translate, translate_to, &detected_lang,
                )?
            } else {
                let mut translate_s = 0.0;
                let translated = if translate {
                    let tr_t0 = std::time::Instant::now();
                    text = google_translate(&text, translate_to, &detected_lang)?;
                    translate_s = tr_t0.elapsed().as_secs_f64();
                    !text.trim().is_empty()
                } else {
                    false
                };
                let body = if format == "md" {
                    format!("# {}\n\n{}\n", out_stem, text)
                } else {
                    format!("{}\n", text)
                };
                let original_body = if format == "md" {
                    format!("# {}\n\n{}\n", out_stem, source_text)
                } else {
                    format!("{}\n", source_text)
                };
                (body, original_body, translated, translate_s)
            };
            let _ = std::fs::create_dir_all(output_dir);
            let out_path = if translated {
                let primary = Path::new(output_dir).join(format!("translated_{}.{}", out_stem, ext));
                std::fs::write(&primary, &body)
                    .map_err(|e| format!("Не удалось записать результат: {e}"))?;
                if keep_original && (subtitle || source_text.trim() != text.trim()) {
                    std::fs::write(
                        Path::new(output_dir).join(format!("{}.{}", out_stem, ext)),
                        original_body,
                    )
                    .map_err(|e| format!("Не удалось сохранить оригинал: {e}"))?;
                }
                primary
            } else {
                let p = Path::new(output_dir).join(format!("{}.{}", out_stem, ext));
                std::fs::write(&p, &body)
                    .map_err(|e| format!("Не удалось записать результат: {e}"))?;
                p
            };
            Ok(DiarResult {
                output: out_path.to_string_lossy().to_string(),
                chars: if subtitle { body.chars().count() } else { text.chars().count() },
                language: detected_lang,
                duration_s: file_t0.elapsed().as_secs_f64(),
                asr_s: meta_asr_s,
                translate_to: if translated { translate_to.to_string() } else { String::new() },
                translate_s,
                model: GIGAAM_ASR_MODEL.to_string(),
                diar_model: "diar_streaming_sortformer_4spk-v2.1-Q8_0.gguf".to_string(),
                speakers,
                segments: all_cues,
            })
        })();

        match result {
            Ok(r) => {
                all_segments.push(r.segments);
                let _ = app.emit(
                    "diarize-progress",
                    json!({"index": i, "total": total, "file": &name, "phase": "done",
                           "output": r.output, "chars": r.chars, "language": r.language,
                           "duration_s": r.duration_s, "asr_s": r.asr_s,
                           "translate_to": r.translate_to, "translate_s": r.translate_s,
                           "model": r.model, "diar_model": r.diar_model, "speakers": r.speakers}),
                );
            }
            Err(e) => {
                all_segments.push(Vec::new());
                let _ = app.emit(
                    "diarize-progress",
                    json!({"index": i, "total": total, "file": &name, "phase": "error", "error": e}),
                );
            }
        }
    }
    let _ = app.emit("diarize-progress", json!({"phase": "all_done"}));
    Ok(all_segments)
}

/// «По голосам» with the local Whisper as the text model: Whisper keeps its
/// own word timings, the selected Neo diarizer supplies speaker intervals, and
/// the bundled engine aligns the two. Mirrors `diarize_files` in everything
/// else (events, file names, translation) so the UI needs no special case.
pub fn diarize_files_whisper(
    app: &AppHandle,
    files: &[String],
    output_dir: &str,
    format: &str,
    language: &str,
    translate: bool,
    translate_to: &str,
    asr_model: &str,
    diar_model: &str,
    output_names: Option<&[String]>,
    keep_original: bool,
    speaker_names: Option<&[String]>,
) -> Result<Vec<Vec<crate::subtitles::Segment>>, String> {
    let device = active_device();
    let root = neo_root();
    let exe = root.join("bin").join(&device).join("bin").join("nemo-speech.exe");
    let diar = diar_model_path(diar_model)?;
    if !exe.exists() {
        return Err(format!("Не найден nemo-speech: {}", exe.display()));
    }

    let (model_path, wh_device, compute_type, hotwords, initial_prompt, rec) = {
        let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();
        let s = state.settings.lock().unwrap();
        let storage = s.effective_model_storage_dir();
        // The «По голосам» text selector owns its model: large-v3-turbo or
        // large-v3. The old `whisper-local` marker maps to turbo for settings
        // saved by the previous build.
        let wanted = if asr_model.is_empty() || asr_model == "whisper-local" {
            "large-v3-turbo"
        } else {
            asr_model
        };
        (
            crate::models::resolve_model_path(wanted, storage.as_deref()),
            s.device.clone(),
            s.compute_type.clone(),
            s.hotwords.clone(),
            s.initial_prompt.clone(),
            s.recognition_json(),
        )
    };
    let rep_penalty = rec["repetition_penalty"].as_f64().unwrap_or(1.2);
    let no_speech = rec["no_speech_threshold"].as_f64().unwrap_or(0.72);
    let log_prob = rec["log_prob_threshold"].as_f64().unwrap_or(-1.0);
    let compression = rec["compression_ratio_threshold"].as_f64().unwrap_or(2.4);
    let temperature = rec["temperature"].as_str().unwrap_or("0.0").to_string();
    let condition_prev = rec["condition_on_previous_text"].as_bool().unwrap_or(false);
    let suppress_hall = rec["suppress_silence_hallucinations"].as_bool().unwrap_or(true);
    let vad_enabled = rec["vad_enabled"].as_bool().unwrap_or(true);
    let vad_min_silence = rec["vad_min_silence_ms"].as_u64().unwrap_or(500);
    let hotword_limit = rec["hotword_limit"].as_u64().unwrap_or(100);
    let hotword_weight = rec["hotword_weight"].as_u64().unwrap_or(1);

    let python = {
        let state: Arc<AppState> = app.state::<Arc<AppState>>().inner().clone();
        let synced = state.python_path.lock().unwrap().clone();
        match synced {
            Some(p) if p.exists() => p,
            _ => state::resolve_python_fallback(),
        }
    };

    // Faster-whisper really auto-detects when the language is empty; the
    // Neo CLI path still needs an explicit code and maps auto to Russian.
    let lang = if language == "auto" { "" } else { language };
    let ext = if crate::subtitles::is_subtitle(format) {
        crate::subtitles::extension(format)
    } else if format == "md" {
        "md"
    } else {
        "txt"
    };
    let total = files.len();
    // The UI claims names before starting (empty placeholder on disk), so no
    // collision resolution is needed here — re-checking would bump our own
    // placeholder and leave it empty.

    reset_diarize_cancel();
    let mut all_segments: Vec<Vec<crate::subtitles::Segment>> = Vec::new();

    for (i, file) in files.iter().enumerate() {
        let name = Path::new(file)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| file.clone());
        if diarize_cancelled(&name) {
            let _ = app.emit(
                "diarize-progress",
                json!({"index": i, "total": total, "file": &name, "phase": "error", "error": "Cancelled"}),
            );
            all_segments.push(Vec::new());
            continue;
        }
        let _ = app.emit(
            "diarize-progress",
            json!({"index": i, "total": total, "file": &name, "phase": "transcribing"}),
        );

        let result = (|| -> Result<DiarResult, String> {
            let file_t0 = std::time::Instant::now();
            let out_stem = state::output_stem_for(file, output_names, i);
            let wav = if file.to_lowercase().ends_with(".wav") {
                PathBuf::from(file)
            } else {
                let ffmpeg = crate::ffmpeg::ensure(app)?;
                let tmp = settings::temp_dir().join(format!(
                    "neo_diar_whisper_{}_{}.wav",
                    std::process::id(),
                    i
                ));
                let mut cmd = Command::new(ffmpeg);
                cmd.creation_flags(0x0800_0000);
                cmd.arg("-y").arg("-i").arg(file).arg("-ar").arg("16000")
                    .arg("-ac").arg("1").arg("-c:a").arg("pcm_s16le").arg(&tmp);
                let out = cmd.output().map_err(|e| format!("ffmpeg: {e}"))?;
                if !out.status.success() {
                    return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
                }
                tmp
            };
            let _ = app.emit(
                "diarize-progress",
                json!({"index": i, "total": total, "file": &name,
                       "phase": "transcribing", "duration_s": wav_duration(&wav)}),
            );

            let mut cmd = state::file_transcribe_command("--diarize-whisper", "diarize_whisper.py", &python);
            cmd.creation_flags(0x0800_0000);
            cmd.arg("--model-path").arg(&model_path)
                .arg("--audio").arg(&wav)
                .arg("--device").arg(&wh_device)
                .arg("--compute-type").arg(&compute_type)
                .arg("--language").arg(lang)
                .arg("--initial-prompt").arg(&initial_prompt)
                .arg("--hotwords").arg(hotwords.join(","))
                .arg("--hotword-limit").arg(hotword_limit.to_string())
                .arg("--hotword-weight").arg(hotword_weight.to_string())
                .arg("--repetition-penalty").arg(rep_penalty.to_string())
                .arg("--no-speech-threshold").arg(no_speech.to_string())
                .arg("--log-prob-threshold").arg(log_prob.to_string())
                .arg("--compression-ratio-threshold").arg(compression.to_string())
                .arg("--temperature").arg(&temperature)
                .arg("--condition-on-previous-text").arg(if condition_prev { "1" } else { "0" })
                .arg("--suppress-silence-hallucinations").arg(if suppress_hall { "1" } else { "0" })
                .arg("--vad-enabled").arg(if vad_enabled { "1" } else { "0" })
                .arg("--vad-min-silence-ms").arg(vad_min_silence.to_string())
                .arg("--diar-exe").arg(&exe)
                .arg("--diar-model").arg(&diar)
                .arg("--nemo-device").arg(&device);
            let asr_t0 = std::time::Instant::now();
            let out = diarize_run(cmd, &name)?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
            }
            if diarize_cancelled(&name) {
                return Err("Cancelled".into());
            }
            let asr_s = asr_t0.elapsed().as_secs_f64();
            let subtitle = crate::subtitles::is_subtitle(format);
            let (meta, raw_segments, raw_meta_text) =
                split_whisper_segments(&String::from_utf8_lossy(&out.stdout));
            let raw_text = raw_meta_text.trim().to_string();
            // Same structured source as the GigaAM branch; no SRT round-trip.
            let all_cues = crate::subtitles::parse_segments(&raw_segments.unwrap_or_default());
            let detected_lang = meta
                .as_ref()
                .and_then(|m| m.get("language"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(lang)
                .to_string();
            let speakers = meta
                .as_ref()
                .and_then(|m| m.get("speakers"))
                .and_then(|v| v.as_u64())
                .map(|v| v as usize)
                .unwrap_or_else(|| count_speakers(&raw_text));
            let meta_asr_s = meta
                .as_ref()
                .and_then(|m| m.get("asr_s"))
                .and_then(|v| v.as_f64())
                .unwrap_or(asr_s);
            let source_text = if subtitle {
                String::new()
            } else {
                apply_speaker_names(&raw_text, speaker_names)
            };

            let mut text = source_text.clone();
            let (body, original_body, translated, translate_s) = if subtitle {
                let cues = all_cues.clone();
                text = cues.iter().map(|s| s.text.clone()).collect::<Vec<_>>().join("\n\n");
                subtitle_bodies(
                    cues, format, speaker_names, translate, translate_to, &detected_lang,
                )?
            } else {
                let mut translate_s = 0.0;
                let translated = if translate {
                    let tr_t0 = std::time::Instant::now();
                    text = google_translate(&text, translate_to, &detected_lang)?;
                    translate_s = tr_t0.elapsed().as_secs_f64();
                    !text.trim().is_empty()
                } else {
                    false
                };
                let body = if format == "md" {
                    format!("# {}\n\n{}\n", out_stem, text)
                } else {
                    format!("{}\n", text)
                };
                let original_body = if format == "md" {
                    format!("# {}\n\n{}\n", out_stem, source_text)
                } else {
                    format!("{}\n", source_text)
                };
                (body, original_body, translated, translate_s)
            };
            let _ = std::fs::create_dir_all(output_dir);
            let out_path = if translated {
                let primary = Path::new(output_dir).join(format!("translated_{}.{}", out_stem, ext));
                std::fs::write(&primary, &body)
                    .map_err(|e| format!("Не удалось записать результат: {e}"))?;
                if keep_original && (subtitle || source_text.trim() != text.trim()) {
                    std::fs::write(
                        Path::new(output_dir).join(format!("{}.{}", out_stem, ext)),
                        original_body,
                    )
                    .map_err(|e| format!("Не удалось сохранить оригинал: {e}"))?;
                }
                primary
            } else {
                let p = Path::new(output_dir).join(format!("{}.{}", out_stem, ext));
                std::fs::write(&p, &body)
                    .map_err(|e| format!("Не удалось записать результат: {e}"))?;
                p
            };
            Ok(DiarResult {
                output: out_path.to_string_lossy().to_string(),
                chars: if subtitle { body.chars().count() } else { text.chars().count() },
                language: detected_lang,
                duration_s: file_t0.elapsed().as_secs_f64(),
                asr_s: meta_asr_s,
                translate_to: if translated { translate_to.to_string() } else { String::new() },
                translate_s,
                model: asr_model.to_string(),
                diar_model: diar_model.to_string(),
                speakers,
                segments: all_cues,
            })
        })();

        match result {
            Ok(r) => {
                all_segments.push(r.segments);
                let _ = app.emit(
                    "diarize-progress",
                    json!({"index": i, "total": total, "file": &name, "phase": "done",
                           "output": r.output, "chars": r.chars, "language": r.language,
                           "duration_s": r.duration_s, "asr_s": r.asr_s,
                           "translate_to": r.translate_to, "translate_s": r.translate_s,
                           "model": r.model, "diar_model": r.diar_model, "speakers": r.speakers}),
                );
            }
            Err(e) => {
                all_segments.push(Vec::new());
                let _ = app.emit(
                    "diarize-progress",
                    json!({"index": i, "total": total, "file": &name, "phase": "error", "error": e}),
                );
            }
        }
    }
    let _ = app.emit("diarize-progress", json!({"phase": "all_done"}));
    Ok(all_segments)
}
