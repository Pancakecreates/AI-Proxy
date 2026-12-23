//! Official ACP registry (cdn.agentclientprotocol.com) integration.
//!
//! The registry is a static JSON catalog of ACP-speaking agents with three
//! distribution kinds: `npx`/`uvx` packages (run directly, no install) and
//! `binary` archives per platform (download, verify sha256, extract, run).
//! We cache the catalog on disk so the UI stays usable offline.

use crate::discovery::ai_proxy_data_dir;
use crate::net::build_client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use crate::runtime_installer::InstallProgress;
use tauri::AppHandle;

const REGISTRY_URL: &str = "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
const CACHE_MAX_AGE_SECS: u64 = 6 * 60 * 60;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpRegistryAgentInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub website: Option<String>,
    pub repository: Option<String>,
    pub icon_url: Option<String>,
    /// Which install paths exist upstream: npx / uvx / binary-for-this-platform.
    pub has_npx: bool,
    pub has_uvx: bool,
    pub has_binary: bool,
    pub npx_package: Option<String>,
    pub npx_args: Vec<String>,
    pub uvx_package: Option<String>,
    pub uvx_args: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct RegistryFile {
    agents: Vec<RegistryAgent>,
}

#[derive(Debug, Deserialize)]
struct RegistryAgent {
    id: String,
    name: Option<String>,
    version: Option<String>,
    description: Option<String>,
    website: Option<String>,
    repository: Option<String>,
    distribution: Option<serde_json::Value>,
}

fn registry_cache_path() -> PathBuf {
    ai_proxy_data_dir().join("acp-registry-cache.json")
}

fn icon_url_for(id: &str) -> Option<String> {
    let valid = !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'));
    if valid {
        Some(format!(
            "https://cdn.agentclientprotocol.com/registry/v1/latest/{id}.svg"
        ))
    } else {
        None
    }
}

fn registry_platform_key() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        if cfg!(target_arch = "aarch64") {
            "windows-aarch64"
        } else {
            "windows-x86_64"
        }
    }
    #[cfg(target_os = "macos")]
    {
        if cfg!(target_arch = "aarch64") {
            "darwin-aarch64"
        } else {
            "darwin-x86_64"
        }
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        if cfg!(target_arch = "aarch64") {
            "linux-aarch64"
        } else {
            "linux-x86_64"
        }
    }
}

fn parse_agents(json_text: &str) -> Result<Vec<AcpRegistryAgentInfo>, String> {
    let file: RegistryFile =
        serde_json::from_str(json_text).map_err(|e| format!("Invalid registry JSON: {e}"))?;
    let plat = registry_platform_key();
    let mut out = Vec::new();
    for a in file.agents {
        let dist = a.distribution.unwrap_or(serde_json::Value::Null);
        let npx = dist.get("npx");
        let uvx = dist.get("uvx");
        let binary = dist.get("binary").and_then(|b| b.get(plat));
        let str_list = |v: Option<&serde_json::Value>| -> Vec<String> {
            v.and_then(|x| x.get("args"))
                .and_then(|x| x.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|s| s.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default()
        };
        out.push(AcpRegistryAgentInfo {
            icon_url: icon_url_for(&a.id),
            name: a.name.unwrap_or_else(|| a.id.clone()),
            version: a.version.unwrap_or_default(),
            description: a.description.unwrap_or_default(),
            website: a.website,
            repository: a.repository,
            has_npx: npx.is_some(),
            has_uvx: uvx.is_some(),
            has_binary: binary.is_some(),
            npx_package: npx
                .and_then(|x| x.get("package"))
                .and_then(|x| x.as_str())
                .map(String::from),
            npx_args: str_list(npx),
            uvx_package: uvx
                .and_then(|x| x.get("package"))
                .and_then(|x| x.as_str())
                .map(String::from),
            uvx_args: str_list(uvx),
            id: a.id,
        });
    }
    out.sort_by(|x, y| x.name.to_lowercase().cmp(&y.name.to_lowercase()));
    Ok(out)
}

/// Fetches the registry through the global proxy (when configured), caches it
/// on disk, and falls back to a stale cache when the network is unreachable.
pub async fn fetch_registry(global_proxy: Option<&str>) -> Result<Vec<AcpRegistryAgentInfo>, String> {
    let cache = registry_cache_path();
    let read_cache = || -> Option<Vec<AcpRegistryAgentInfo>> {
        let text = fs::read_to_string(&cache).ok()?;
        parse_agents(&text).ok()
    };

    let fresh_enough = fs::metadata(&cache)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.elapsed().ok())
        .map(|age| age.as_secs() < CACHE_MAX_AGE_SECS)
        .unwrap_or(false);
    if fresh_enough {
        if let Some(agents) = read_cache() {
            return Ok(agents);
        }
    }

    let client = build_client(global_proxy, Some(std::time::Duration::from_secs(20)), None)?;
    match client.get(REGISTRY_URL).send().await {
        Ok(resp) if resp.status().is_success() => {
            let text = resp
                .text()
                .await
                .map_err(|e| format!("Failed to read registry response: {e}"))?;
            let agents = parse_agents(&text)?;
            if let Some(parent) = cache.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::write(&cache, &text);
            Ok(agents)
        }
        Ok(resp) => {
            if let Some(agents) = read_cache() {
                return Ok(agents);
            }
            Err(format!("ACP registry returned HTTP {}", resp.status()))
        }
        Err(e) => {
            if let Some(agents) = read_cache() {
                return Ok(agents);
            }
            Err(format!("Failed to download ACP registry: {e}"))
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledAcpBinary {
    pub command: String,
    pub args: Vec<String>,
    pub version: String,
}

fn find_executable_recursive(dir: &Path, target_name: &str) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if let Some(found) = find_executable_recursive(&p, target_name) {
                return Some(found);
            }
        } else if p
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.eq_ignore_ascii_case(target_name))
            .unwrap_or(false)
        {
            return Some(p);
        }
    }
    None
}

fn sanitize_id(id: &str) -> Result<String, String> {
    let valid = !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'));
    if valid {
        Ok(id.to_string())
    } else {
        Err(format!("Invalid agent identifier «{id}»"))
    }
}

/// Downloads the platform binary for a registry agent, verifies sha256 when
/// the registry provides one, extracts the archive and returns the command
/// the frontend should store in a custom ACP entry.
pub async fn install_binary(
    app: Option<&AppHandle>,
    global_proxy: Option<&str>,
    agent_id: &str,
) -> Result<InstalledAcpBinary, String> {
    let progress = InstallProgress::from_app(app, &format!("acp:{agent_id}"));
    install_binary_with_sink(progress, global_proxy, agent_id).await
}

/// Same as [`install_binary`], but reports progress to
/// `on_progress(message, percent)` instead of the Tauri webview event. Used by
/// the Rune facade, which has no `AppHandle`.
pub async fn install_binary_with_progress(
    global_proxy: Option<&str>,
    agent_id: &str,
    on_progress: impl FnMut(String, f32) + Send + 'static,
) -> Result<InstalledAcpBinary, String> {
    install_binary_with_sink(InstallProgress::from_callback(on_progress), global_proxy, agent_id)
        .await
}

async fn install_binary_with_sink(
    mut progress: InstallProgress,
    global_proxy: Option<&str>,
    agent_id: &str,
) -> Result<InstalledAcpBinary, String> {
    let agent_id = sanitize_id(agent_id)?;
    // Always resolve metadata from a fresh registry snapshot so archive URLs
    // and hashes cannot be injected by the caller.
    let agents = fetch_registry(global_proxy).await?;
    let agent = agents
        .iter()
        .find(|a| a.id == agent_id)
        .ok_or_else(|| format!("Agent «{agent_id}» not found in registry"))?;
    if !agent.has_binary {
        return Err(format!("No binary build for this platform for «{}»", agent.name));
    }

    // Re-read the raw cache for exact archive metadata (parse_agents flattens it away).
    let cache_text = fs::read_to_string(registry_cache_path())
        .map_err(|_| "Local registry snapshot not found".to_string())?;
    let raw: serde_json::Value =
        serde_json::from_str(&cache_text).map_err(|e| format!("Invalid registry cache: {e}"))?;
    let plat = registry_platform_key();
    let entry = raw
        .get("agents")
        .and_then(|a| a.as_array())
        .and_then(|arr| arr.iter().find(|x| x.get("id").and_then(|i| i.as_str()) == Some(agent_id.as_str())))
        .and_then(|x| x.get("distribution"))
        .and_then(|d| d.get("binary"))
        .and_then(|b| b.get(plat))
        .cloned()
        .ok_or_else(|| "No binary build found for this platform".to_string())?;

    let archive_url = entry
        .get("archive")
        .and_then(|u| u.as_str())
        .ok_or("Registry entry has no archive link")?
        .to_string();
    if !archive_url.starts_with("https://") {
        return Err("Archive link must be https".to_string());
    }
    let cmd_rel = entry
        .get("cmd")
        .and_then(|u| u.as_str())
        .ok_or("Registry entry has no executable path")?
        .to_string();
    let args: Vec<String> = entry
        .get("args")
        .and_then(|x| x.as_array())
        .map(|arr| arr.iter().filter_map(|s| s.as_str().map(String::from)).collect())
        .unwrap_or_default();
    let expected_sha = entry
        .get("sha256")
        .and_then(|u| u.as_str())
        .map(|s| s.to_lowercase());

    let version = if agent.version.is_empty() { "unknown".to_string() } else { agent.version.clone() };
    let safe_version: String = version
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .collect();
    let target_root = ai_proxy_data_dir()
        .join("acp-agents")
        .join(&agent_id)
        .join(&safe_version);
    let staging = target_root.join(".staging");
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|e| e.to_string())?;

    progress.report("downloading", 5.0, &format!("Downloading {} v{}...", agent.name, version));

    let client = build_client(global_proxy, Some(std::time::Duration::from_secs(600)), None)?;
    let resp = client
        .get(&archive_url)
        .send()
        .await
        .map_err(|e| format!("Download error: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {} when downloading the archive", resp.status()));
    }

    let total = resp.content_length().unwrap_or(0);
    let archive_path = staging.join("download.bin");
    let mut out_file = File::create(&archive_path).map_err(|e| e.to_string())?;
    let mut downloaded = 0u64;
    let mut last_pct = 0.0f64;
    let mut hasher = Sha256::new();

    use futures::StreamExt;
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|e| format!("Download stream error: {e}"))?;
        out_file.write_all(&bytes).map_err(|e| e.to_string())?;
        hasher.update(&bytes);
        downloaded += bytes.len() as u64;
        if total > 0 {
            let pct = ((downloaded as f64 / total as f64) * 75.0).min(75.0);
            if pct - last_pct >= 4.0 {
                last_pct = pct;
                progress.report(
                    "downloading",
                    pct,
                    &format!("Downloaded {:.1} MB...", downloaded as f64 / 1_048_576.0),
                );
            }
        }
    }
    drop(out_file);

    if let Some(expected) = &expected_sha {
        let actual = format!("{:x}", hasher.finalize());
        if &actual != expected {
            let _ = fs::remove_dir_all(&staging);
            return Err("Archive hash does not match the registry — installation aborted".to_string());
        }
    }

    progress.report("extracting", 85.0, "Extracting...");
    let extract_dir = staging.join("extracted");
    fs::create_dir_all(&extract_dir).map_err(|e| e.to_string())?;

    let exe_file_name = Path::new(cmd_rel.trim_start_matches("./"))
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("Invalid cmd in registry entry")?
        .to_string();

    let kind = {
        let mut magic = [0u8; 4];
        let read = File::open(&archive_path)
            .and_then(|mut f| {
                use std::io::Read;
                f.read(&mut magic)
            })
            .unwrap_or(0);
        detect_archive_kind(&archive_url, &magic[..read])
    };
    match kind {
        ArchiveKind::Zip => {
            let f = File::open(&archive_path).map_err(|e| e.to_string())?;
            let mut archive = zip::ZipArchive::new(f).map_err(|e| format!("ZIP error: {e}"))?;
            archive
                .extract(&extract_dir)
                .map_err(|e| format!("ZIP extraction error: {e}"))?;
        }
        ArchiveKind::TarGz => {
            let f = File::open(&archive_path).map_err(|e| e.to_string())?;
            let gz = flate2::read::GzDecoder::new(f);
            let mut tar = tar::Archive::new(gz);
            tar.unpack(&extract_dir)
                .map_err(|e| format!("tar.gz extraction error: {e}"))?;
        }
        ArchiveKind::Bare => {
            // Some agents ship a single raw executable rather than an archive
            // (GitLab Duo's `duo-windows-x64.exe`). Store it under the name from
            // `cmd` so the lookup below finds it like an extracted tree.
            let dest = extract_dir.join(&exe_file_name);
            fs::copy(&archive_path, &dest).map_err(|e| format!("Cannot place the executable: {e}"))?;
        }
    }

    // The registry `cmd` may be a nested relative path ("./bin/devin"); locate
    // the executable by file name inside the extracted tree.
    let found = find_executable_recursive(&extract_dir, &exe_file_name)
        .ok_or_else(|| format!("Executable file {exe_file_name} not found in archive"))?;

    // Move the whole extracted tree (not just the binary) into place: agents
    // like devin keep sidecar files next to the executable.
    let final_root = target_root.join("bin");
    let _ = fs::remove_dir_all(&final_root);
    fs::create_dir_all(&final_root).map_err(|e| e.to_string())?;
    let parent = found.parent().unwrap_or(&extract_dir).to_path_buf();
    if let Ok(entries) = fs::read_dir(&parent) {
        for entry in entries.flatten() {
            let src = entry.path();
            if let Some(name) = src.file_name() {
                let dest = final_root.join(name);
                if src.is_file() {
                    let _ = fs::copy(&src, &dest);
                } else if src.is_dir() {
                    let _ = copy_dir_recursive(&src, &dest);
                }
            }
        }
    }
    let final_exe = final_root.join(&exe_file_name);
    if !final_exe.is_file() {
        let _ = fs::remove_dir_all(&staging);
        return Err("Failed to place the executable file".to_string());
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&final_exe)
            .map_err(|e| e.to_string())?
            .permissions();
        perms.set_mode(0o755);
        let _ = fs::set_permissions(&final_exe, perms);
    }

    let _ = fs::remove_dir_all(&staging);
    progress.report("done", 100.0, "Installed");
    Ok(InstalledAcpBinary {
        command: final_exe.to_string_lossy().to_string(),
        args,
        version,
    })
}

#[derive(Debug, PartialEq, Eq)]
enum ArchiveKind {
    Zip,
    TarGz,
    /// A single raw executable, not an archive.
    Bare,
}

/// Registry binaries come as zip, tar.gz, or a bare executable. Magic bytes win
/// over the URL: many entries have no extension at all, and a plain `.exe` is
/// not gzip even when the URL suggests an archive.
fn detect_archive_kind(url: &str, magic: &[u8]) -> ArchiveKind {
    if magic.len() >= 2 && magic[0] == b'P' && magic[1] == b'K' {
        return ArchiveKind::Zip;
    }
    if magic.len() >= 2 && magic[0] == 0x1f && magic[1] == 0x8b {
        return ArchiveKind::TarGz;
    }
    let lower = url.to_lowercase();
    if lower.ends_with(".zip") {
        return ArchiveKind::Zip;
    }
    if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        return ArchiveKind::TarGz;
    }
    ArchiveKind::Bare
}

fn copy_dir_recursive(src: &Path, dest: &Path) -> std::io::Result<()> {    fs::create_dir_all(dest)?;
    for entry in fs::read_dir(src)?.flatten() {
        let path = entry.path();
        let target = dest.join(entry.file_name());
        if path.is_dir() {
            copy_dir_recursive(&path, &target)?;
        } else {
            fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_kind_prefers_magic_and_falls_back_to_extension() {
        // GitLab Duo ships a bare .exe: feeding it to the gzip decoder made the
        // install fail with a tar error and no visible reason in the UI.
        assert_eq!(
            detect_archive_kind(
                "https://gitlab.com/.../duo-windows-x64-baseline.exe",
                b"MZ\x90\x00"
            ),
            ArchiveKind::Bare
        );
        assert_eq!(
            detect_archive_kind("https://example.com/agent", b"PK\x03\x04"),
            ArchiveKind::Zip
        );
        assert_eq!(
            detect_archive_kind("https://example.com/agent", &[0x1f, 0x8b, 0x08, 0x00]),
            ArchiveKind::TarGz
        );
        // Extension is only a fallback when magic bytes are inconclusive.
        assert_eq!(detect_archive_kind("https://x/agent.zip", b""), ArchiveKind::Zip);
        assert_eq!(detect_archive_kind("https://x/agent.tar.gz", b""), ArchiveKind::TarGz);
        assert_eq!(detect_archive_kind("https://x/agent.exe", b""), ArchiveKind::Bare);
    }

    const SAMPLE: &str = r##"{
      "version": "1.0.0",
      "agents": [
        {
          "id": "codex-acp",
          "name": "Codex",
          "version": "2.12.1",
          "description": "OpenAI Codex CLI",
          "distribution": { "npx": { "package": "@agentclientprotocol/codex-acp@2.12.1" } }
        },
        {
          "id": "gemini",
          "name": "Gemini CLI",
          "version": "0.71.1",
          "description": "Google Gemini",
          "distribution": { "npx": { "package": "@google/gemini-cli@0.71.1", "args": ["--acp"] } }
        },
        {
          "id": "amp-acp",
          "name": "Amp",
          "version": "0.13.0",
          "description": "Amp agent",
          "distribution": {
            "binary": {
              "windows-x86_64": {
                "archive": "https://example.com/amp.zip",
                "cmd": "amp-acp.exe",
                "sha256": "abc"
              },
              "darwin-aarch64": {
                "archive": "https://example.com/amp-mac.zip",
                "cmd": "./amp-acp"
              }
            }
          }
        }
      ]
    }"##;

    #[test]
    fn parses_npx_and_binary_entries() {
        let agents = parse_agents(SAMPLE).expect("parse");
        assert_eq!(agents.len(), 3);
        let codex = agents.iter().find(|a| a.id == "codex-acp").unwrap();
        assert!(codex.has_npx);
        assert!(!codex.has_binary);
        assert_eq!(codex.npx_package.as_deref(), Some("@agentclientprotocol/codex-acp@2.12.1"));
        let gemini = agents.iter().find(|a| a.id == "gemini").unwrap();
        assert_eq!(gemini.npx_args, vec!["--acp".to_string()]);
    }

    #[test]
    fn binary_presence_depends_on_platform() {
        let agents = parse_agents(SAMPLE).expect("parse");
        let amp = agents.iter().find(|a| a.id == "amp-acp").unwrap();
        // On windows-x86_64 and darwin-aarch64 the fixture provides archives;
        // other platforms must report no binary.
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        assert!(amp.has_binary);
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        assert!(amp.has_binary);
        #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
        assert!(!amp.has_binary);
    }

    #[test]
    fn icon_url_validation() {
        assert!(icon_url_for("codex-acp").is_some());
        assert!(icon_url_for("BAD ID").is_none());
        assert!(icon_url_for("").is_none());
    }

    #[test]
    fn sanitize_rejects_path_traversal() {
        assert!(sanitize_id("codex-acp").is_ok());
        assert!(sanitize_id("../evil").is_err());
        assert!(sanitize_id("a/b").is_err());
    }
}
