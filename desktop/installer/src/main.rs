#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::Deserialize;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::WindowBuilder;
use wry::WebViewBuilder;

static INNER_SETUP_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/inner-setup.exe"));
const INSTALLER_VERSION: &str = env!("AI_PROXY_INSTALLER_VERSION");
const UI_HTML: &str = include_str!("../ui.html");

/// The real file name of the installed application binary. The product is
/// marketed as "AI Proxy" but the Cargo binary target is `ai-proxy-desktop`,
/// and the NSIS payload installs it under that exact name. An earlier build
/// of this installer looked for "AI Proxy.exe", which does not exist, so
/// neither killing nor launching the app ever worked.
const APP_EXE_NAME: &str = "ai-proxy-desktop.exe";

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

#[derive(Debug, Clone)]
enum UserEvent {
    Eval(String),
    Drag,
    Minimize,
    Close,
    Install {
        launch_after: bool,
        desktop_shortcut: bool,
    },
    LaunchAndClose,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum IpcMsg {
    Ready,
    Drag,
    Minimize,
    Close,
    Install {
        #[serde(rename = "launchAfter")]
        launch_after: bool,
        #[serde(rename = "desktopShortcut")]
        desktop_shortcut: bool,
    },
    LaunchAndClose,
}

// ---------------------------------------------------------------------------
// CLI modes
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum RunMode {
    /// Interactive wizard window.
    Gui,
    /// Legacy silent install (`/S`): kill the app, install, exit. No relaunch —
    /// updater scripts shipped with app versions <= 0.5.0 relaunch the app
    /// themselves, so relaunching here would start it twice.
    Silent,
    /// Autonomous update (`/S --update`): wait for the running app to exit,
    /// install, relaunch it, and log every step to %TEMP%\ai-proxy-update.log.
    /// This mode exists because spawning PowerShell from the GUI-subsystem app
    /// proved unreliable (the child inherited invalid console handles and died
    /// before executing anything), so the whole orchestration lives in this
    /// binary instead of a script.
    Update {
        pid: Option<u32>,
        app_path: Option<PathBuf>,
    },
}

fn parse_run_mode(args: &[String]) -> RunMode {
    let silent = args
        .iter()
        .any(|a| a.eq_ignore_ascii_case("/s") || a.eq_ignore_ascii_case("--silent"));
    if !silent {
        return RunMode::Gui;
    }
    let wants_update = args.iter().any(|a| a.eq_ignore_ascii_case("--update"));
    if !wants_update {
        return RunMode::Silent;
    }
    let value_after = |flag: &str| -> Option<String> {
        args.iter()
            .position(|a| a.eq_ignore_ascii_case(flag))
            .and_then(|i| args.get(i + 1))
            .filter(|v| !v.starts_with('-') && !v.starts_with('/'))
            .cloned()
    };
    let pid = value_after("--app-pid").and_then(|v| v.parse::<u32>().ok());
    let app_path = value_after("--app-path")
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from);
    RunMode::Update { pid, app_path }
}

// ---------------------------------------------------------------------------
// Logging (update mode only — silent mode stays quiet by design)
// ---------------------------------------------------------------------------

struct UpdateLog {
    path: PathBuf,
}

impl UpdateLog {
    fn new() -> Self {
        Self {
            path: std::env::temp_dir().join("ai-proxy-update.log"),
        }
    }

    fn line(&self, msg: &str) {
        let stamp = chrono_lite_now();
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&self.path) {
            let _ = writeln!(f, "{stamp}  {msg}");
        }
    }
}

/// Local timestamp without pulling in chrono: seconds since epoch are enough
/// for a forensic log, but a readable local time is friendlier. Use the
/// system clock formatted through `time`-free arithmetic — simplest correct
/// approach is a UTC stamp derived from SystemTime.
fn chrono_lite_now() -> String {
    use std::time::SystemTime;
    let secs = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Civil-date conversion (Howard Hinnant's algorithm), UTC. The month count
    // is anchored to March, so January/February roll into the previous year —
    // the final adjustment puts them back.
    let secs = secs as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}:{s:02}Z")
}

// ---------------------------------------------------------------------------
// Install dir / exe resolution
// ---------------------------------------------------------------------------

fn default_install_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from(r"C:\Users\Public"))
        .join("AI Proxy")
}

/// Resolves the installed application binary inside the install directory.
/// Prefers the well-known binary name; if it is missing (a future rename),
/// falls back to the only non-uninstaller executable in the directory.
fn resolve_installed_exe(install_dir: &Path) -> PathBuf {
    let primary = install_dir.join(APP_EXE_NAME);
    if primary.exists() {
        return primary;
    }
    if let Ok(entries) = fs::read_dir(install_dir) {
        let candidates: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe"))
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| !n.eq_ignore_ascii_case("uninstall.exe"))
            })
            .collect();
        if candidates.len() == 1 {
            return candidates[0].clone();
        }
    }
    // Return the canonical path even when nothing exists yet: callers use it
    // for existence checks and logging, and a stable answer beats a guess.
    primary
}

fn installed_exe_path() -> PathBuf {
    resolve_installed_exe(&default_install_dir())
}

// ---------------------------------------------------------------------------
// Process management
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
fn pid_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut code: u32 = 0;
        let ok = GetExitCodeProcess(handle, &mut code);
        CloseHandle(handle);
        ok != 0 && code == STILL_ACTIVE as u32
    }
}

#[cfg(not(target_os = "windows"))]
fn pid_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

fn wait_for_pid_exit(pid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !pid_alive(pid) {
            return true;
        }
        thread::sleep(Duration::from_millis(250));
    }
    !pid_alive(pid)
}

#[cfg(target_os = "windows")]
fn hidden_command(program: &str) -> Command {
    use std::os::windows::process::CommandExt;
    let mut cmd = Command::new(program);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::null());
    cmd.stderr(Stdio::null());
    cmd
}

#[cfg(not(target_os = "windows"))]
fn hidden_command(program: &str) -> Command {
    Command::new(program)
}

/// Force-kills a specific process and its children. Used when the app ignores
/// the graceful-exit grace period during an update.
fn kill_pid_tree(pid: u32) {
    #[cfg(target_os = "windows")]
    {
        let mut tk = hidden_command("taskkill");
        tk.args(["/F", "/T", "/PID", &pid.to_string()]);
        let _ = tk.output();
    }
}

/// Decides whether a process is part of the installed application: either it
/// runs the well-known binary name (regardless of location) or its executable
/// lives inside the install directory (helper processes hold file locks too).
fn should_kill_process(image_name: &str, exe_path: &str, install_dir: &str) -> bool {
    if image_name.eq_ignore_ascii_case(APP_EXE_NAME) {
        return true;
    }
    // Byte-slicing a UTF-8 path at an arbitrary length can split a multi-byte
    // character, so compare case-folded strings instead of raw slices.
    if exe_path.is_empty() {
        return false;
    }
    let path_lower = exe_path.to_lowercase().replace('/', "\\");
    let dir_lower = install_dir.to_lowercase().replace('/', "\\");
    if !path_lower.starts_with(&dir_lower) {
        return false;
    }
    // The match must end at a path-separator boundary, otherwise a sibling
    // directory like "AI ProxyBackup" would count as inside the install dir.
    path_lower.as_bytes().get(dir_lower.len()) == Some(&b'\\')
}

#[cfg(target_os = "windows")]
fn enumerate_processes() -> Vec<(u32, String)> {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};

    let mut result = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return result;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let name_len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..name_len]);
                result.push((entry.th32ProcessID, name));
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    result
}

#[cfg(target_os = "windows")]
fn process_exe_path(pid: u32) -> Option<String> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(handle);
        if ok == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

#[cfg(target_os = "windows")]
fn terminate_pid(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if handle.is_null() {
            return false;
        }
        let ok = TerminateProcess(handle, 1);
        CloseHandle(handle);
        ok != 0
    }
}

/// Kills every process belonging to the installed application. Pure Toolhelp
/// implementation: an earlier version shelled out to PowerShell/WMI, which is
/// slow, heavyweight, and — being spawned from a GUI-subsystem binary with
/// inherited console handles — proved unreliable enough to silently abort the
/// whole update. Before that the target was "AI Proxy.exe", a file that never
/// existed, so the step was a no-op and locked installs silently failed.
#[cfg(target_os = "windows")]
fn kill_running_app() {
    let install_dir = default_install_dir().to_string_lossy().to_string();
    let self_pid = std::process::id();
    for (pid, name) in enumerate_processes() {
        if pid == self_pid {
            continue;
        }
        let path = process_exe_path(pid).unwrap_or_default();
        if should_kill_process(&name, &path, &install_dir) {
            terminate_pid(pid);
        }
    }
    thread::sleep(Duration::from_millis(350));
}

#[cfg(not(target_os = "windows"))]
fn kill_running_app() {}

#[cfg(target_os = "windows")]
fn detect_existing_version() -> Option<String> {
    let out = hidden_command("reg")
        .args([
            "query",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\AI Proxy",
            "/v",
            "DisplayVersion",
        ])
        .output()
        .ok()?;
    if out.status.success() {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            if line.contains("DisplayVersion") {
                if let Some(ver) = line.split_whitespace().last() {
                    return Some(ver.trim().to_string());
                }
            }
        }
    }
    if installed_exe_path().exists() {
        return Some("установлена".to_string());
    }
    None
}

#[cfg(not(target_os = "windows"))]
fn detect_existing_version() -> Option<String> {
    None
}

#[cfg(target_os = "windows")]
fn create_desktop_shortcut(exe: &Path) {
    let esc = |s: &str| s.replace('\'', "''");
    let script = format!(
        "$ws = New-Object -ComObject WScript.Shell; \
         $lnk = Join-Path ([Environment]::GetFolderPath('Desktop')) 'AI Proxy.lnk'; \
         $sc = $ws.CreateShortcut($lnk); \
         $sc.TargetPath = '{}'; \
         $sc.WorkingDirectory = '{}'; \
         $sc.Save()",
        esc(&exe.to_string_lossy()),
        esc(&exe.parent().unwrap_or(exe).to_string_lossy()),
    );
    let mut ps = hidden_command("powershell.exe");
    ps.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        &script,
    ]);
    let _ = ps.output();
}

#[cfg(not(target_os = "windows"))]
fn create_desktop_shortcut(_exe: &Path) {}

fn silent_install_args(args: &[String], force_update: bool) -> Vec<String> {
    let mut out = args.to_vec();
    let already_update = out.iter().any(|a| a.eq_ignore_ascii_case("/update"));
    if !already_update && (force_update || detect_existing_version().is_some()) {
        out.push("/UPDATE".to_string());
    }
    out
}

fn run_embedded_installer(silent: bool, extra_args: &[String]) -> Result<(), String> {
    if INNER_SETUP_BYTES.is_empty() {
        return Err("Внутренний пакет установки не встроен в эту dev-сборку.".to_string());
    }
    let temp_path = std::env::temp_dir().join(format!("ai-proxy-inner-{}.exe", std::process::id()));
    fs::write(&temp_path, INNER_SETUP_BYTES)
        .map_err(|e| format!("Не удалось распаковать установщик: {e}"))?;

    let mut cmd = Command::new(&temp_path);
    if silent {
        cmd.arg("/S");
    }
    for a in extra_args {
        if a != "/S" && a != "--silent" && !a.starts_with("--app-") && a != "--update" {
            cmd.arg(a);
        }
    }
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::null());
    cmd.stderr(Stdio::null());

    let status = cmd
        .status()
        .map_err(|e| format!("Не удалось запустить установщик: {e}"));
    let _ = fs::remove_file(&temp_path);

    let exit_status = status?;
    if !exit_status.success() {
        return Err(format!("Установщик завершился с кодом {:?}", exit_status.code()));
    }
    Ok(())
}

fn launch_exe(exe: &Path) -> Result<u32, String> {
    let child = Command::new(exe)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{e}"))?;
    Ok(child.id())
}

fn launch_installed_app() {
    let exe = installed_exe_path();
    if exe.exists() {
        let _ = launch_exe(&exe);
    }
}

// ---------------------------------------------------------------------------
// Autonomous update orchestration
// ---------------------------------------------------------------------------

/// Side effects of the update sequence, injectable so tests can drive the
/// orchestration without killing or launching real processes on the host.
struct UpdateOps<'a> {
    install: &'a dyn Fn() -> Result<(), String>,
    kill_apps: &'a dyn Fn(),
    fallback_exe: &'a dyn Fn() -> PathBuf,
}

/// Runs the full update sequence.
fn run_update_flow(
    pid: Option<u32>,
    app_path: Option<PathBuf>,
    log: &UpdateLog,
    ops: &UpdateOps,
) -> i32 {
    log.line(&format!(
        "=== update started: pid={pid:?} app_path={app_path:?} version={INSTALLER_VERSION} ==="
    ));

    // 1. Grace period: give the app time to close on its own.
    if let Some(pid) = pid {
        if pid_alive(pid) {
            log.line(&format!("waiting for app pid {pid} to exit (grace 20s)"));
            if wait_for_pid_exit(pid, Duration::from_secs(20)) {
                log.line("app exited gracefully");
            } else {
                log.line("app still alive after grace period, force killing");
                kill_pid_tree(pid);
                thread::sleep(Duration::from_millis(500));
                if pid_alive(pid) {
                    log.line("WARNING: app pid still alive after force kill");
                }
            }
        } else {
            log.line("app already exited");
        }
    }

    // 2. Make sure nothing in the install dir holds file locks.
    (ops.kill_apps)();
    thread::sleep(Duration::from_millis(400));

    // 3. Install the new version.
    log.line("running embedded installer");
    if let Err(err) = (ops.install)() {
        log.line(&format!("ERROR: install failed: {err}"));
        // Still try to relaunch the old version below: a failed update must
        // not leave the user with no running app at all.
    } else {
        log.line("install finished successfully");
    }

    thread::sleep(Duration::from_millis(400));

    // 4. Relaunch. Prefer the path the app was running from; fall back to
    // resolving the install dir.
    let target = app_path
        .filter(|p| p.exists())
        .unwrap_or_else(|| (ops.fallback_exe)());
    if target.exists() {
        let mut launched = false;
        for attempt in 1..=2 {
            match launch_exe(&target) {
                Ok(child_pid) => {
                    log.line(&format!(
                        "relaunched '{}' as pid {child_pid} (attempt {attempt})",
                        target.display()
                    ));
                    launched = true;
                    break;
                }
                Err(err) => {
                    log.line(&format!(
                        "relaunch attempt {attempt} failed for '{}': {err}",
                        target.display()
                    ));
                    thread::sleep(Duration::from_millis(1200));
                }
            }
        }
        if !launched {
            log.line("ERROR: could not relaunch the app");
            return 2;
        }
    } else {
        log.line(&format!(
            "ERROR: no app executable found at '{}'",
            target.display()
        ));
        return 2;
    }

    log.line("=== update finished ===");
    0
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

fn send_eval(proxy: &EventLoopProxy<UserEvent>, js: String) {
    let _ = proxy.send_event(UserEvent::Eval(js));
}

/// Suppresses the 1px border DWM draws around borderless windows on Windows 11.
/// DWMWA_COLOR_NONE (0xFFFFFFFE) is the documented opt-out; on failure the
/// fallback paints the border in the window background color so it stays invisible.
#[cfg(target_os = "windows")]
fn suppress_dwm_border(window: &tao::window::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;
    const FALLBACK_BG: u32 = 0x0018_1818; // matches ui.html dark background
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(win) = handle.as_raw() else {
        return;
    };
    let hwnd = win.hwnd.get() as windows_sys::Win32::Foundation::HWND;
    unsafe {
        let mut color: u32 = DWMWA_COLOR_NONE;
        let hr = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &color as *const u32 as *const core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
        if hr != 0 {
            color = FALLBACK_BG;
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                &color as *const u32 as *const core::ffi::c_void,
                std::mem::size_of::<u32>() as u32,
            );
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn suppress_dwm_border(_window: &tao::window::Window) {}


fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse_run_mode(&args) {
        RunMode::Silent => {
            kill_running_app();
            let installer_args = silent_install_args(&args, false);
            match run_embedded_installer(true, &installer_args) {
                Ok(()) => std::process::exit(0),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            }
        }
        RunMode::Update { pid, app_path } => {
            let log = UpdateLog::new();
            let ops = UpdateOps {
                install: &|| run_embedded_installer(true, &["/UPDATE".to_string()]),
                kill_apps: &kill_running_app,
                fallback_exe: &installed_exe_path,
            };
            let code = run_update_flow(pid, app_path, &log, &ops);
            std::process::exit(code);
        }
        RunMode::Gui => {}
    }

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window = WindowBuilder::new()
        .with_title("Установка AI Proxy")
        .with_inner_size(LogicalSize::new(500.0, 410.0))
        .with_decorations(false)
        .with_resizable(false)
        .build(&event_loop)
        .expect("build setup window");

    // primary_monitor() can be unreliable on some multi-monitor setups; fall back
    // to the first available monitor so the window never stays at the default
    // top-left position. Centering uses physical units consistently.
    let monitor = event_loop
        .primary_monitor()
        .or_else(|| event_loop.available_monitors().next());
    if let Some(monitor) = monitor {
        let screen = monitor.size();
        let win = window.outer_size();
        let origin = monitor.position();
        let x = origin.x + (screen.width as i32 - win.width as i32) / 2;
        let y = origin.y + (screen.height as i32 - win.height as i32) / 2;
        window.set_outer_position(PhysicalPosition::new(x.max(origin.x), y.max(origin.y)));
    }

    suppress_dwm_border(&window);

    let proxy_ipc = proxy.clone();
    let webview_res = WebViewBuilder::new()
        .with_html(UI_HTML)
        .with_ipc_handler(move |req| {
            if let Ok(msg) = serde_json::from_str::<IpcMsg>(req.body()) {
                match msg {
                    IpcMsg::Ready => {
                        let payload = serde_json::json!({
                            "version": INSTALLER_VERSION,
                            "installDir": default_install_dir().to_string_lossy(),
                            "existingVersion": detect_existing_version(),
                        });
                        send_eval(
                            &proxy_ipc,
                            format!("window.__SETUP_INIT__({})", payload),
                        );
                    }
                    IpcMsg::Drag => {
                        let _ = proxy_ipc.send_event(UserEvent::Drag);
                    }
                    IpcMsg::Minimize => {
                        let _ = proxy_ipc.send_event(UserEvent::Minimize);
                    }
                    IpcMsg::Close => {
                        let _ = proxy_ipc.send_event(UserEvent::Close);
                    }
                    IpcMsg::Install {
                        launch_after,
                        desktop_shortcut,
                    } => {
                        let _ = proxy_ipc.send_event(UserEvent::Install {
                            launch_after,
                            desktop_shortcut,
                        });
                    }
                    IpcMsg::LaunchAndClose => {
                        let _ = proxy_ipc.send_event(UserEvent::LaunchAndClose);
                    }
                }
            }
        })
        .build(&window);

    let webview = match webview_res {
        Ok(wv) => wv,
        Err(_) => {
            // Fallback to native installer if WebView2 is not available on this host
            kill_running_app();
            let _ = run_embedded_installer(false, &args);
            return;
        }
    };

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(ev) => match ev {
                UserEvent::Eval(js) => {
                    let _ = webview.evaluate_script(&js);
                }
                UserEvent::Drag => {
                    let _ = window.drag_window();
                }
                UserEvent::Minimize => {
                    window.set_minimized(true);
                }
                UserEvent::Close => {
                    *control_flow = ControlFlow::Exit;
                }
                UserEvent::LaunchAndClose => {
                    launch_installed_app();
                    *control_flow = ControlFlow::Exit;
                }
                UserEvent::Install {
                    launch_after,
                    desktop_shortcut,
                } => {
                    let p = proxy.clone();
                    thread::spawn(move || {
                        send_eval(&p, "window.__SETUP_PROGRESS__(18, 'Остановка запущенных процессов...')".into());
                        kill_running_app();

                        send_eval(&p, "window.__SETUP_PROGRESS__(42, 'Установка файлов AI Proxy...')".into());
                        let installer_args = silent_install_args(&[], false);
                        if let Err(err) = run_embedded_installer(true, &installer_args) {
                            let err_json = serde_json::to_string(&err).unwrap_or_else(|_| "\"Ошибка установки\"".into());
                            send_eval(&p, format!("window.__SETUP_ERROR__({err_json})"));
                            return;
                        }

                        if desktop_shortcut {
                            send_eval(&p, "window.__SETUP_PROGRESS__(84, 'Создание ярлыка на рабочем столе...')".into());
                            let exe = installed_exe_path();
                            if exe.exists() {
                                create_desktop_shortcut(&exe);
                            }
                        }

                        if launch_after {
                            send_eval(&p, "window.__SETUP_PROGRESS__(96, 'Запуск AI Proxy...')".into());
                            launch_installed_app();
                        }

                        send_eval(&p, format!("window.__SETUP_DONE__({launch_after})"));
                    });
                }
            },
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parse_mode_gui_without_flags() {
        assert_eq!(parse_run_mode(&args(&[])), RunMode::Gui);
        assert_eq!(parse_run_mode(&args(&["--update"])), RunMode::Gui);
    }

    #[test]
    fn parse_mode_plain_silent() {
        assert_eq!(parse_run_mode(&args(&["/S"])), RunMode::Silent);
        assert_eq!(parse_run_mode(&args(&["/s"])), RunMode::Silent);
        assert_eq!(parse_run_mode(&args(&["--silent"])), RunMode::Silent);
    }

    #[test]
    fn parse_mode_update_with_pid_and_path() {
        let mode = parse_run_mode(&args(&[
            "/S",
            "--update",
            "--app-pid",
            "1234",
            "--app-path",
            r"C:\Users\X\AppData\Local\AI Proxy\ai-proxy-desktop.exe",
        ]));
        match mode {
            RunMode::Update { pid, app_path } => {
                assert_eq!(pid, Some(1234));
                assert_eq!(
                    app_path,
                    Some(PathBuf::from(
                        r"C:\Users\X\AppData\Local\AI Proxy\ai-proxy-desktop.exe"
                    ))
                );
            }
            other => panic!("expected update mode, got {other:?}"),
        }
    }

    #[test]
    fn parse_mode_update_tolerates_missing_values() {
        match parse_run_mode(&args(&["/S", "--update"])) {
            RunMode::Update { pid, app_path } => {
                assert_eq!(pid, None);
                assert_eq!(app_path, None);
            }
            other => panic!("expected update mode, got {other:?}"),
        }
        // A flag position at the end of argv or followed by another flag must
        // not swallow the next switch as its value.
        match parse_run_mode(&args(&["/S", "--update", "--app-pid", "--app-path"])) {
            RunMode::Update { pid, app_path } => {
                assert_eq!(pid, None);
                assert_eq!(app_path, None);
            }
            other => panic!("expected update mode, got {other:?}"),
        }
    }

    #[test]
    fn resolve_exe_prefers_canonical_name() {
        let dir = std::env::temp_dir().join(format!("aipx-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let canonical = dir.join(APP_EXE_NAME);
        fs::write(&canonical, b"x").unwrap();
        fs::write(dir.join("uninstall.exe"), b"x").unwrap();
        assert_eq!(resolve_installed_exe(&dir), canonical);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_exe_falls_back_to_single_candidate() {
        let dir = std::env::temp_dir().join(format!("aipx-test-fallback-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let other = dir.join("renamed-future-binary.exe");
        fs::write(&other, b"x").unwrap();
        fs::write(dir.join("uninstall.exe"), b"x").unwrap();
        assert_eq!(resolve_installed_exe(&dir), other);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_exe_returns_canonical_when_nothing_exists() {
        let dir = std::env::temp_dir().join(format!("aipx-test-empty-{}", std::process::id()));
        let resolved = resolve_installed_exe(&dir);
        assert_eq!(resolved, dir.join(APP_EXE_NAME));
    }

    #[test]
    fn pid_liveness_tracks_real_processes() {
        assert!(!pid_alive(u32::MAX - 1));
        let mut child = hidden_command("powershell.exe")
            .args(["-NoProfile", "-Command", "Start-Sleep -Seconds 30"])
            .spawn()
            .expect("spawn sleeper");
        assert!(pid_alive(child.id()));
        let _ = child.kill();
        let _ = child.wait();
        for _ in 0..40 {
            if !pid_alive(child.id()) {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        panic!("pid should report dead after kill");
    }

    #[test]
    fn wait_for_pid_exit_notices_termination() {
        let mut child = hidden_command("powershell.exe")
            .args(["-NoProfile", "-Command", "Start-Sleep -Seconds 30"])
            .spawn()
            .expect("spawn sleeper");
        let pid = child.id();
        let waiter = thread::spawn(move || wait_for_pid_exit(pid, Duration::from_secs(10)));
        thread::sleep(Duration::from_millis(300));
        let _ = child.kill();
        let _ = child.wait();
        assert!(waiter.join().expect("join waiter"));
    }

    #[test]
    fn update_flow_waits_installs_and_relaunches() {
        // Simulate the running app with a short-lived process: it exits on its
        // own within the grace period, exercising the graceful-exit wait path
        // without slowing the test down.
        let mut fake_app = hidden_command("powershell.exe")
            .args(["-NoProfile", "-Command", "Start-Sleep -Milliseconds 600"])
            .spawn()
            .expect("spawn fake app");
        let app_pid = fake_app.id();

        // Relaunch target: the system powershell binary in place (copying it
        // would trip AV heuristics, and spawning it harmlessly exits).
        let sys_exe = PathBuf::from(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe");
        if !sys_exe.exists() {
            return; // non-windows CI runners: nothing meaningful to assert
        }

        let dir = std::env::temp_dir().join(format!("aipx-flow-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let log = UpdateLog {
            path: dir.join("update.log"),
        };
        let install_called = std::cell::Cell::new(false);
        let kill_called = std::cell::Cell::new(false);
        let ops = UpdateOps {
            install: &|| {
                install_called.set(true);
                Ok(())
            },
            kill_apps: &|| kill_called.set(true),
            fallback_exe: &|| PathBuf::from(r"C:\nonexistent\fallback.exe"),
        };
        let code = run_update_flow(Some(app_pid), Some(sys_exe.clone()), &log, &ops);

        assert_eq!(code, 0);
        assert!(install_called.get());
        assert!(kill_called.get());
        let log_text = fs::read_to_string(&log.path).expect("log written");
        assert!(log_text.contains("update started"));
        assert!(log_text.contains("install finished successfully"));
        assert!(log_text.contains("relaunched"));
        assert!(log_text.contains("update finished"));

        let _ = fake_app.kill();
        let _ = fake_app.wait();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn kill_pid_tree_terminates_process() {
        let mut child = hidden_command("powershell.exe")
            .args(["-NoProfile", "-Command", "Start-Sleep -Seconds 60"])
            .spawn()
            .expect("spawn victim");
        let pid = child.id();
        assert!(pid_alive(pid));
        kill_pid_tree(pid);
        for _ in 0..60 {
            if !pid_alive(pid) {
                let _ = child.wait();
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
        let _ = child.kill();
        let _ = child.wait();
        panic!("kill_pid_tree did not terminate the process");
    }

    #[test]
    fn update_flow_reports_relaunch_failure_but_still_installs() {
        let dir = std::env::temp_dir().join(format!("aipx-flowfail-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let log = UpdateLog {
            path: dir.join("update.log"),
        };
        let install_called = std::cell::Cell::new(false);
        let kill_called = std::cell::Cell::new(false);
        let missing = dir.join("does-not-exist.exe");
        let ops = UpdateOps {
            install: &|| {
                install_called.set(true);
                Ok(())
            },
            kill_apps: &|| kill_called.set(true),
            fallback_exe: &|| dir.join("also-missing.exe"),
        };
        let code = run_update_flow(None, Some(missing), &log, &ops);
        assert_eq!(code, 2);
        assert!(install_called.get());
        assert!(kill_called.get());
        let log_text = fs::read_to_string(&log.path).expect("log written");
        assert!(log_text.contains("install finished successfully"));
        assert!(log_text.contains("ERROR"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn should_kill_matches_name_and_install_dir() {
        let dir = r"C:\Users\Admin\AppData\Local\AI Proxy";
        // The well-known binary name matches anywhere.
        assert!(should_kill_process("ai-proxy-desktop.exe", "", dir));
        assert!(should_kill_process("AI-PROXY-DESKTOP.EXE", r"D:\other\place.exe", dir));
        // Other binaries match only inside the install dir.
        assert!(should_kill_process(
            "helper.exe",
            r"C:\Users\Admin\AppData\Local\AI Proxy\helper.exe",
            dir
        ));
        assert!(!should_kill_process(
            "helper.exe",
            r"C:\Users\Admin\Documents\helper.exe",
            dir
        ));
        // Case-insensitive directory matching.
        assert!(should_kill_process(
            "helper.exe",
            r"c:\users\admin\appdata\local\ai proxy\helper.exe",
            dir
        ));
        // A sibling directory with a shared prefix must not match.
        assert!(!should_kill_process(
            "helper.exe",
            r"C:\Users\Admin\AppData\Local\AI ProxyBackup\helper.exe",
            dir
        ));
        // Empty path never matches on its own.
        assert!(!should_kill_process("something-else.exe", "", dir));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn enumeration_finds_own_process() {
        let own = std::process::id();
        let procs = enumerate_processes();
        assert!(procs.len() > 20, "process list suspiciously short");
        assert!(procs.iter().any(|(pid, _)| *pid == own));
        let path = process_exe_path(own).expect("own exe path");
        assert!(path.to_lowercase().contains("ai_proxy_setup"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn terminate_pid_kills_victim() {
        let mut victim = hidden_command("powershell.exe")
            .args(["-NoProfile", "-Command", "Start-Sleep -Seconds 60"])
            .spawn()
            .expect("spawn victim");
        let pid = victim.id();
        assert!(terminate_pid(pid));
        for _ in 0..60 {
            if !pid_alive(pid) {
                let _ = victim.wait();
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
        let _ = victim.kill();
        let _ = victim.wait();
        panic!("terminate_pid did not kill the victim");
    }

    #[test]
    fn timestamp_is_civil_datetime() {
        let ts = chrono_lite_now();
        assert_eq!(ts.len(), 20);
        assert!(ts.ends_with('Z'));
        assert_eq!(&ts[4..5], "-");
        assert_eq!(&ts[10..11], " ");
    }

    #[test]
    fn silent_install_args_force_update_once() {
        let plain = silent_install_args(&args(&["/S"]), true);
        assert!(plain.iter().any(|a| a == "/UPDATE"));
        let already = silent_install_args(&args(&["/S", "/UPDATE"]), true);
        assert_eq!(already.iter().filter(|a| *a == "/UPDATE").count(), 1);
    }
}
