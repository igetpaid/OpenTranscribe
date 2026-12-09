// Microphone capture via cpal, converted to 16 kHz mono PCM16.
// NOTE: cpal::Stream is NOT Send on Windows, so the stream is created and kept
// alive on the recording thread; only the shared CaptureState crosses threads.
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Sample, SampleFormat, StreamConfig};
use std::io::Write;
use std::sync::{Arc, Mutex};

fn log_file(msg: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(crate::settings::debug_log_path())
    {
        let _ = writeln!(f, "{}", msg);
    }
}

#[derive(Default)]
pub struct CaptureState {
    pub pcm16: Vec<i16>,
    pub level: f32,
    /// PCM length at the moment recording was stopped/cancelled. The mic may
    /// keep buffering for a moment while an interim engine call finishes, but
    /// anything past this point must NOT end up in the final transcript.
    pub frozen_len: Option<usize>,
}

/// Lives on the recording thread; dropping it stops the stream.
pub struct LiveRecorder {
    pub _stream: cpal::Stream,
}

fn build_stream<T: Sample<Float = f32> + cpal::SizedSample>(
    device: &cpal::Device,
    config: &StreamConfig,
    capture: Arc<Mutex<CaptureState>>,
    input_rate: u32,
    channels: u16,
) -> Result<cpal::Stream, String> {
    let mut resampler = Pcm16Resampler::new(input_rate, channels);
    let err_cb = move |e| {
        log_file(&format!("audio error callback: {e}"));
        eprintln!("[OpenTranscribe] audio error: {e}");
    };
    let stream = device
        .build_input_stream(
            config,
            move |data: &[T], _: &_| {
                let mut out = Vec::with_capacity(4096);
                let mut peak = 0.0f32;
                resampler.push(data, &mut out, &mut peak);
                let level = meter_level(&out);
                let mut s = capture.lock().unwrap();
                s.pcm16.extend_from_slice(&out);
                s.level = level;
            },
            err_cb,
            None,
        )
        .map_err(|e| format!("build stream: {e}"))?;
    Ok(stream)
}

/// Live microphone meter, independent of transcription.
/// Computed directly in the audio callback from the resampled signal.
/// Quiet-but-real signals are auto-gained (same idea as `normalize_pcm16`)
/// so the meter reacts to speech even on quiet microphones, while loud
/// input is left untouched. Returns a peak-derived level in [0, 1].
pub(crate) fn meter_level(pcm: &[i16]) -> f32 {
    if pcm.is_empty() {
        return 0.0;
    }
    let mut sum = 0.0f64;
    let mut peak = 0i16;
    for &s in pcm.iter() {
        sum += (s as f64) * (s as f64);
        let a = s.abs();
        if a > peak {
            peak = a;
        }
    }
    let rms = (sum / pcm.len() as f64).sqrt() as f32 / 32768.0;
    const FLOOR: f32 = 0.003;
    const TARGET: f32 = 0.05;
    const MAX_GAIN: f32 = 40.0;
    let mut level = peak as f32 / 32768.0;
    if rms >= FLOOR {
        let mut gain = (TARGET / rms).min(MAX_GAIN);
        if gain < 1.0 {
            gain = 1.0;
        }
        level = (level * gain).min(1.0);
    }
    level
}

/// Linear resampler to 16 kHz mono from arbitrary device rate/channels.
/// Uses ABSOLUTE sample positions so it keeps working across chunk boundaries.
pub(crate) struct Pcm16Resampler {
    input_rate: u32,
    channels: u16,
    /// Absolute input-frame position of the next output sample.
    pos: f64,
    /// Absolute index of the first frame of the current buffer.
    start: usize,
    /// Last processed input frame (for linear interpolation).
    last: Vec<f32>,
}

impl Pcm16Resampler {
    pub(crate) fn new(input_rate: u32, channels: u16) -> Self {
        Pcm16Resampler {
            input_rate,
            channels,
            pos: 0.0,
            start: 0,
            last: vec![0.0; channels as usize],
        }
    }

    pub(crate) fn push<T: Sample<Float = f32>>(&mut self, buf: &[T], out: &mut Vec<i16>, peak: &mut f32) {
        let ch = self.channels as usize;
        let frames = buf.len() / ch;
        let ratio = self.input_rate as f64 / 16000.0;
        let buf_start = self.start as f64;
        let mut max_level = 0.0f32;
        for f in 0..frames {
            let mut frame = vec![0.0f32; ch];
            for c in 0..ch {
                let s = buf[f * ch + c].to_float_sample();
                frame[c] = s;
                let a = s.abs();
                if a > max_level {
                    max_level = a;
                }
            }
            let idx = buf_start + f as f64;
            while self.pos <= idx + 1.0 {
                let prev_pos = idx - 1.0;
                let t = ((self.pos - prev_pos) / (idx - prev_pos)).clamp(0.0, 1.0) as f32;
                let mut mono = 0.0f32;
                for c in 0..ch {
                    let a = self.last[c];
                    let b = frame[c];
                    mono += a + (b - a) * t;
                }
                mono /= ch as f32;
                out.push((mono * 32767.0).clamp(-32768.0, 32767.0) as i16);
                self.pos += ratio;
            }
            self.last = frame;
        }
        self.start += frames;
        *peak = max_level;
    }
}

pub fn list_input_devices() -> Vec<String> {
    let host = cpal::default_host();
    match host.input_devices() {
        Ok(devices) => devices.filter_map(|d| d.name().ok()).collect(),
        Err(_) => Vec::new(),
    }
}

pub fn start_recorder(
    device_name: Option<&str>,
    capture: Arc<Mutex<CaptureState>>,
) -> Result<LiveRecorder, String> {
    let host = cpal::default_host();

    let device = match device_name {
        Some(name) if !name.is_empty() => {
            let mut found = None;
            if let Ok(devices) = host.input_devices() {
                for d in devices {
                    if let Ok(n) = d.name() {
                        if n == name {
                            found = Some(d);
                            break;
                        }
                    }
                }
            }
            found.ok_or_else(|| format!("microphone not found: {name}"))?
        }
        _ => host
            .default_input_device()
            .ok_or_else(|| "no input device".to_string())?,
    };

    eprintln!(
        "[OpenTranscribe] input device: {:?}",
        device.name().unwrap_or_default()
    );

    let default_cfg = device
        .default_input_config()
        .map_err(|e| format!("no input config: {e}"))?;
    eprintln!(
        "[OpenTranscribe] input cfg: rate={} channels={} fmt={:?}",
        default_cfg.sample_rate().0,
        default_cfg.channels(),
        default_cfg.sample_format()
    );
    let sample_format = default_cfg.sample_format();
    let channels = default_cfg.channels();
    let sample_rate = default_cfg.sample_rate().0;
    let config: StreamConfig = default_cfg.into();

    let stream = match sample_format {
        SampleFormat::F32 => build_stream::<f32>(&device, &config, capture.clone(), sample_rate, channels)?,
        SampleFormat::I16 => build_stream::<i16>(&device, &config, capture.clone(), sample_rate, channels)?,
        SampleFormat::U16 => build_stream::<u16>(&device, &config, capture.clone(), sample_rate, channels)?,
        SampleFormat::I32 => build_stream::<i32>(&device, &config, capture.clone(), sample_rate, channels)?,
        other => return Err(format!("unsupported sample format: {other:?}")),
    };

    stream
        .play()
        .map_err(|e| format!("cannot start stream: {e}"))?;

    Ok(LiveRecorder { _stream: stream })
}

pub fn write_wav_pcm16(path: &std::path::Path, pcm: &[i16], sample_rate: u32) -> Result<(), String> {
    use std::io::Write;
    let mut out = Vec::with_capacity(44 + pcm.len() * 2);
    let data_len = pcm.len() as u32 * 2;
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in pcm {
        out.extend_from_slice(&s.to_le_bytes());
    }
    std::fs::create_dir_all(path.parent().unwrap_or(std::path::Path::new(".")))
        .map_err(|e| e.to_string())?;
    let mut f = std::fs::File::create(path).map_err(|e| e.to_string())?;
    f.write_all(&out).map_err(|e| e.to_string())
}

/// Cut trailing silence from a recording before it goes to the model.
/// Whisper hallucinates on long silence (repeating the last phrase, "thanks",
/// dots, subtitle credits), so the quiet tail after the last spoken word is
/// trimmed. Short recordings and clips that are essentially all silence are
/// left untouched (VAD handles those).
pub fn trim_trailing_silence(pcm: &mut Vec<i16>) {
    const MIN_KEEP_SAMPLES: usize = 2 * 16000; // skip recordings shorter than 2 s
    const KEEP_AFTER_LAST_SPEECH: usize = 4000; // 250 ms of tail after last speech
    const WIN: usize = 160; // 10 ms window
    const THRESH: i16 = 350; // ≈ -39 dBFS — well below speech, above ambient noise
    let n = pcm.len();
    if n < MIN_KEEP_SAMPLES {
        return;
    }
    let mut last_speech_start = 0usize;
    let mut i = 0usize;
    while i < n {
        let end = (i + WIN).min(n);
        let mut any = false;
        let mut j = i;
        while j < end {
            if pcm[j].abs() > THRESH {
                any = true;
                break;
            }
            j += 1;
        }
        if any {
            last_speech_start = i;
        }
        i += WIN;
    }
    if last_speech_start == 0 {
        return; // no speech found — keep as-is, VAD decides
    }
    let cut = (last_speech_start + WIN + KEEP_AFTER_LAST_SPEECH).min(n);
    if cut < n {
        pcm.truncate(cut);
    }
}

/// Auto-gain (RMS-based): lift a quiet-but-real signal toward a healthy level.
/// Windows that are mostly noise (rms below `floor`) are left untouched so VAD
/// still rejects them. Already-loud windows are not amplified (no clipping risk).
/// RMS-based normalization is robust to single clicks/spikes (unlike peak-based).
pub fn normalize_pcm16(pcm: &mut [i16]) {
    const FLOOR: f32 = 0.003;
    const TARGET: f32 = 0.09;
    const MAX_GAIN: f32 = 40.0;
    if pcm.is_empty() {
        return;
    }
    let mut sum = 0.0f64;
    for &s in pcm.iter() {
        sum += (s as f64) * (s as f64);
    }
    let rms = (sum / pcm.len() as f64).sqrt() as f32 / 32768.0;
    if rms < FLOOR || rms >= TARGET {
        return;
    }
    let gain = (TARGET / rms).min(MAX_GAIN);
    for s in pcm.iter_mut() {
        let v = *s as f32 * gain;
        *s = if v > 32767.0 {
            32767
        } else if v < -32768.0 {
            -32768
        } else {
            v as i16
        };
    }
}
