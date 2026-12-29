//! Autostart via a real shortcut in the Windows Startup folder
//! (`shell:startup`), not the registry. The shortcut target is the current
//! executable and, when the user wants a tray start, its Arguments field
//! carries `--tray`.
//!
//! The shortcut is created through WScript.Shell (PowerShell COM) because a
//! `.lnk` needs COM/IShellLink, which we avoid pulling in as a dependency.
//! The exe path/args are passed via environment variables, and the PowerShell
//! script itself is sent as `-EncodedCommand` (UTF-16LE base64) so no quoting
//! of paths is ever needed.

use std::process::{Command, Stdio};

use base64::Engine;

const EXE_ENV: &str = "OPENTRANSCRIBE_AUTOSTART_EXE";
const ARGS_ENV: &str = "OPENTRANSCRIBE_AUTOSTART_ARGS";

fn encode_ps(script: &str) -> String {
    let mut bytes: Vec<u16> = script.encode_utf16().collect();
    bytes.push(0);
    let raw: Vec<u8> = bytes
        .iter()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    base64::engine::general_purpose::STANDARD.encode(raw)
}

fn run_ps(script: &str, exe: Option<&str>, args: &str) -> Result<(), String> {
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &encode_ps(script)]);
    cmd.stdout(Stdio::null());
    cmd.stderr(Stdio::null());
    if let Some(exe) = exe {
        cmd.env(EXE_ENV, exe);
        cmd.env(ARGS_ENV, args);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let out = cmd.output().map_err(|e| format!("powershell spawn failed: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("powershell exit code {:?}", out.status.code()))
    }
}

fn shortcut_path() -> std::path::PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_default();
    base.join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs")
        .join("Startup")
        .join("Open Transcribe.lnk")
}

/// Cheap existence check (no PowerShell spawn) so callers can skip the process
/// when there is nothing to do.
pub fn shortcut_exists() -> bool {
    shortcut_path().is_file()
}

/// Create (or update) the `Open Transcribe.lnk` shortcut in the Startup folder and add
/// or refresh the `--tray` argument on it (recreating the shortcut each apply).
/// `tray = true` adds the `--tray` argument so the app starts hidden in the
/// tray; `tray = false` leaves it without arguments (window shows up).
pub fn apply_autostart(enabled: bool, tray: bool) -> Result<(), String> {
    // Opt-in clean-PC test isolation: never modify the shared Startup shortcut.
    if crate::settings::clean_test_mode() {
        return Ok(());
    }
    if !enabled {
        if !shortcut_exists() {
            return Ok(());
        }
        return remove_shortcut();
    }
    let exe = std::env::current_exe()
        .map_err(|e| format!("current_exe: {e}"))?
        .to_string_lossy()
        .to_string();
    let args = if tray { "--tray" } else { "" };
    let script = r#"
$ErrorActionPreference = 'Stop'
$exe = [Environment]::GetEnvironmentVariable('OPENTRANSCRIBE_AUTOSTART_EXE')
$args = [Environment]::GetEnvironmentVariable('OPENTRANSCRIBE_AUTOSTART_ARGS')
$startup = [Environment]::GetFolderPath('Startup')
$lnk = Join-Path $startup 'Open Transcribe.lnk'
$ws = New-Object -ComObject WScript.Shell
$sc = $ws.CreateShortcut($lnk)
$sc.TargetPath = $exe
$sc.Arguments = $args
$sc.WorkingDirectory = Split-Path $exe -Parent
$sc.Description = 'Open Transcribe autorun'
$sc.Save()
"#;
    run_ps(script, Some(&exe), args)
}

/// Delete the autostart shortcut from the Startup folder.
pub fn remove_shortcut() -> Result<(), String> {
    if crate::settings::clean_test_mode() {
        return Ok(());
    }
    let script = r#"
$startup = [Environment]::GetFolderPath('Startup')
$lnk = Join-Path $startup 'Open Transcribe.lnk'
if (Test-Path -LiteralPath $lnk) { Remove-Item -LiteralPath $lnk -Force }
"#;
    run_ps(script, None, "")
}

/// One-time cleanup of the old plugin-based autostart entry. Before the
/// shortcut approach, `tauri-plugin-autostart` wrote a `Run` registry value
/// (with a hardcoded `--tray`) plus a `StartupApproved` marker — both under
/// the legacy value name "boltun". Remove them so the app isn't started twice.
/// Done directly via the Win32 registry API (no PowerShell spawn) and is a
/// no-op once they are already gone.
pub fn cleanup_legacy_registry() -> Result<(), String> {
    if crate::settings::clean_test_mode() {
        return Ok(());
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::ERROR_SUCCESS;
        use windows_sys::Win32::System::Registry::*;

        const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
        const APPROVED_KEY: &str =
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
        const VALUE: &str = "boltun";

        unsafe {
            let name: Vec<u16> = VALUE.encode_utf16().chain(Some(0)).collect();
            for key in [RUN_KEY, APPROVED_KEY] {
                let sub: Vec<u16> = key.encode_utf16().chain(Some(0)).collect();
                let mut hkey: HKEY = std::ptr::null_mut();
                if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_SET_VALUE, &mut hkey) == ERROR_SUCCESS {
                    let _ = RegDeleteValueW(hkey, name.as_ptr());
                    let _ = RegCloseKey(hkey);
                }
            }
        }
    }
    Ok(())
}