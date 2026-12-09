// Typing and paste into the foreground window (Windows-only).
//
// Direct input follows the same behavioural recipe as Light Whisper's
// `sendInput` mode: release any stuck modifier keys first, close the IME if it
// is open (so KEYEVENTF_UNICODE flows through as plain WM_CHAR regardless of
// the active keyboard layout), then send the text via SendInput.
use std::io::Write;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, SendInput, VK_CONTROL, VK_INSERT, VK_SHIFT, VK_V,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SendMessageW};

fn log(msg: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(crate::settings::debug_log_path())
    {
        let _ = writeln!(f, "{msg}");
    }
}

#[link(name = "imm32")]
extern "system" {
    fn ImmGetDefaultIMEWnd(hwnd: windows_sys::Win32::Foundation::HWND) -> windows_sys::Win32::Foundation::HWND;
}

fn send(inputs: &[INPUT]) -> Result<(), String> {
    const CHUNK: usize = 128;
    for chunk in inputs.chunks(CHUNK) {
        let sent = unsafe {
            SendInput(
                chunk.len() as u32,
                chunk.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            )
        };
        if sent as usize != chunk.len() {
            return Err(format!(
                "SendInput failed: sent {sent}/{} ({})",
                chunk.len(),
                std::io::Error::last_os_error()
            ));
        }
    }
    Ok(())
}

fn key_input(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn vk_input(vk: u16, flags: u32) -> INPUT {
    key_input(vk, 0, flags)
}

/// The hotkey flow can leave Win/Alt/Shift/Ctrl logically down (the modifier
/// keyup is consumed elsewhere). SendInput would then produce menu shortcuts
/// / char mangling, so release any physically held modifier first.
fn release_stuck_modifiers() -> Result<(), String> {
    const MODIFIERS: [u16; 8] = [0x5B, 0x5C, 0xA4, 0xA5, 0xA0, 0xA1, 0xA2, 0xA3];
    let release: Vec<INPUT> = MODIFIERS
        .iter()
        .filter(|&&vk| unsafe { GetAsyncKeyState(vk as i32) } < 0)
        .map(|&vk| vk_input(vk, KEYEVENTF_KEYUP))
        .collect();
    if release.is_empty() {
        return Ok(());
    }
    log(&format!("input: releasing {} stuck modifier(s)", release.len()));
    send(&release)
}

/// Close the IME if it's open so unicode text inserts as raw characters even
/// under an active input-method editor (CJK, etc.).
fn ime_off() {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return;
        }
        let ime = ImmGetDefaultIMEWnd(hwnd);
        if ime.is_null() {
            return;
        }
        const WM_IME_CONTROL: u32 = 0x0283;
        const IMC_GETOPENSTATUS: usize = 0x0005;
        const IMC_SETOPENSTATUS: usize = 0x0006;
        let open = SendMessageW(ime, WM_IME_CONTROL, IMC_GETOPENSTATUS, 0);
        if open != 0 {
            SendMessageW(ime, WM_IME_CONTROL, IMC_SETOPENSTATUS, 0);
            log("input: IME was open, closed it");
        }
    }
}

/// Simulate Ctrl+V.
pub fn paste() {
    if release_stuck_modifiers().is_err() {
        return;
    }
    let _ = send(&[
        vk_input(VK_CONTROL, 0),
        vk_input(VK_V, 0),
        vk_input(VK_V, KEYEVENTF_KEYUP),
        vk_input(VK_CONTROL, KEYEVENTF_KEYUP),
    ]);
}

/// Type arbitrary unicode text as real keystrokes (KEYEVENTF_UNICODE) — the
/// same mechanism Light Whisper uses. Newlines become Enter. Returns an error
/// if SendInput reports a failure.
pub fn type_text(text: &str) -> Result<(), String> {
    release_stuck_modifiers()?;
    ime_off();

    const VK_RETURN: u16 = 0x0D;
    let mut inputs = Vec::with_capacity(text.encode_utf16().count() * 2);
    for ch in text.chars() {
        match ch {
            '\r' => {}
            '\n' => {
                inputs.push(vk_input(VK_RETURN, 0));
                inputs.push(vk_input(VK_RETURN, KEYEVENTF_KEYUP));
            }
            c => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    let unit = *unit;
                    // KEYEVENTF_UNICODE requires wVk == 0; only wScan carries the char.
                    inputs.push(key_input(0, unit, KEYEVENTF_UNICODE));
                    inputs.push(key_input(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
                }
            }
        }
    }
    send(&inputs)
}

/// Ctrl+Shift+V as an alternative paste for some terminals.
pub fn paste_shift() {
    if release_stuck_modifiers().is_err() {
        return;
    }
    let _ = send(&[
        vk_input(VK_CONTROL, 0),
        vk_input(VK_SHIFT, 0),
        vk_input(VK_V, 0),
        vk_input(VK_V, KEYEVENTF_KEYUP),
        vk_input(VK_SHIFT, KEYEVENTF_KEYUP),
        vk_input(VK_CONTROL, KEYEVENTF_KEYUP),
    ]);
}

/// Ctrl+Insert as yet another paste route.
#[allow(dead_code)]
pub fn paste_ctrl_insert() {
    if release_stuck_modifiers().is_err() {
        return;
    }
    let _ = send(&[
        vk_input(VK_CONTROL, 0),
        vk_input(VK_INSERT, 0),
        vk_input(VK_INSERT, KEYEVENTF_KEYUP),
        vk_input(VK_CONTROL, KEYEVENTF_KEYUP),
    ]);
}
