//! Single-instance enforcement: only one Open Transcribe may run at a time.
//!
//! Launch behaviour:
//! 1. If another instance is already running (named mutex is held), show a
//!    native TaskDialog with three custom buttons:
//!      - "Показать"     → write OpenTranscribe-show.signal, exit
//!      - "Перезапустить" → write OpenTranscribe-quit.signal, wait for old to exit
//!      - "Отмена"        → exit silently
//! 2. The running instance polls for both signal files and reacts accordingly.
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tauri::Manager;

static MUTEX_HANDLE: OnceLock<usize> = OnceLock::new();

const MUTEX_NAME: &str = r"Global\OpenTranscribe-SingleInstance";
const ERROR_ALREADY_EXISTS: u32 = 183;
const GRACE_MS: u64 = 5000;

const BTN_SHOW: i32 = 100;
const BTN_RESTART: i32 = 101;
const BTN_CANCEL: i32 = 102;

fn log(msg: &str) {
    crate::state::dbg(msg);
}

/// Call once at startup, before the app is built.
pub fn acquire() {
    // Opt-in clean-PC test isolation: never touch the global mutex so the
    // installed test copy can coexist with the developer's running instance.
    if crate::settings::clean_test_mode() {
        log("single_instance: clean test mode, global mutex skipped");
        return;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::CreateMutexW;

        let name: Vec<u16> = MUTEX_NAME.encode_utf16().chain(Some(0)).collect();
        unsafe {
            let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            if h.is_null() {
                return;
            }
            if std::io::Error::last_os_error().raw_os_error() == Some(ERROR_ALREADY_EXISTS as i32)
            {
                let _ = windows_sys::Win32::Foundation::CloseHandle(h);

                match show_task_dialog() {
                    BTN_SHOW => {
                        let signal = crate::settings::temp_dir().join("OpenTranscribe-show.signal");
                        let _ = std::fs::create_dir_all(
                            signal.parent().unwrap_or(std::path::Path::new(".")),
                        );
                        let _ = std::fs::write(&signal, b"show");
                        log("single_instance: show signal sent, exiting");
                        std::thread::sleep(Duration::from_millis(500));
                        std::process::exit(0);
                    }
                    BTN_RESTART => {
                        log("single_instance: restart requested, asking old instance to quit");
                        let signal = crate::settings::temp_dir().join("OpenTranscribe-quit.signal");
                        let _ = std::fs::create_dir_all(
                            signal.parent().unwrap_or(std::path::Path::new(".")),
                        );
                        let _ = std::fs::write(&signal, b"quit");
                        let deadline = Instant::now() + Duration::from_millis(GRACE_MS);
                        loop {
                            std::thread::sleep(Duration::from_millis(300));
                            let h2 = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
                            if !h2.is_null() {
                                let err = std::io::Error::last_os_error().raw_os_error()
                                    == Some(ERROR_ALREADY_EXISTS as i32);
                                if !err {
                                    let _ = MUTEX_HANDLE.set(h2 as usize);
                                    let _ = std::fs::remove_file(&signal);
                                    log("single_instance: old instance exited, taking over");
                                    return;
                                }
                                let _ = windows_sys::Win32::Foundation::CloseHandle(h2);
                            }
                            if Instant::now() >= deadline {
                                let _ = std::fs::remove_file(&signal);
                                log("single_instance: old instance did not exit, force-killing");
                                force_kill_others();
                                break;
                            }
                        }
                        let h3 = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
                        if !h3.is_null() {
                            let _ = MUTEX_HANDLE.set(h3 as usize);
                        }
                    }
                    _ => {
                        log("single_instance: user cancelled, exiting");
                        std::process::exit(0);
                    }
                }
            } else {
                let _ = MUTEX_HANDLE.set(h as usize);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = MUTEX_HANDLE;
    }
}

/// Show a native TaskDialogIndirect with three custom buttons.
/// Returns the button ID (BTN_SHOW, BTN_RESTART, BTN_CANCEL).
#[cfg(windows)]
fn show_task_dialog() -> i32 {
    use windows_sys::Win32::UI::Controls::{
        TaskDialogIndirect, TASKDIALOGCONFIG, TASKDIALOG_BUTTON,
        TDF_ALLOW_DIALOG_CANCELLATION, TD_INFORMATION_ICON,
    };

    unsafe {
        let title: Vec<u16> = "Open Transcribe".encode_utf16().chain(Some(0)).collect();
        let main_text: Vec<u16> = "Open Transcribe уже запущен"
            .encode_utf16().chain(Some(0)).collect();
        let content: Vec<u16> = "Показать текущее окно или запустить заново?"
            .encode_utf16().chain(Some(0)).collect();

        let btn_show_text: Vec<u16> = "Показать".encode_utf16().chain(Some(0)).collect();
        let btn_restart_text: Vec<u16> = "Перезапустить".encode_utf16().chain(Some(0)).collect();
        let btn_cancel_text: Vec<u16> = "Отмена".encode_utf16().chain(Some(0)).collect();

        let buttons = [
            TASKDIALOG_BUTTON { nButtonID: BTN_SHOW, pszButtonText: btn_show_text.as_ptr() },
            TASKDIALOG_BUTTON { nButtonID: BTN_RESTART, pszButtonText: btn_restart_text.as_ptr() },
            TASKDIALOG_BUTTON { nButtonID: BTN_CANCEL, pszButtonText: btn_cancel_text.as_ptr() },
        ];

        let mut config: TASKDIALOGCONFIG = std::mem::zeroed();
        config.cbSize = std::mem::size_of::<TASKDIALOGCONFIG>() as u32;
        config.dwFlags = TDF_ALLOW_DIALOG_CANCELLATION;
        config.pszWindowTitle = title.as_ptr();
        config.pszMainInstruction = main_text.as_ptr();
        config.pszContent = content.as_ptr();
        config.Anonymous1.hMainIcon = TD_INFORMATION_ICON as *const u16 as *mut _;
        config.cButtons = buttons.len() as u32;
        config.pButtons = buttons.as_ptr();
        config.nDefaultButton = BTN_SHOW;

        let mut pressed: i32 = 0;
        let hr = TaskDialogIndirect(&config, &mut pressed, std::ptr::null_mut(), std::ptr::null_mut());
        if hr == 0 && (pressed == BTN_SHOW || pressed == BTN_RESTART) {
            pressed
        } else {
            BTN_CANCEL
        }
    }
}

/// Kill every running OpenTranscribe.exe (or legacy boltun.exe) except the current process (used when the old
/// instance hangs and ignores the quit signal).
#[cfg(windows)]
fn force_kill_others() {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess};
    use windows_sys::Win32::System::Threading::{PROCESS_TERMINATE};
    let me = std::process::id();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot.is_null() {
            return;
        }
        let mut entry = std::mem::zeroed::<PROCESSENTRY32W>();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snapshot, &mut entry) != 0;
        while ok {
            if entry.th32ProcessID as u32 != me {
                let name = String::from_utf16_lossy(&entry.szExeFile);
                if name.eq_ignore_ascii_case("OpenTranscribe.exe")
                    || name.eq_ignore_ascii_case("boltun.exe")
                {
                    let h = OpenProcess(PROCESS_TERMINATE, 0, entry.th32ProcessID);
                    if !h.is_null() {
                        let _ = TerminateProcess(h, 0);
                        let _ = windows_sys::Win32::Foundation::CloseHandle(h);
                        log(&format!(
                            "single_instance: terminated old OpenTranscribe.exe pid {}",
                            entry.th32ProcessID
                        ));
                    }
                }
            }
            ok = Process32NextW(snapshot, &mut entry) != 0;
        }
        let _ = windows_sys::Win32::Foundation::CloseHandle(snapshot);
    }
}

/// Watcher for quit and show signals; runs for the whole lifetime of the process.
pub fn watch_quit_signal(app: tauri::AppHandle) {
    std::thread::spawn(move || {
        let quit_signal = crate::settings::temp_dir().join("OpenTranscribe-quit.signal");
        let show_signal = crate::settings::temp_dir().join("OpenTranscribe-show.signal");
        loop {
            std::thread::sleep(Duration::from_millis(400));

            // Check for show signal — bring window to front.
            if show_signal.exists() {
                let _ = std::fs::remove_file(&show_signal);
                log("single_instance: show signal received, bringing window to front");
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.set_skip_taskbar(false);
                    let _ = w.show();
                    let _ = w.unminimize();
                    let _ = w.set_focus();
                }
            }

            // Check for quit signal — shut down.
            if quit_signal.exists() {
                let _ = std::fs::remove_file(&quit_signal);
                log("single_instance: quit signal received, exiting");
                if let Some(engine) = app.state::<std::sync::Arc<crate::state::AppState>>()
                    .engine
                    .lock()
                    .unwrap()
                    .as_mut()
                {
                    engine.shutdown();
                }
                app.exit(0);
                break;
            }
        }
    });
}
