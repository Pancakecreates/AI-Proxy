//! Process-spawning helpers shared by every backend that runs external CLIs.
//!
//! Two Windows-specific problems are solved here:
//!
//! 1. Rust's `Command` resolves bare program names through `CreateProcess`,
//!    which only probes `<name>.exe`. npm/pipx-installed CLIs live on PATH as
//!    `npx.cmd`/`uvx.exe` shims, so `Command::new("npx")` fails with
//!    "program not found" even when Node.js is installed. `resolve_executable`
//!    probes the real PATHEXT variants instead.
//!
//! 2. A GUI app started at login keeps the PATH from that moment. Runtimes
//!    installed later (Node.js, Python, uv) never show up in its environment.
//!    `fresh_search_path` rebuilds the effective search path from the registry
//!    so freshly installed tooling resolves without a reboot.
//!
//! `hidden_command` additionally passes `CREATE_NO_WINDOW` so console-subsystem
//! children do not pop flashing windows on the user's desktop.

use std::path::{Path, PathBuf};

/// Expand `%VAR%` references using the current process environment.
/// Machine PATH entries in the registry are stored as REG_EXPAND_SZ and almost
/// always reference `%SystemRoot%` and friends.
#[cfg(target_os = "windows")]
fn expand_percent_vars(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let tail = &rest[start + 1..];
        let expanded = tail.find('%').and_then(|end| {
            let name = &tail[..end];
            if name.is_empty() {
                return None;
            }
            std::env::var(name).ok().map(|val| (val, end))
        });
        match expanded {
            Some((val, end)) => {
                out.push_str(&val);
                rest = &tail[end + 1..];
            }
            None => {
                // Not a well-formed or resolvable reference: emit the percent
                // literally and keep scanning after it. This leaves unknown
                // vars (`%X%`) and stray percent signs byte-for-byte intact.
                out.push('%');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Effective executable search path: machine PATH + user PATH re-read from the
/// registry, then any extra entries the process environment adds (covers
/// launches from shells with custom PATH). Entries are deduplicated.
#[cfg(target_os = "windows")]
pub fn fresh_search_path() -> Vec<PathBuf> {
    use windows_registry::{CURRENT_USER, LOCAL_MACHINE};

    let read_key = |machine: bool| -> Option<String> {
        let root = if machine { LOCAL_MACHINE } else { CURRENT_USER };
        let subkey = if machine {
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment"
        } else {
            "Environment"
        };
        root.open(subkey)
            .and_then(|k| k.get_string("Path"))
            .ok()
    };

    let mut out: Vec<PathBuf> = Vec::new();
    let mut push_unique = |dir: &str| {
        let trimmed = dir.trim().trim_matches('"');
        if trimmed.is_empty() {
            return;
        }
        let expanded = expand_percent_vars(trimmed);
        let candidate = PathBuf::from(&expanded);
        if out.iter().any(|p| {
            p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase()
                == expanded.replace('/', "\\").trim_end_matches('\\').to_lowercase()
        }) {
            return;
        }
        out.push(candidate);
    };

    for raw in [read_key(true), read_key(false)].into_iter().flatten() {
        for entry in raw.split(';') {
            push_unique(entry);
        }
    }
    if let Some(env_path) = std::env::var_os("PATH") {
        for entry in std::env::split_paths(&env_path) {
            if let Some(s) = entry.to_str() {
                push_unique(s);
            }
        }
    }
    if out.is_empty() {
        if let Some(env_path) = std::env::var_os("PATH") {
            out.extend(std::env::split_paths(&env_path));
        }
    }
    out
}

#[cfg(not(target_os = "windows"))]
pub fn fresh_search_path() -> Vec<PathBuf> {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default()
}

/// Executable file extensions tried for bare names, in priority order.
/// `.exe` first, then batch shims npm/pipx generate. `.ps1` is deliberately
/// excluded: it needs powershell.exe and a different invocation contract.
#[cfg(target_os = "windows")]
const EXE_EXTENSIONS: &[&str] = &["exe", "cmd", "bat"];

/// Resolve a program reference to an executable path.
///
/// Absolute/relative paths with separators and already-existing files pass
/// through unchanged. Bare names (`npx`, `uvx`, `gh`) are searched across
/// `fresh_search_path()` with Windows executable extensions — mirroring what a
/// shell would find, unlike `CreateProcess` which probes `.exe` only.
pub fn resolve_executable(exe: &str) -> Option<PathBuf> {
    let trimmed = exe.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains(['/', '\\']) || trimmed.contains(':') {
        let p = PathBuf::from(trimmed);
        return if p.exists() { Some(p) } else { None };
    }
    if Path::new(trimmed).exists() {
        return Some(PathBuf::from(trimmed));
    }

    let has_ext = trimmed.rsplit_once('.').map(|(_, ext)| !ext.contains(['/', '\\'])).unwrap_or(false)
        && trimmed.rsplit_once('.').map(|(_, ext)| ext.len() <= 5).unwrap_or(false);
    for dir in fresh_search_path() {
        if has_ext {
            let candidate = dir.join(trimmed);
            if candidate.is_file() {
                return Some(candidate);
            }
        } else {
            #[cfg(target_os = "windows")]
            {
                for ext in EXE_EXTENSIONS {
                    let candidate = dir.join(format!("{trimmed}.{ext}"));
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                }
            }
            #[cfg(not(target_os = "windows"))]
            {
                let candidate = dir.join(trimmed);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

/// True when the value is a bare program name (no path separators) — the kind
/// of reference that needs PATH resolution before spawning.
pub fn is_bare_program_name(exe: &str) -> bool {
    let t = exe.trim();
    !t.is_empty() && !t.contains(['/', '\\']) && !t.contains(':')
}

/// Build a tokio command for an external program with console windows hidden.
/// Bare names are resolved through `fresh_search_path`; when resolution fails
/// the original name is kept so the error surfaces the user's input.
pub fn hidden_tokio_command(exe: &str) -> tokio::process::Command {
    let resolved = resolve_executable(exe)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| exe.to_string());
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut cmd = tokio::process::Command::new(resolved);
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// Same for `std::process::Command` call sites.
pub fn hidden_std_command(exe: &str) -> std::process::Command {
    let resolved = resolve_executable(exe)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| exe.to_string());
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut cmd = std::process::Command::new(resolved);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// Kills a spawned CLI together with everything it spawned. Agent processes
/// start MCP servers (npx → cmd + node + conhost, uvx → python), and killing
/// only the direct child leaves those grandchildren running forever — that is
/// how a long-lived app accumulates hundreds of orphan processes. Windows has
/// no process groups we can signal safely, so `taskkill /T` walks the tree.
pub async fn kill_process_tree(child: &mut tokio::process::Child) {
    #[cfg(target_os = "windows")]
    {
        if let Some(pid) = child.id() {
            let mut cmd = tokio::process::Command::new("taskkill");
            cmd.args(["/F", "/T", "/PID", &pid.to_string()])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            let _ = cmd.status().await;
        }
    }
    let _ = child.kill().await;
    let _ = child.wait().await;
}

/// Human-actionable spawn error. Bare names that resolve to nothing almost
/// always mean a missing runtime: npx → Node.js, uvx → uv/Python.
pub fn spawn_hint(exe: &str) -> String {
    let base = exe.trim();
    let lower = base.to_lowercase();
    let runtime = if lower == "npx" || lower == "npm" || lower == "node" {
        Some("Node.js (https://nodejs.org)")
    } else if lower == "uvx" || lower == "uv" {
        Some("uv (https://docs.astral.sh/uv)")
    } else if lower == "python" || lower == "python3" || lower == "py" {
        Some("Python (https://python.org)")
    } else {
        None
    };
    match runtime {
        Some(rt) if is_bare_program_name(base) => {
            format!("«{base}» not found in PATH. Install {rt} and restart AI Proxy.")
        }
        _ => format!("«{base}» not found in PATH. Check that the program is installed, and restart AI Proxy."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_names_detected() {
        assert!(is_bare_program_name("npx"));
        assert!(is_bare_program_name("uvx"));
        assert!(!is_bare_program_name(r"C:\tools\agent.exe"));
        assert!(!is_bare_program_name("./agent"));
        assert!(!is_bare_program_name(""));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn percent_expansion_works() {
        std::env::set_var("AIPX_TEST_ROOT", r"C:\TestRoot");
        let sysroot = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        assert_eq!(
            expand_percent_vars(r"%AIPX_TEST_ROOT%\bin;%SystemRoot%\x"),
            format!(r"C:\TestRoot\bin;{sysroot}\x")
        );
        assert_eq!(expand_percent_vars("100%"), "100%");
        assert_eq!(expand_percent_vars("%UNKNOWN_AIPX_VAR%\\x"), "%UNKNOWN_AIPX_VAR%\\x");
    }

    #[test]
    fn resolves_existing_exe_by_name() {
        // `cmd` always exists on Windows in System32; on unix `sh` exists.
        #[cfg(target_os = "windows")]
        let probe = "cmd";
        #[cfg(not(target_os = "windows"))]
        let probe = "sh";
        let resolved = resolve_executable(probe);
        assert!(resolved.is_some(), "{probe} should resolve through PATH");
        assert!(resolved.unwrap().is_file());
    }

    #[test]
    fn full_paths_pass_through() {
        assert!(resolve_executable(r"C:\definitely\missing\agent.exe").is_none());
        #[cfg(target_os = "windows")]
        {
            let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
            let cmd = format!(r"{sys}\System32\cmd.exe");
            assert!(resolve_executable(&cmd).is_some());
        }
    }

    #[test]
    fn spawn_hint_mentions_node_for_npx() {
        assert!(spawn_hint("npx").contains("Node.js"));
        assert!(spawn_hint("uvx").contains("uv"));
        assert!(spawn_hint("some-random-cli").contains("not found"));
    }

}
