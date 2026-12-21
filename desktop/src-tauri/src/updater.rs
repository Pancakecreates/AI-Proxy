use futures::StreamExt;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
#[cfg(target_os = "windows")]
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_opener::OpenerExt;

const GITHUB_RELEASES_LATEST_URL: &str =
    "https://api.github.com/repos/Pancakecreates/AI-Proxy/releases/latest";
const GITHUB_RELEASES_LIST_URL: &str =
    "https://api.github.com/repos/Pancakecreates/AI-Proxy/releases?per_page=100";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub release_url: String,
    pub release_notes: String,
    pub asset_name: Option<String>,
    pub asset_url: Option<String>,
    pub asset_size: Option<u64>,
    pub asset_sha256_url: Option<String>,
    pub published_at: Option<String>,
    pub checked_at: String,
    #[serde(default)]
    pub is_prerelease: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateDownloadProgress {
    pub phase: String,
    pub downloaded: u64,
    pub total: u64,
    pub percent: f64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateDownloadState {
    pub version: String,
    pub ready: bool,
    pub downloading: bool,
    pub percent: f64,
    pub message: String,
    pub path: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
struct DownloadedUpdate {
    version: String,
    path: PathBuf,
    asset_name: String,
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    direct_exe: bool,
}

static DOWNLOADED_UPDATE: OnceLock<tokio::sync::Mutex<Option<DownloadedUpdate>>> = OnceLock::new();
static DOWNLOAD_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

fn downloaded_slot() -> &'static tokio::sync::Mutex<Option<DownloadedUpdate>> {
    DOWNLOADED_UPDATE.get_or_init(|| tokio::sync::Mutex::new(None))
}

fn download_lock() -> &'static tokio::sync::Mutex<()> {
    DOWNLOAD_LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn parse_version_parts(raw: &str) -> ((u64, u64, u64), Option<String>) {
    let cleaned = raw.trim().trim_start_matches(['v', 'V']);
    let without_build = cleaned.split('+').next().unwrap_or(cleaned);
    let (core, pre) = match without_build.split_once('-') {
        Some((core, pre)) => (core, Some(pre.to_string())),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next().and_then(|p| p.parse::<u64>().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|p| p.parse::<u64>().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|p| p.parse::<u64>().ok()).unwrap_or(0);
    ((major, minor, patch), pre)
}

fn compare_prerelease(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let mut a_parts = a.split('.');
    let mut b_parts = b.split('.');
    loop {
        match (a_parts.next(), b_parts.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(xn), Ok(yn)) => xn.cmp(&yn),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => x.cmp(y),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

pub(crate) fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (a_core, a_pre) = parse_version_parts(a);
    let (b_core, b_pre) = parse_version_parts(b);
    if a_core != b_core {
        return a_core.cmp(&b_core);
    }
    match (a_pre, b_pre) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a_pre), Some(b_pre)) => compare_prerelease(&a_pre, &b_pre),
    }
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    compare_versions(latest, current) == std::cmp::Ordering::Greater
}

fn is_version_tag(raw: &str) -> bool {
    let cleaned = raw.trim().trim_start_matches(['v', 'V']);
    let core = cleaned.split(['-', '+']).next().unwrap_or(cleaned);
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
}

struct SelectedAsset<'a> {
    name: &'a str,
    url: &'a str,
    size: Option<u64>,
    sha256_url: Option<&'a str>,
}

fn is_direct_update_asset_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    (lower.ends_with(".exe") || lower.ends_with(".zip"))
        && lower.contains("update")
        && !lower.contains("setup")
        && !lower.contains("installer")
}

fn is_direct_update_zip_name(name: &str) -> bool {
    is_direct_update_asset_name(name) && name.to_lowercase().ends_with(".zip")
}

fn select_platform_asset<'a>(assets: &'a [serde_json::Value]) -> Option<SelectedAsset<'a>> {
    let mut best: Option<(i32, &'a str, &'a str, Option<u64>, bool)> = None;

    for asset in assets {
        let Some(name) = asset.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(url) = asset.get("browser_download_url").and_then(|v| v.as_str()) else {
            continue;
        };
        let size = asset.get("size").and_then(|v| v.as_u64());
        let lower = name.to_lowercase();
        if lower.ends_with(".sig") || lower.ends_with(".json") || lower.ends_with(".sha256") {
            continue;
        }

        let direct_exe = cfg!(target_os = "windows") && is_direct_update_asset_name(name);
        let score = if cfg!(target_os = "windows") {
            if direct_exe && lower.ends_with(".zip") {
                130
            } else if direct_exe {
                120
            } else if lower.contains("setup") && lower.ends_with(".exe") {
                100
            } else if lower.ends_with(".exe") {
                90
            } else if lower.ends_with(".msi") {
                80
            } else {
                0
            }
        } else if cfg!(target_os = "macos") {
            if lower.contains("universal") && lower.ends_with(".dmg") {
                100
            } else if cfg!(target_arch = "aarch64")
                && (lower.contains("aarch64") || lower.contains("arm64"))
                && lower.ends_with(".dmg")
            {
                95
            } else if lower.ends_with(".dmg") {
                80
            } else if lower.ends_with(".app.tar.gz") {
                70
            } else {
                0
            }
        } else if lower.ends_with(".appimage") {
            100
        } else if lower.ends_with(".deb") {
            90
        } else if lower.ends_with(".rpm") {
            70
        } else {
            0
        };

        if score > 0 && best.map(|b| score > b.0).unwrap_or(true) {
            best = Some((score, name, url, size, direct_exe));
        }
    }

    let (_, name, url, size, _direct_exe) = best?;
    let sha_name = format!("{name}.sha256");
    let sha256_url = assets.iter().find_map(|candidate| {
        let candidate_name = candidate.get("name").and_then(|v| v.as_str())?;
        if candidate_name.eq_ignore_ascii_case(sha_name.as_str()) {
            candidate.get("browser_download_url").and_then(|v| v.as_str())
        } else {
            None
        }
    });
    Some(SelectedAsset {
        name,
        url,
        size,
        sha256_url,
    })
}

fn update_info_from_release(current: String, body: &serde_json::Value) -> AppUpdateInfo {
    let tag = body
        .get("tag_name")
        .and_then(|v| v.as_str())
        .or_else(|| body.get("name").and_then(|v| v.as_str()))
        .unwrap_or(&current);
    let latest_version = tag.trim().trim_start_matches(['v', 'V']).to_string();
    let release_url = body
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or("https://github.com/Pancakecreates/AI-Proxy/releases/latest")
        .to_string();
    let release_notes = body
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let published_at = body
        .get("published_at")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let assets = body
        .get("assets")
        .and_then(|v| v.as_array())
        .map(|a| a.as_slice())
        .unwrap_or(&[]);
    let selected = select_platform_asset(assets);
    let flagged_prerelease = body
        .get("prerelease")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let is_prerelease = flagged_prerelease || parse_version_parts(&latest_version).1.is_some();

    AppUpdateInfo {
        has_update: is_newer_version(&current, &latest_version),
        current_version: current,
        latest_version,
        release_url,
        release_notes,
        asset_name: selected.as_ref().map(|s| s.name.to_string()),
        asset_url: selected.as_ref().map(|s| s.url.to_string()),
        asset_size: selected.as_ref().and_then(|s| s.size),
        asset_sha256_url: selected
            .as_ref()
            .and_then(|s| s.sha256_url.map(str::to_string)),
        published_at,
        checked_at: chrono::Utc::now().to_rfc3339(),
        is_prerelease,
    }
}

fn newest_release_with_asset<'a>(
    releases: &'a [serde_json::Value],
) -> Option<&'a serde_json::Value> {
    let mut best: Option<(&'a str, &'a serde_json::Value)> = None;
    for release in releases {
        if release
            .get("draft")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            continue;
        }
        let Some(tag) = release.get("tag_name").and_then(|v| v.as_str()) else {
            continue;
        };
        if !is_version_tag(tag) {
            continue;
        }
        let version = tag.trim().trim_start_matches(['v', 'V']);
        let assets = release
            .get("assets")
            .and_then(|v| v.as_array())
            .map(|a| a.as_slice())
            .unwrap_or(&[]);
        if select_platform_asset(assets).is_none() {
            continue;
        }
        let replace = match best {
            None => true,
            Some((best_version, _)) => {
                compare_versions(version, best_version) == std::cmp::Ordering::Greater
            }
        };
        if replace {
            best = Some((version, release));
        }
    }
    best.map(|(_, release)| release)
}

async fn fetch_releases_json(
    client: &reqwest::Client,
    url: &str,
) -> Result<serde_json::Value, String> {
    let resp = client
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("Failed to query GitHub Releases: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("GitHub Releases returned status {}", resp.status()));
    }
    resp.json().await.map_err(|e| e.to_string())
}

pub async fn check_for_updates(include_prereleases: bool) -> Result<AppUpdateInfo, String> {
    let current = env!("CARGO_PKG_VERSION").to_string();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent("AI-Proxy-Desktop")
        .build()
        .map_err(|e| e.to_string())?;

    if !include_prereleases {
        let body = fetch_releases_json(&client, GITHUB_RELEASES_LATEST_URL).await?;
        return Ok(update_info_from_release(current, &body));
    }

    let body = fetch_releases_json(&client, GITHUB_RELEASES_LIST_URL).await?;
    let releases = body
        .as_array()
        .ok_or_else(|| "GitHub Releases returned an unexpected response".to_string())?;
    let release = newest_release_with_asset(releases)
        .ok_or_else(|| "No releases with installable files for this platform".to_string())?;
    Ok(update_info_from_release(current, release))
}

fn emit_progress(app: &AppHandle, phase: &str, downloaded: u64, total: u64, message: impl Into<String>) {
    let percent = if total > 0 {
        ((downloaded as f64 / total as f64) * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };
    let _ = app.emit(
        "app-update-progress",
        UpdateDownloadProgress {
            phase: phase.to_string(),
            downloaded,
            total,
            percent,
            message: message.into(),
        },
    );
}

#[cfg(target_os = "windows")]
const APP_EXE_NAME: &str = "ai-proxy-desktop.exe";

#[cfg(target_os = "windows")]
fn update_helper_log_path() -> PathBuf {
    std::env::temp_dir().join("ai-proxy-update-helper.log")
}

#[cfg(target_os = "windows")]
fn update_helper_log(line: &str) {
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(update_helper_log_path())
    {
        let _ = writeln!(file, "{} {}", chrono::Local::now().to_rfc3339(), line);
    }
}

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
        let mut code = 0u32;
        let ok = GetExitCodeProcess(handle, &mut code);
        CloseHandle(handle);
        ok != 0 && code == STILL_ACTIVE as u32
    }
}

#[cfg(target_os = "windows")]
fn wait_for_pid_exit(pid: u32, timeout: std::time::Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    while std::time::Instant::now() < deadline {
        if !pid_alive(pid) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    !pid_alive(pid)
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn is_version_dir_name(raw: &str) -> bool {
    let cleaned = raw.trim().trim_start_matches(['v', 'V']);
    let core = cleaned.split('-').next().unwrap_or(cleaned);
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
}

#[cfg(target_os = "windows")]
pub(crate) fn exe_is_inside_version_dir(exe: &Path) -> bool {
    let Some(version_dir) = exe.parent() else {
        return false;
    };
    let version_is_dir = version_dir
        .file_name()
        .and_then(|v| v.to_str())
        .map(is_version_dir_name)
        .unwrap_or(false);
    let under_versions = version_dir
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|v| v.to_str())
        .map(|v| v.eq_ignore_ascii_case("versions"))
        .unwrap_or(false);
    version_is_dir && under_versions
}

#[cfg(target_os = "windows")]
fn install_root_for_exe(exe: &Path) -> PathBuf {
    if exe_is_inside_version_dir(exe) {
        if let Some(root) = exe
            .parent()
            .and_then(|version_dir| version_dir.parent())
            .and_then(|versions_dir| versions_dir.parent())
        {
            return root.to_path_buf();
        }
    }
    exe.parent().unwrap_or(exe).to_path_buf()
}

#[cfg(target_os = "windows")]
fn latest_versioned_exe(install_root: &Path, current_version: &str) -> Option<(String, PathBuf)> {
    let entries = fs::read_dir(install_root.join("versions")).ok()?;
    let mut best: Option<(String, PathBuf)> = None;
    for entry in entries.flatten() {
        if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let version = entry.file_name().to_string_lossy().to_string();
        if !is_version_dir_name(&version) || !is_newer_version(current_version, &version) {
            continue;
        }
        let exe = entry.path().join(APP_EXE_NAME);
        if !exe.is_file() {
            continue;
        }
        let replace = match &best {
            None => true,
            Some((best_version, _)) => is_newer_version(best_version, &version),
        };
        if replace {
            best = Some((version, exe));
        }
    }
    best
}

#[cfg(target_os = "windows")]
fn spawn_detached_exe(exe: &Path, args: &[String]) -> Result<u32, String> {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    const DETACHED_PROCESS: u32 = 0x00000008;

    let mut cmd = std::process::Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
    cmd.spawn()
        .map(|child| child.id())
        .map_err(|e| format!("{}: {e}", exe.display()))
}

#[cfg(target_os = "windows")]
pub fn delegate_to_newest_version_if_needed() -> bool {
    let Ok(current_exe) = std::env::current_exe() else {
        return false;
    };
    if exe_is_inside_version_dir(&current_exe) {
        return false;
    }
    let install_root = install_root_for_exe(current_exe.as_path());
    let Some((_, target)) = latest_versioned_exe(&install_root, env!("CARGO_PKG_VERSION")) else {
        return false;
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    spawn_detached_exe(&target, &args).is_ok()
}

#[cfg(not(target_os = "windows"))]
pub fn delegate_to_newest_version_if_needed() -> bool {
    false
}

#[cfg(target_os = "windows")]
fn flag_value(args: &[String], flag: &str) -> Option<String> {
    let pos = args.iter().position(|arg| arg == flag)?;
    args.get(pos + 1)
        .filter(|value| !value.starts_with("--"))
        .cloned()
}

#[cfg(target_os = "windows")]
fn copy_update_binary(source: &Path, target: &Path) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create the version folder: {e}"))?;
    }
    let tmp = target.with_file_name(format!("{APP_EXE_NAME}.new"));
    let mut last_error = "unknown copy error".to_string();
    for _ in 0..40 {
        match fs::copy(source, &tmp) {
            Ok(_) => {
                if target.exists() {
                    if let Err(err) = fs::remove_file(target) {
                        last_error = format!("Failed to replace the version file: {err}");
                        std::thread::sleep(std::time::Duration::from_millis(250));
                        continue;
                    }
                }
                match fs::rename(&tmp, target) {
                    Ok(()) => return Ok(()),
                    Err(err) => {
                        last_error = format!("Failed to save the version file: {err}");
                    }
                }
            }
            Err(err) => {
                last_error = format!("Failed to copy the new exe: {err}");
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    let _ = fs::remove_file(&tmp);
    Err(last_error)
}

#[cfg(target_os = "windows")]
fn write_registry_display_version(key: &windows_registry::Key, version: &str) -> Result<(), String> {
    key.set_string("DisplayVersion", version)
        .map_err(|e| format!("Failed to update DisplayVersion: {e}"))?;
    // Tauri derives the publisher from the identifier (com.pancakecreates.*),
    // so installs made before the bundle set it explicitly show a lowercase
    // name in Settings. Rewrite it on update; harmless when already correct.
    let _ = key.set_string("Publisher", "Pancakecreates");
    Ok(())
}

#[cfg(target_os = "windows")]
fn refresh_installed_version_registry(version: &str) -> Result<(), String> {
    use windows_registry::CURRENT_USER;
    let key = CURRENT_USER
        .options()
        .write()
        .open(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\AI Proxy")
        .map_err(|e| format!("Failed to open the Windows registry installation entry: {e}"))?;
    write_registry_display_version(&key, version)
}

#[cfg(target_os = "windows")]
fn refresh_autostart_registry(install_root: &Path) -> Result<bool, String> {
    use windows_registry::CURRENT_USER;
    let Ok(key) = CURRENT_USER
        .options()
        .read()
        .write()
        .open(r"Software\Microsoft\Windows\CurrentVersion\Run")
    else {
        return Ok(false);
    };
    let Ok(current) = key.get_string("AI Proxy") else {
        return Ok(false);
    };
    let root_exe = install_root.join(APP_EXE_NAME);
    let root_lower = install_root.to_string_lossy().to_lowercase();
    let current_lower = current.to_lowercase();
    let points_into_install = current_lower.contains(&root_lower);
    let points_into_versions = current_lower.contains(r"\versions\");
    if !points_into_install && !points_into_versions {
        return Ok(false);
    }
    let desired = format!("\"{}\" --minimized", root_exe.display());
    if current.eq_ignore_ascii_case(&desired) {
        return Ok(false);
    }
    key.set_string("AI Proxy", &desired)
        .map_err(|e| format!("Failed to refresh autostart registry entry: {e}"))?;
    Ok(true)
}

#[cfg(target_os = "windows")]
fn cleanup_old_versions(install_root: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(install_root.join("versions")) else {
        return;
    };
    let mut versions: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter(|entry| entry.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|entry| (entry.file_name().to_string_lossy().to_string(), entry.path()))
        .filter(|(version, _)| is_version_dir_name(version))
        .collect();
    versions.sort_by(|a, b| compare_versions(&b.0, &a.0));
    for (version, path) in versions.into_iter().skip(keep) {
        match fs::remove_dir_all(&path) {
            Ok(()) => update_helper_log(&format!("removed old version {version}")),
            Err(err) => update_helper_log(&format!(
                "WARNING: could not remove old version {version}: {err}"
            )),
        }
    }
}

#[cfg(target_os = "windows")]
fn run_direct_update_helper(args: &[String]) -> i32 {
    update_helper_log(&format!(
        "=== direct update helper started: version={} args={args:?} ===",
        env!("CARGO_PKG_VERSION")
    ));

    let Some(install_root) = flag_value(args, "--install-root").map(PathBuf::from) else {
        update_helper_log("ERROR: missing --install-root");
        return 2;
    };
    let Some(version) = flag_value(args, "--version") else {
        update_helper_log("ERROR: missing --version");
        return 2;
    };
    let pid = flag_value(args, "--app-pid").and_then(|v| v.parse::<u32>().ok());

    if compare_versions(env!("CARGO_PKG_VERSION"), &version) != std::cmp::Ordering::Equal {
        update_helper_log(&format!(
            "ERROR: package version mismatch: binary={} requested={version}",
            env!("CARGO_PKG_VERSION")
        ));
        return 2;
    }

    let safe_version: String = version
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' })
        .collect();
    let target = install_root
        .join("versions")
        .join(&safe_version)
        .join(APP_EXE_NAME);
    let Ok(source) = std::env::current_exe() else {
        update_helper_log("ERROR: could not resolve current exe");
        return 2;
    };

    update_helper_log(&format!("copying {} to {}", source.display(), target.display()));
    if let Err(err) = copy_update_binary(&source, &target) {
        update_helper_log(&format!("ERROR: {err}"));
        return 2;
    }
    update_helper_log("new version binary installed");

    if let Some(pid) = pid {
        update_helper_log(&format!("waiting for app pid {pid} to exit"));
        if !wait_for_pid_exit(pid, std::time::Duration::from_secs(45)) {
            update_helper_log("ERROR: app did not exit within 45 seconds");
            return 3;
        }
        update_helper_log("app exited");
    }

    let root_target = install_root.join(APP_EXE_NAME);
    if source != root_target {
        match copy_update_binary(&source, &root_target) {
            Ok(()) => update_helper_log("root launcher refreshed"),
            Err(err) => update_helper_log(&format!(
                "WARNING: root launcher was not refreshed; versioned binary remains available: {err}"
            )),
        }
    }
    match refresh_installed_version_registry(&version) {
        Ok(()) => update_helper_log("Windows install registry version refreshed"),
        Err(err) => update_helper_log(&format!("WARNING: {err}")),
    }
    match refresh_autostart_registry(&install_root) {
        Ok(true) => update_helper_log("Windows autostart registry refreshed to root launcher"),
        Ok(false) => {}
        Err(err) => update_helper_log(&format!("WARNING: {err}")),
    }

    match spawn_detached_exe(&target, &[]) {
        Ok(child_pid) => {
            update_helper_log(&format!(
                "relaunched {} as pid {child_pid}; update finished",
                target.display()
            ));
            cleanup_old_versions(&install_root, 2);
            0
        }
        Err(err) => {
            update_helper_log(&format!("ERROR: relaunch failed: {err}"));
            2
        }
    }
}

#[cfg(target_os = "windows")]
pub fn run_update_helper_if_requested() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.iter().any(|arg| arg == "--ai-proxy-apply-update") {
        return None;
    }
    Some(run_direct_update_helper(&args))
}

#[cfg(not(target_os = "windows"))]
pub fn run_update_helper_if_requested() -> Option<i32> {
    None
}

fn file_sha256_hex(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let bytes = fs::read(path).map_err(|e| format!("Failed to read the update file: {e}"))?;
    Ok(format!("{:x}", Sha256::digest(&bytes)))
}

async fn download_expected_sha256(client: &reqwest::Client, url: &str) -> Result<String, String> {
    let text = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Не удалось скачать контрольную сумму: {e}"))?
        .error_for_status()
        .map_err(|e| format!("Не удалось скачать контрольную сумму: {e}"))?
        .text()
        .await
        .map_err(|e| format!("Failed to read the checksum: {e}"))?;
    let hash = text
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim()
        .to_lowercase();
    if hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(hash)
    } else {
        Err("The checksum file is corrupted".to_string())
    }
}

/// Extracts the single `.exe` payload from a compressed update package. The
/// archive itself is produced by our release workflow and contains exactly one
/// executable; anything else — nested paths, extra executables, zip-slip
/// entries — is rejected outright. A quick PE magic check catches truncated or
/// corrupted payloads before they are ever executed.
fn extract_update_exe(zip_path: &Path, target_dir: &Path) -> Result<PathBuf, String> {
    use std::io::Read;

    let file = File::open(zip_path)
        .map_err(|e| format!("Failed to open the update archive: {e}"))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| format!("Update archive is corrupted: {e}"))?;

    let mut exe_index: Option<usize> = None;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| format!("Update archive is corrupted: {e}"))?;
        if entry.is_dir() {
            continue;
        }
        let Some(enclosed) = entry.enclosed_name() else {
            return Err("Update archive contains an unsafe path".to_string());
        };
        let is_exe = enclosed
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("exe"))
            .unwrap_or(false);
        if !is_exe {
            continue;
        }
        if exe_index.is_some() {
            return Err("Update archive contains multiple executable files".to_string());
        }
        exe_index = Some(i);
    }
    let Some(index) = exe_index else {
        return Err("Update archive has no executable file".to_string());
    };

    let file_name = archive
        .by_index(index)
        .ok()
        .and_then(|entry| entry.enclosed_name().map(|p| p.to_path_buf()))
        .and_then(|p| p.file_name().map(|n| n.to_os_string()))
        .ok_or_else(|| "Update archive is corrupted".to_string())?;

    let mut entry = archive
        .by_index(index)
        .map_err(|e| format!("Update archive is corrupted: {e}"))?;
    if entry.size() > 512 * 1024 * 1024 {
        return Err("Update executable is suspiciously large".to_string());
    }
    let mut bytes = Vec::with_capacity(entry.size() as usize);
    entry
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Failed to extract update: {e}"))?;
    drop(entry);
    drop(archive);

    if bytes.len() < 2 || &bytes[..2] != b"MZ" {
        return Err("Extracted update file is not an executable".to_string());
    }

    let target = target_dir.join(file_name);
    fs::write(&target, &bytes).map_err(|e| format!("Failed to save update: {e}"))?;
    Ok(target)
}

/// Hands the update over to the installer binary itself. The installer is a
/// GUI-subsystem executable that orchestrates waiting for this process to exit,
/// installing the embedded NSIS package in update mode, relaunching the app and
/// logging each step. An earlier iteration spawned a PowerShell script instead;
/// empirically, a console-subsystem child launched from this GUI process with
/// DETACHED_PROCESS exits before running the script at all. Stdio is explicitly
/// nulled here even though the installer itself needs no console.
#[cfg(target_os = "windows")]
fn spawn_windows_silent_updater(installer_path: &PathBuf) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    const DETACHED_PROCESS: u32 = 0x00000008;

    let pid = std::process::id();
    let current_exe = std::env::current_exe()
        .map(|p| crate::discovery::simplify_unc_path(&p))
        .unwrap_or_else(|_| APP_EXE_NAME.to_string());
    let mut cmd = std::process::Command::new(installer_path);
    cmd.arg("/S")
        .arg("--update")
        .arg("--app-pid")
        .arg(pid.to_string())
        .arg("--app-path")
        .arg(&current_exe);
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::null());
    cmd.stderr(Stdio::null());
    cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
    cmd.spawn()
        .map_err(|e| format!("Failed to run update installer: {e}"))?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn spawn_windows_direct_updater(package_path: &PathBuf, version: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    const DETACHED_PROCESS: u32 = 0x00000008;

    let current_exe = std::env::current_exe()
        .map(|p| crate::discovery::simplify_unc_path(&p))
        .map_err(|e| format!("Failed to determine current exe: {e}"))?;
    let install_root = install_root_for_exe(Path::new(&current_exe));
    let mut cmd = std::process::Command::new(package_path);
    cmd.arg("--ai-proxy-apply-update")
        .arg("--app-pid")
        .arg(std::process::id().to_string())
        .arg("--install-root")
        .arg(&install_root)
        .arg("--version")
        .arg(version);
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::null());
    cmd.stderr(Stdio::null());
    cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
    cmd.spawn()
        .map_err(|e| format!("Failed to run update package: {e}"))?;
    Ok(())
}

fn state_from_download(dl: &DownloadedUpdate, percent: f64, message: impl Into<String>) -> UpdateDownloadState {
    UpdateDownloadState {
        version: dl.version.clone(),
        ready: true,
        downloading: false,
        percent,
        message: message.into(),
        path: Some(dl.path.to_string_lossy().to_string()),
        error: None,
    }
}

pub async fn get_update_download_state() -> Option<UpdateDownloadState> {
    let slot = downloaded_slot().lock().await;
    slot.as_ref().filter(|dl| dl.path.exists()).map(|dl| {
        state_from_download(dl, 100.0, format!("Version {} is ready to install", dl.version))
    })
}

/// Opens a release page or a downloaded installer with the OS handler. Used
/// by the window-free updater path; Tauri keeps its opener plugin.
fn open_external_target(target: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", ""]).arg(target);
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(target);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(target);
        c
    };
    cmd.stdin(std::process::Stdio::null());
    cmd.stdout(std::process::Stdio::null());
    cmd.stderr(std::process::Stdio::null());
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to open {target}: {e}"))
}

struct DownloadHooks<'a> {
    /// Directory under which `ai-proxy-updates/<version>` is created.
    temp_root: PathBuf,
    /// Receives `(phase, downloaded, total, message)` without any window.
    progress: &'a (dyn Fn(&str, u64, u64, String) + Send + Sync),
    open_url: &'a (dyn Fn(&str) -> Result<(), String> + Send + Sync),
}

async fn download_update_inner(
    hooks: &DownloadHooks<'_>,
    asset_url: Option<String>,
    asset_name: Option<String>,
    asset_sha256_url: Option<String>,
    release_url: String,
    version: String,
) -> Result<UpdateDownloadState, String> {
    let Some(url) = asset_url.filter(|u| !u.trim().is_empty()) else {
        (hooks.open_url)(&release_url)?;
        return Ok(UpdateDownloadState {
            version,
            ready: false,
            downloading: false,
            percent: 0.0,
            message: "No update file for this platform — release page is open".to_string(),
            path: None,
            error: None,
        });
    };

    let _guard = download_lock().lock().await;

    {
        let slot = downloaded_slot().lock().await;
        if let Some(dl) = slot.as_ref() {
            if dl.version == version && dl.path.exists() {
                return Ok(state_from_download(
                    dl,
                    100.0,
                    format!("Version {} is ready to install", dl.version),
                ));
            }
        }
    }

    let filename = asset_name
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "ai-proxy-update-installer.exe".to_string());
    let direct_exe = cfg!(target_os = "windows") && is_direct_update_asset_name(&filename);
    let is_zip_package = cfg!(target_os = "windows") && is_direct_update_zip_name(&filename);
    if direct_exe
        && asset_sha256_url
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty()
    {
        return Err("No checksum for direct update — installation aborted".to_string());
    }

    let safe_version: String = version
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let target_dir: PathBuf = hooks
        .temp_root
        .join("ai-proxy-updates")
        .join(if safe_version.is_empty() {
            "latest".to_string()
        } else {
            safe_version
        });
    fs::create_dir_all(&target_dir).map_err(|e| e.to_string())?;
    let target_path = target_dir.join(&filename);
    let part_path = target_dir.join(format!("{filename}.part"));

    (hooks.progress)(
        "downloading",
        0,
        0,
        "Connecting to GitHub Releases...".to_string(),
    );

    let result: Result<PathBuf, String> = async {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(300))
            .user_agent("AI-Proxy-Desktop")
            .build()
            .map_err(|e| e.to_string())?;

        let resp = client
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("Installer download error: {e}"))?
            .error_for_status()
            .map_err(|e| format!("Server error during download: {e}"))?;

        let total = resp.content_length().unwrap_or(0);
        let mut stream = resp.bytes_stream();
        let mut file = File::create(&part_path).map_err(|e| format!("File creation error: {e}"))?;
        let mut downloaded: u64 = 0;
        let mut last_emitted: u64 = 0;

        while let Some(chunk) = stream.next().await {
            let bytes = chunk.map_err(|e| format!("Download error: {e}"))?;
            file.write_all(&bytes)
                .map_err(|e| format!("File write error: {e}"))?;
            downloaded += bytes.len() as u64;
            if downloaded - last_emitted >= 65_536 || (total > 0 && downloaded >= total) {
                last_emitted = downloaded;
                let mb = downloaded as f64 / 1_048_576.0;
                let msg = if total > 0 {
                    format!("Downloading {mb:.1} of {:.1} MB", total as f64 / 1_048_576.0)
                } else {
                    format!("Downloaded {mb:.1} MB")
                };
                (hooks.progress)("downloading", downloaded, total, msg);
            }
        }
        file.flush().map_err(|e| format!("File write error: {e}"))?;
        drop(file);

        if total > 0 && downloaded < total {
            return Err(format!(
                "File downloaded incompletely: {downloaded} of {total} bytes"
            ));
        }

        if let Some(sha_url) = asset_sha256_url
            .as_deref()
            .filter(|u| !u.trim().is_empty())
        {
            (hooks.progress)(
                "downloading",
                downloaded,
                total.max(downloaded),
                "Verifying file integrity...".to_string(),
            );
            let expected = download_expected_sha256(&client, sha_url).await?;
            let actual = file_sha256_hex(&part_path)?;
            if !actual.eq_ignore_ascii_case(&expected) {
                return Err("Checksum of downloaded update does not match".to_string());
            }
        }

        if target_path.exists() {
            let _ = fs::remove_file(&target_path);
        }
        fs::rename(&part_path, &target_path).map_err(|e| format!("File save error: {e}"))?;

        if is_zip_package {
            (hooks.progress)(
                "downloading",
                downloaded,
                total.max(downloaded),
                "Unpacking update package...".to_string(),
            );
            let extracted = extract_update_exe(&target_path, &target_dir)?;
            let _ = fs::remove_file(&target_path);
            Ok(extracted)
        } else {
            Ok(target_path.clone())
        }
    }
    .await;

    let final_path = match result {
        Ok(path) => path,
        Err(err) => {
            let _ = fs::remove_file(&part_path);
            let _ = fs::remove_file(&target_path);
            (hooks.progress)("error", 0, 0, err.clone());
            return Err(err);
        }
    };

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(&final_path) {
            let mut perms = meta.permissions();
            perms.set_mode(0o755);
            let _ = fs::set_permissions(&final_path, perms);
        }
    }

    let downloaded_update = DownloadedUpdate {
        version: version.clone(),
        path: final_path,
        asset_name: filename,
        direct_exe,
    };
    let state = state_from_download(
        &downloaded_update,
        100.0,
        format!("Version {version} downloaded and ready to install"),
    );

    (hooks.progress)("ready", 1, 1, state.message.clone());
    *downloaded_slot().lock().await = Some(downloaded_update);
    Ok(state)
}

/// Downloads the update package without touching the running app. The UI shows a
/// restart action only once this finishes, so pressing "update" never yanks
/// the window away mid-download.
pub async fn download_update(
    app: &AppHandle,
    asset_url: Option<String>,
    asset_name: Option<String>,
    asset_sha256_url: Option<String>,
    release_url: String,
    version: String,
) -> Result<UpdateDownloadState, String> {
    let temp_root = app
        .path()
        .temp_dir()
        .unwrap_or_else(|_| std::env::temp_dir());
    let progress = |phase: &str, downloaded: u64, total: u64, message: String| {
        emit_progress(app, phase, downloaded, total, message);
    };
    let open_url = |url: &str| {
        app.opener()
            .open_url(url, None::<&str>)
            .map_err(|e| e.to_string())
    };
    let hooks = DownloadHooks {
        temp_root,
        progress: &progress,
        open_url: &open_url,
    };
    download_update_inner(
        &hooks,
        asset_url,
        asset_name,
        asset_sha256_url,
        release_url,
        version,
    )
    .await
}

/// Window-free counterpart of [`download_update`]: stores the package under the
/// process temp directory and reports progress only through the returned state.
pub async fn download_update_headless(
    asset_url: Option<String>,
    asset_name: Option<String>,
    asset_sha256_url: Option<String>,
    release_url: String,
    version: String,
) -> Result<UpdateDownloadState, String> {
    let progress = |_: &str, _: u64, _: u64, _: String| {};
    let open_url = |url: &str| open_external_target(url);
    let hooks = DownloadHooks {
        temp_root: std::env::temp_dir(),
        progress: &progress,
        open_url: &open_url,
    };
    download_update_inner(
        &hooks,
        asset_url,
        asset_name,
        asset_sha256_url,
        release_url,
        version,
    )
    .await
}

/// Launches the already-downloaded update package. Returns `(message, should_exit)`;
/// the caller schedules app exit so the package can stage and relaunch the new version.
pub async fn install_downloaded_update(app: &AppHandle) -> Result<(String, bool), String> {
    let slot = downloaded_slot().lock().await;
    let Some(dl) = slot.as_ref() else {
        return Err("Update not yet downloaded".to_string());
    };
    if !dl.path.exists() {
        return Err("Update file disappeared from the temporary folder — download it again".to_string());
    }

    #[cfg(target_os = "windows")]
    {
        emit_progress(app, "installing", 1, 1, "Installing update and restarting...");
        if dl.direct_exe {
            spawn_windows_direct_updater(&dl.path, &dl.version)?;
            return Ok((
                format!(
                    "Version {} will be installed in the background and AI Proxy will reopen…",
                    dl.version
                ),
                true,
            ));
        }
        spawn_windows_silent_updater(&dl.path)?;
        Ok((
            format!(
                "Installing version {} ({}) and restarting AI Proxy…",
                dl.version, dl.asset_name
            ),
            true,
        ))
    }

    #[cfg(not(target_os = "windows"))]
    {
        app.opener()
            .open_path(dl.path.to_string_lossy().as_ref(), None::<&str>)
            .map_err(|e| format!("Failed to open {}: {e}", dl.path.display()))?;
        Ok((
            format!("Installer {} opened: {}", dl.version, dl.asset_name),
            false,
        ))
    }
}

/// Window-free counterpart of [`install_downloaded_update`]. On Windows the
/// helper replaces the installed binaries and relaunches, so callers must exit
/// when `should_exit` is true. On other platforms the downloaded installer is
/// handed to the OS and the app stays open.
pub async fn install_downloaded_update_headless() -> Result<(String, bool), String> {
    let slot = downloaded_slot().lock().await;
    let Some(dl) = slot.as_ref() else {
        return Err("Update not yet downloaded".to_string());
    };
    if !dl.path.exists() {
        return Err(
            "Update file disappeared from the temporary folder — download it again".to_string(),
        );
    }

    #[cfg(target_os = "windows")]
    {
        if dl.direct_exe {
            spawn_windows_direct_updater(&dl.path, &dl.version)?;
            return Ok((
                format!(
                    "Version {} will be installed in the background and AI Proxy will reopen.",
                    dl.version
                ),
                true,
            ));
        }
        spawn_windows_silent_updater(&dl.path)?;
        Ok((
            format!(
                "Installing version {} ({}) and restarting AI Proxy.",
                dl.version, dl.asset_name
            ),
            true,
        ))
    }

    #[cfg(not(target_os = "windows"))]
    {
        open_external_target(&dl.path.to_string_lossy())?;
        Ok((
            format!("Installer {} opened: {}", dl.version, dl.asset_name),
            false,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_works() {
        assert!(is_newer_version("0.1.0", "0.2.0"));
        assert!(is_newer_version("0.2.0", "v0.2.1"));
        assert!(is_newer_version("0.2.0-beta.1", "0.2.0"));
        assert!(!is_newer_version("0.2.0", "0.2.0"));
        assert!(!is_newer_version("0.3.0", "0.2.9"));
    }

    #[test]
    fn prerelease_versions_are_ordered_like_semver() {
        assert!(is_newer_version("1.0.0-beta.1", "1.0.0-beta.2"));
        assert!(!is_newer_version("1.0.0-beta.2", "1.0.0-beta.1"));
        assert!(is_newer_version("1.0.0-beta.2", "1.0.0-beta.10"));
        assert!(!is_newer_version("1.0.0-beta.10", "1.0.0-beta.2"));
        assert!(is_newer_version("1.0.0-beta.9", "1.0.0-rc.1"));
        assert!(is_newer_version("1.0.0-beta.1", "1.0.0"));
        assert!(!is_newer_version("1.0.0", "1.0.0-beta.1"));
        assert!(is_newer_version("0.12.0", "1.0.0-beta.1"));
        assert!(!is_newer_version("1.0.0-beta.1", "0.12.0"));
        assert!(!is_newer_version("1.0.0-beta.1", "1.0.0-beta.1"));
        assert!(is_newer_version("1.0.0-alpha", "1.0.0-alpha.1"));
        assert!(is_newer_version("1.0.0-1", "1.0.0-alpha"));
    }

    fn release_json(tag: &str, prerelease: bool, draft: bool, with_asset: bool) -> serde_json::Value {
        let assets = if with_asset {
            serde_json::json!([
                {"name": format!("AI-Proxy-Setup-{tag}-x64.exe"), "browser_download_url": format!("https://example.test/setup-{tag}.exe"), "size": 10},
                {"name": format!("AI-Proxy-Update-{tag}-x64.zip"), "browser_download_url": format!("https://example.test/update-{tag}.zip"), "size": 9},
                {"name": format!("AI.Proxy-{tag}-universal.dmg"), "browser_download_url": format!("https://example.test/app-{tag}.dmg"), "size": 11},
                {"name": format!("AI.Proxy_{tag}_amd64.AppImage"), "browser_download_url": format!("https://example.test/app-{tag}.AppImage"), "size": 12}
            ])
        } else {
            serde_json::json!([])
        };
        serde_json::json!({
            "tag_name": format!("v{tag}"),
            "prerelease": prerelease,
            "draft": draft,
            "html_url": format!("https://example.test/releases/v{tag}"),
            "body": "",
            "published_at": "2026-12-20T00:00:00Z",
            "assets": assets
        })
    }

    #[test]
    fn beta_channel_picks_newest_release_with_installable_asset() {
        let releases = vec![
            release_json("0.12.0", false, false, true),
            release_json("1.0.0-beta.2", true, false, false),
            release_json("1.0.0-beta.1", true, false, true),
            release_json("9.9.9", false, true, true),
            serde_json::json!({"tag_name": "nightly", "prerelease": true, "assets": []}),
        ];
        let selected = newest_release_with_asset(&releases).unwrap();
        let info = update_info_from_release("0.12.0".to_string(), selected);
        assert_eq!(info.latest_version, "1.0.0-beta.1");
        assert!(info.has_update);
        assert!(info.is_prerelease);
        assert!(info.asset_url.is_some());
        assert!(!update_info_from_release("1.0.0-beta.1".to_string(), selected).has_update);

        let mut with_stable = releases.clone();
        with_stable.push(release_json("1.0.0", false, false, true));
        let stable = update_info_from_release(
            "1.0.0-beta.1".to_string(),
            newest_release_with_asset(&with_stable).unwrap(),
        );
        assert_eq!(stable.latest_version, "1.0.0");
        assert!(stable.has_update);
        assert!(!stable.is_prerelease);

        let only_prerelease = vec![release_json("1.0.0-beta.1", true, false, true)];
        let info = update_info_from_release(
            "0.12.0".to_string(),
            newest_release_with_asset(&only_prerelease).unwrap(),
        );
        assert!(info.has_update);
        assert!(info.is_prerelease);
    }

    #[test]
    fn release_without_platform_asset_is_skipped() {
        let releases = vec![
            serde_json::json!({
                "tag_name": "v1.0.0-beta.2",
                "prerelease": true,
                "assets": [{"name": "notes.txt", "browser_download_url": "https://example.test/notes.txt"}]
            }),
            release_json("0.12.0", false, false, true),
        ];
        let selected = newest_release_with_asset(&releases).unwrap();
        let info = update_info_from_release("0.11.5".to_string(), selected);
        assert_eq!(info.latest_version, "0.12.0");
        assert!(!info.is_prerelease);
    }

    #[test]
    fn direct_update_asset_wins_over_setup() {
        let assets = serde_json::json!([
            {"name":"AI-Proxy-Setup-0.6.0-x64.exe","browser_download_url":"https://example.test/setup.exe","size":100},
            {"name":"AI-Proxy-Update-0.6.0-x64.exe","browser_download_url":"https://example.test/update.exe","size":200},
            {"name":"AI-Proxy-Update-0.6.0-x64.exe.sha256","browser_download_url":"https://example.test/update.exe.sha256","size":64}
        ]);
        let assets = assets.as_array().unwrap();
        let selected = select_platform_asset(assets).unwrap();
        if cfg!(target_os = "windows") {
            assert_eq!(selected.name, "AI-Proxy-Update-0.6.0-x64.exe");
            assert!(is_direct_update_asset_name(selected.name));
            assert_eq!(
                selected.sha256_url,
                Some("https://example.test/update.exe.sha256")
            );
        }
    }

    #[test]
    fn compressed_update_asset_wins_over_plain_exe() {
        let assets = serde_json::json!([
            {"name":"AI-Proxy-Setup-0.8.0-x64.exe","browser_download_url":"https://example.test/setup.exe","size":100},
            {"name":"AI-Proxy-Update-0.8.0-x64.exe","browser_download_url":"https://example.test/update.exe","size":200},
            {"name":"AI-Proxy-Update-0.8.0-x64.zip","browser_download_url":"https://example.test/update.zip","size":150},
            {"name":"AI-Proxy-Update-0.8.0-x64.zip.sha256","browser_download_url":"https://example.test/update.zip.sha256","size":64}
        ]);
        let assets = assets.as_array().unwrap();
        let selected = select_platform_asset(assets).unwrap();
        if cfg!(target_os = "windows") {
            assert_eq!(selected.name, "AI-Proxy-Update-0.8.0-x64.zip");
            assert!(is_direct_update_zip_name(selected.name));
            assert_eq!(
                selected.sha256_url,
                Some("https://example.test/update.zip.sha256")
            );
        }
    }

    fn write_test_zip(zip_path: &Path, entries: &[(&str, &[u8])]) {
        use std::io::Write as _;
        let file = File::create(zip_path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, bytes) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn extract_update_exe_round_trips_single_executable() {
        let dir = std::env::temp_dir().join(format!("aipx-zip-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let zip_path = dir.join("update.zip");
        let payload: Vec<u8> = b"MZ\x90\x00 fake-pe-binary-contents".to_vec();
        write_test_zip(&zip_path, &[("ai-proxy-desktop.exe", &payload)]);
        let out_dir = dir.join("out");
        fs::create_dir_all(&out_dir).unwrap();
        let extracted = extract_update_exe(&zip_path, &out_dir).unwrap();
        assert_eq!(fs::read(&extracted).unwrap(), payload);
        assert_eq!(
            extracted.file_name().unwrap().to_string_lossy(),
            "ai-proxy-desktop.exe"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_update_exe_rejects_invalid_packages() {
        let dir = std::env::temp_dir().join(format!("aipx-zip-bad-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();

        let no_exe = dir.join("no-exe.zip");
        write_test_zip(&no_exe, &[("readme.txt", b"hello")]);
        assert!(extract_update_exe(&no_exe, &dir).is_err());

        let two_exe = dir.join("two-exe.zip");
        write_test_zip(&two_exe, &[("a.exe", b"MZ-one"), ("b.exe", b"MZ-two")]);
        assert!(extract_update_exe(&two_exe, &dir).is_err());

        let not_pe = dir.join("not-pe.zip");
        write_test_zip(&not_pe, &[("ai-proxy-desktop.exe", b"not-a-pe-file")]);
        assert!(extract_update_exe(&not_pe, &dir).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn version_dir_names_are_strict() {
        assert!(is_version_dir_name("0.6.0"));
        assert!(is_version_dir_name("v0.6.0"));
        assert!(!is_version_dir_name("0.6"));
        assert!(!is_version_dir_name("latest"));
        assert!(!is_version_dir_name("0.6.x"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn install_root_unwraps_versioned_binary() {
        let root = Path::new(r"C:\Users\Test\AppData\Local\AI Proxy");
        let versioned = root.join("versions").join("0.6.0").join(APP_EXE_NAME);
        assert_eq!(install_root_for_exe(&versioned), root.to_path_buf());
        assert!(exe_is_inside_version_dir(&versioned));
        let plain = root.join(APP_EXE_NAME);
        assert_eq!(install_root_for_exe(&plain), root.to_path_buf());
        assert!(!exe_is_inside_version_dir(&plain));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn copy_update_binary_writes_target_atomically() {
        let dir = std::env::temp_dir().join(format!("aipx-copy-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let source = dir.join("source.exe");
        let target = dir.join("versions").join("0.6.0").join(APP_EXE_NAME);
        fs::write(&source, b"new-binary").unwrap();
        copy_update_binary(&source, &target).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new-binary");
        assert!(!target.with_file_name(format!("{APP_EXE_NAME}.new")).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn latest_versioned_exe_selects_newer_than_root() {
        let dir = std::env::temp_dir().join(format!("aipx-versions-test-{}", std::process::id()));
        let v060 = dir.join("versions").join("0.6.0");
        let v070 = dir.join("versions").join("0.7.0");
        fs::create_dir_all(&v060).unwrap();
        fs::create_dir_all(&v070).unwrap();
        fs::write(v060.join(APP_EXE_NAME), b"x").unwrap();
        fs::write(v070.join(APP_EXE_NAME), b"x").unwrap();
        let selected = latest_versioned_exe(&dir, "0.6.0").unwrap();
        assert_eq!(selected.0, "0.7.0");
        assert!(latest_versioned_exe(&dir, "0.7.0").is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn registry_display_version_write_uses_writable_key() {
        use windows_registry::CURRENT_USER;
        let key_path = format!(r"Software\AIProxyUpdateTest-{}", std::process::id());
        let key = CURRENT_USER
            .options()
            .read()
            .write()
            .create()
            .open(&key_path)
            .unwrap();
        write_registry_display_version(&key, "0.6.0").unwrap();
        assert_eq!(key.get_string("DisplayVersion").unwrap(), "0.6.0");
        drop(key);
        CURRENT_USER.remove_tree(&key_path).unwrap();
    }

    #[test]
    fn download_without_asset_opens_release_page_instead_of_failing() {
        let opened = std::sync::Arc::new(std::sync::Mutex::new(None::<String>));
        let opened_for_hook = opened.clone();
        let progress = |_: &str, _: u64, _: u64, _: String| {};
        let open_url = move |url: &str| {
            *opened_for_hook.lock().unwrap() = Some(url.to_string());
            Ok(())
        };
        let hooks = DownloadHooks {
            temp_root: std::env::temp_dir(),
            progress: &progress,
            open_url: &open_url,
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let state = rt.block_on(download_update_inner(
            &hooks,
            None,
            None,
            None,
            "https://example.test/releases/v1.0.0-beta.1".to_string(),
            "1.0.0-beta.1".to_string(),
        )).unwrap();
        assert!(!state.ready);
        assert!(!state.downloading);
        assert_eq!(state.version, "1.0.0-beta.1");
        assert_eq!(state.message, "No update file for this platform — release page is open");
        assert_eq!(
            opened.lock().unwrap().as_deref(),
            Some("https://example.test/releases/v1.0.0-beta.1")
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn direct_update_without_checksum_is_rejected_before_network() {
        let progress = |_: &str, _: u64, _: u64, _: String| {};
        let open_url = |_: &str| Ok(());
        let hooks = DownloadHooks {
            temp_root: std::env::temp_dir(),
            progress: &progress,
            open_url: &open_url,
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let err = rt.block_on(download_update_inner(
            &hooks,
            Some("https://example.test/update.zip".to_string()),
            Some("AI-Proxy-Update-1.0.0-beta.1-x64.zip".to_string()),
            None,
            "https://example.test/releases/v1.0.0-beta.1".to_string(),
            "1.0.0-beta.1".to_string(),
        )).unwrap_err();
        assert_eq!(err, "No checksum for direct update — installation aborted");
    }
}
