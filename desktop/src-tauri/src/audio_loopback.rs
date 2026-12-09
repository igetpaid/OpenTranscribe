// WASAPI loopback capture: records everything the PC is currently PLAYING
// (what goes into the headphones/speakers). This is the same idea as OBS's
// "system audio capture" and needs no virtual audio cable.
//
// Kept in its own module because it uses the high-level `windows` COM bindings
// while the rest of the audio code uses cpal. Both writers push 16 kHz mono
// into the same shared CaptureState.
use crate::audio::{meter_level, CaptureState, Pcm16Resampler};
use std::io::Write;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use windows::core::GUID;
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};

// {BCDE0395-E52F-467C-8E3D-C4579291692E} — MMDeviceEnumerator
const CLSID_MM_DEVICE_ENUMERATOR: GUID =
    GUID::from_u128(0xbcde0395_e52f_467c_8e3d_c4579291692e);
const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE_U16: u16 = WAVE_FORMAT_EXTENSIBLE as u16;

fn log(msg: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(crate::settings::debug_log_path())
    {
        let _ = writeln!(f, "{}", msg);
    }
}

/// Dropping this guard stops the loopback thread and waits for it, so no COM
/// calls can outlive the session.
pub struct LoopbackGuard {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for LoopbackGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum SampleKind {
    Float,
    I16,
}

fn describe_format(pwfx: *const WAVEFORMATEX) -> Result<(u32, u16, SampleKind), String> {
    if pwfx.is_null() {
        return Err("нет формата звука устройства вывода".into());
    }
    let fmt = unsafe { ptr::read_unaligned(pwfx) };
    let tag = fmt.wFormatTag;
    let mut kind = match tag {
        WAVE_FORMAT_IEEE_FLOAT => SampleKind::Float,
        WAVE_FORMAT_PCM => SampleKind::I16,
        WAVE_FORMAT_EXTENSIBLE_U16 => {
            let ext = unsafe { ptr::read_unaligned(pwfx as *const WAVEFORMATEXTENSIBLE) };
            let sub = ext.SubFormat;
            if sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {
                SampleKind::Float
            } else {
                SampleKind::I16
            }
        }
        other => return Err(format!("неподдерживаемый формат вывода: {other}")),
    };
    // 24/32-bit integer output is not handled by the simple readers below.
    let bits = fmt.wBitsPerSample;
    if matches!(kind, SampleKind::I16) && bits != 16 {
        kind = SampleKind::Float;
        log(&format!(
            "loopback: unexpected bits={bits}, using float reader"
        ));
    }
    Ok((fmt.nSamplesPerSec, fmt.nChannels, kind))
}

/// Start capturing the default playback device in loopback mode and append the
/// resampled 16 kHz mono stream into `capture`, exactly like a microphone.
pub fn start_loopback(capture: Arc<Mutex<CaptureState>>) -> Result<LoopbackGuard, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let thread = std::thread::spawn(move || loopback_thread(capture, stop2));
    Ok(LoopbackGuard {
        stop,
        thread: Some(thread),
    })
}

fn loopback_thread(capture: Arc<Mutex<CaptureState>>, stop: Arc<AtomicBool>) {
    unsafe {
        // COM may already be initialised for this thread (RPC_E_CHANGED_MODE);
        // that is fine because the objects created below still work.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        match loopback_inner(capture, stop) {
            Ok(()) => log("loopback: stopped"),
            Err(e) => log(&format!("loopback: error: {e}")),
        }
        CoUninitialize();
    }
}

unsafe fn loopback_inner(capture: Arc<Mutex<CaptureState>>, stop: Arc<AtomicBool>) -> Result<(), String> {
    let enumerator: IMMDeviceEnumerator =
        CoCreateInstance(&CLSID_MM_DEVICE_ENUMERATOR, None, CLSCTX_ALL)
            .map_err(|e| format!("MMDeviceEnumerator: {e}"))?;
    let device = enumerator
        .GetDefaultAudioEndpoint(eRender, eConsole)
        .map_err(|e| format!("нет устройства вывода: {e}"))?;
    let client: IAudioClient = device
        .Activate(CLSCTX_ALL, None)
        .map_err(|e| format!("IAudioClient: {e}"))?;
    let pwfx = client.GetMixFormat().map_err(|e| format!("GetMixFormat: {e}"))?;
    let (rate, channels, kind) = describe_format(pwfx)?;
    log(&format!(
        "loopback: format rate={rate} channels={channels} kind={kind:?}"
    ));

    client
        .Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            1_000_000, // 100 ms buffer, in 100 ns units
            0,
            pwfx,
            None,
        )
        .map_err(|e| format!("Initialize(loopback): {e}"))?;
    CoTaskMemFree(Some(pwfx as *const core::ffi::c_void));

    let capture_client: IAudioCaptureClient = client
        .GetService()
        .map_err(|e| format!("IAudioCaptureClient: {e}"))?;
    client.Start().map_err(|e| format!("Start: {e}"))?;

    let mut resampler = Pcm16Resampler::new(rate, channels);
    let ch = channels as usize;
    let rate_usize = rate.max(1) as usize;

    while !stop.load(Ordering::SeqCst) {
        let packet = match capture_client.GetNextPacketSize() {
            Ok(n) => n,
            Err(_) => break,
        };
        if packet == 0 {
            std::thread::sleep(std::time::Duration::from_millis(10));
            continue;
        }

        let mut data: *mut u8 = ptr::null_mut();
        let mut frames = 0u32;
        let mut flags = 0u32;
        if capture_client
            .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
            .is_err()
        {
            break;
        }
        if !data.is_null() && frames > 0 {
            let silent = (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0;
            let mut out = Vec::with_capacity((frames as usize * 16000 / rate_usize) + 8);
            let mut peak = 0f32;
            if !silent {
                match kind {
                    SampleKind::Float => {
                        let samples = std::slice::from_raw_parts(data as *const f32, frames as usize * ch);
                        resampler.push(samples, &mut out, &mut peak);
                    }
                    SampleKind::I16 => {
                        let samples = std::slice::from_raw_parts(data as *const i16, frames as usize * ch);
                        resampler.push(samples, &mut out, &mut peak);
                    }
                }
            }
            if !out.is_empty() {
                let level = meter_level(&out);
                let mut s = capture.lock().unwrap();
                s.pcm16.extend_from_slice(&out);
                // Loudest of the two sources matters when mic+system are mixed.
                s.level = s.level.max(level);
            }
        }
        let _ = capture_client.ReleaseBuffer(frames);
    }

    let _ = client.Stop();
    Ok(())
}
