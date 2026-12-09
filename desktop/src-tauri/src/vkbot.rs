//! Управление Boltun VK-ботом из интерфейса приложения.
//!
//! Бот — отдельная программа (`vkbot/bot.py`), она читает своё `config.json`
//! и общается с этим же приложением через именованный канал. Здесь только:
//! запуск/остановка, чтение и запись его конфига, автозапуск и лог.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

const SCRIPT: &str = "bot.py";
const TRAY_SCRIPT: &str = "tray.py";
const CONFIG: &str = "config.json";
const TOKEN_FILE: &str = "token.txt";
const PID_FILE: &str = "state/bot.pid";
const TRAY_PID_FILE: &str = "state/tray.pid";
const SHORTCUT_NAME: &str = "Boltun VK Bot.lnk";

const PROCESS_TERMINATE: u32 = 0x0001;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Папка `vkbot`: рядом с exe (сборка) или выше по дереву (разработка).
pub fn bot_dir() -> Option<PathBuf> {
    let mut dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    for _ in 0..6 {
        let candidate = dir.join("vkbot");
        if candidate.join(SCRIPT).is_file() {
            return Some(candidate);
        }
        dir = dir.parent()?.to_path_buf();
    }
    None
}

fn read_config(dir: &Path) -> Value {
    std::fs::read_to_string(dir.join(CONFIG))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .unwrap_or_else(|| json!({}))
}

fn read_pid_file(dir: &Path, name: &str) -> Option<u32> {
    let text = std::fs::read_to_string(dir.join(name)).ok()?;
    let pid: u32 = text.trim().parse().ok()?;
    if pid == 0 || !process_alive(pid) {
        return None;
    }
    Some(pid)
}

/// Главный процесс — это трей (если он есть), иначе сам бот.
fn read_pid(dir: &Path) -> Option<u32> {
    read_pid_file(dir, TRAY_PID_FILE).or_else(|| read_pid_file(dir, PID_FILE))
}

fn process_alive(pid: u32) -> bool {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::OpenProcess;
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        CloseHandle(handle);
        true
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        false
    }
}

fn kill(pid: u32) -> bool {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess};
        let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if handle.is_null() {
            return false;
        }
        let ok = TerminateProcess(handle, 0) != 0;
        CloseHandle(handle);
        ok
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        false
    }
}

fn token_present(dir: &Path) -> bool {
    if let Ok(text) = std::fs::read_to_string(dir.join(TOKEN_FILE)) {
        if !text.trim().is_empty() {
            return true;
        }
    }
    // Запасной путь, которым пользуется сам бот (папка проекта).
    if let Some(parent) = dir.parent() {
        let legacy = parent.join(".opencode").join("vk_group_api.txt");
        if let Ok(text) = std::fs::read_to_string(legacy) {
            return !text.trim().is_empty();
        }
    }
    false
}

/// Найти `pythonw.exe` в PATH (нужен для запуска без окна консоли).
fn find_pythonw() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for entry in std::env::split_paths(&path) {
        let candidate = entry.join("pythonw.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn spawn_hidden(exe: &Path, args: &[&std::ffi::OsStr], cwd: &Path) -> Result<(), String> {
    let mut cmd = Command::new(exe);
    cmd.args(args).current_dir(cwd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.spawn().map(|_| ()).map_err(|e| format!("{e}"))
}

// ── публичные операции ───────────────────────────────────────────────

pub fn status() -> Value {
    let dir = bot_dir();
    let pid = dir.as_ref().and_then(|d| read_pid(d));
    json!({
        "available": dir.is_some(),
        "dir": dir.as_ref().map(|d| d.to_string_lossy().to_string()).unwrap_or_default(),
        "running": pid.is_some(),
        "pid": pid.unwrap_or(0),
        "config": dir.as_ref().map(|d| read_config(d)).unwrap_or_else(|| json!({})),
        "has_token": dir.as_ref().map(|d| token_present(d)).unwrap_or(false),
        "autostart": shortcut_exists(),
        "log": dir.as_ref().map(|d| d.join("state").join("bot.log").to_string_lossy().to_string()).unwrap_or_default(),
    })
}

pub fn start() -> Result<Value, String> {
    let dir = bot_dir().ok_or("папка vkbot не найдена")?;
    if read_pid(&dir).is_some() {
        return Ok(status());
    }
    // Предпочтительный путь — трей: он сам держит консоль с живым логом
    // и перезапускает бота, если тот упадёт.
    if let Some(pythonw) = find_pythonw() {
        let tray = dir.join(TRAY_SCRIPT);
        if tray.is_file() {
            spawn_hidden(&pythonw, &[tray.as_os_str()], &dir)?;
            return Ok(status());
        }
        let bot = dir.join(SCRIPT);
        spawn_hidden(&pythonw, &[bot.as_os_str()], &dir)?;
        return Ok(status());
    }
    let bat = dir.join("Start.bat");
    spawn_hidden(
        Path::new("cmd.exe"),
        &[std::ffi::OsStr::new("/c"), bat.as_os_str()],
        &dir,
    )?;
    Ok(status())
}

pub fn stop() -> Result<Value, String> {
    let dir = bot_dir().ok_or("папка vkbot не найдена")?;
    // Убиваем и трей, и сам бот — иначе трей поднимет его снова.
    for name in [TRAY_PID_FILE, PID_FILE] {
        if let Some(pid) = read_pid_file(&dir, name) {
            kill(pid);
        }
        let _ = std::fs::remove_file(dir.join(name));
    }
    Ok(status())
}

pub fn save_config(patch: &Value) -> Result<Value, String> {
    let dir = bot_dir().ok_or("папка vkbot не найдена")?;
    let mut config = read_config(&dir);
    if let (Some(target), Some(source)) = (config.as_object_mut(), patch.as_object()) {
        for (key, value) in source {
            if key != "token" {
                target.insert(key.clone(), value.clone());
            }
        }
    }
    let text = serde_json::to_string_pretty(&config).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(CONFIG), text).map_err(|e| format!("{e}"))?;

    // Токен храним отдельным файлом (в сам config.json секреты не пишем).
    if let Some(token) = patch.get("token").and_then(Value::as_str) {
        if !token.trim().is_empty() {
            std::fs::write(dir.join(TOKEN_FILE), token.trim()).map_err(|e| format!("{e}"))?;
        }
    }
    Ok(status())
}

pub fn open_log() -> Result<(), String> {
    let dir = bot_dir().ok_or("папка vkbot не найдена")?;
    let log = dir.join("state").join("bot.log");
    if !log.is_file() {
        return Err("файл лога ещё не создан".into());
    }
    spawn_hidden(Path::new("cmd.exe"), &[std::ffi::OsStr::new("/c"), std::ffi::OsStr::new("start"), std::ffi::OsStr::new(""), log.as_os_str()], &dir)
}

// ── автозапуск (ярлык в папке «Автозагрузка») ────────────────────────

fn shortcut_path() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default();
    base.join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs")
        .join("Startup")
        .join(SHORTCUT_NAME)
}

fn shortcut_exists() -> bool {
    shortcut_path().is_file()
}

fn run_powershell(script: &str) -> Result<(), String> {
    use base64::Engine;
    let mut utf16: Vec<u8> = Vec::new();
    for unit in script.encode_utf16().chain(std::iter::once(0)) {
        utf16.extend_from_slice(&unit.to_le_bytes());
    }
    let encoded = base64::engine::general_purpose::STANDARD.encode(utf16);
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &encoded]);
    cmd.stdout(std::process::Stdio::null());
    cmd.stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().map_err(|e| format!("{e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("powershell код {:?}", out.status.code()))
    }
}

pub fn set_autostart(enabled: bool) -> Result<Value, String> {
    let dir = bot_dir().ok_or("папка vkbot не найдена")?;
    let lnk = shortcut_path();
    if !enabled {
        let script = format!(
            "if (Test-Path -LiteralPath '{path}') {{ Remove-Item -LiteralPath '{path}' -Force }}",
            path = lnk.display()
        );
        run_powershell(&script)?;
        return Ok(status());
    }

    // Автозапуск: трей (pythonw, без вспышки консоли), иначе батник.
    let tray = dir.join(TRAY_SCRIPT);
    let script_path = if tray.is_file() { tray } else { dir.join(SCRIPT) };
    let (target, arguments) = match find_pythonw() {
        Some(pythonw) => (pythonw.display().to_string(), format!("\"{}\"", script_path.display())),
        None => (dir.join("Start.bat").display().to_string(), String::new()),
    };
    let script = format!(
        "$ws = New-Object -ComObject WScript.Shell\n\
         $sc = $ws.CreateShortcut('{lnk}')\n\
         $sc.TargetPath = '{target}'\n\
         $sc.Arguments = '{args}'\n\
         $sc.WorkingDirectory = '{workdir}'\n\
         $sc.Description = 'Boltun VK Bot'\n\
         $sc.Save()\n",
        lnk = lnk.display(),
        target = target,
        args = arguments.replace('\'', "''"),
        workdir = dir.display()
    );
    run_powershell(&script)?;
    Ok(status())
}
