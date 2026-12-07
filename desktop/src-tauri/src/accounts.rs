use crate::discovery::merge_antigravity_accounts;
use crate::types::{AppSettings, ProviderAccountConfig};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub fn legacy_antigravity_as_provider_accounts(settings: &AppSettings) -> Vec<ProviderAccountConfig> {
    merge_antigravity_accounts(&settings.antigravity_accounts)
        .into_iter()
        .map(|acc| ProviderAccountConfig {
            id: acc.id,
            label: acc.label,
            profile_dir: acc.gemini_dir,
            app_data_dir: Some(acc.app_data_dir),
            email: acc.email,
            enabled: acc.enabled,
            managed: acc.managed,
        })
        .collect()
}

pub fn accounts_for_provider(settings: &AppSettings, provider: &str) -> Vec<ProviderAccountConfig> {
    let mut out = settings
        .provider_accounts
        .get(provider)
        .cloned()
        .unwrap_or_default();

    if provider == "antigravity" {
        for legacy in legacy_antigravity_as_provider_accounts(settings) {
            let duplicate = out.iter().any(|a| {
                a.id == legacy.id
                    || Path::new(&a.profile_dir)
                        .to_string_lossy()
                        .eq_ignore_ascii_case(&legacy.profile_dir)
            });
            if !duplicate {
                out.push(legacy);
            }
        }
    }
    out
}

pub fn account_backend_key(provider: &str, account: Option<&ProviderAccountConfig>) -> String {
    account
        .map(|a| format!("{provider}:{}", a.id))
        .unwrap_or_else(|| provider.to_string())
}

pub fn account_backend_label(provider_label: &str, index: usize, account: Option<&ProviderAccountConfig>) -> String {
    match account {
        Some(acc) => format!("{provider_label} {} ({})", index + 1, acc.label),
        None => provider_label.to_string(),
    }
}

pub fn account_model_prefix(provider: &str, account: Option<&ProviderAccountConfig>, single_prefix: &str) -> String {
    match account {
        Some(acc) => format!("{}-{}.", provider, acc.id.replace('_', "-")),
        None => single_prefix.to_string(),
    }
}

fn insert_env(env: &mut HashMap<String, Option<String>>, key: &str, value: impl Into<String>) {
    env.insert(key.to_string(), Some(value.into()));
}

fn insert_home_isolation(env: &mut HashMap<String, Option<String>>, profile_dir: &Path) {
    let home = profile_dir.join("home");
    insert_env(env, "HOME", home.to_string_lossy().to_string());
    insert_env(env, "USERPROFILE", home.to_string_lossy().to_string());
    insert_env(env, "APPDATA", profile_dir.join("appdata").to_string_lossy().to_string());
    insert_env(env, "LOCALAPPDATA", profile_dir.join("local-appdata").to_string_lossy().to_string());
    insert_env(env, "XDG_CONFIG_HOME", profile_dir.join("xdg-config").to_string_lossy().to_string());
    insert_env(env, "XDG_DATA_HOME", profile_dir.join("xdg-data").to_string_lossy().to_string());
    insert_env(env, "XDG_CACHE_HOME", profile_dir.join("xdg-cache").to_string_lossy().to_string());
}

/// Environment variables that give the CLI a separate home state for the account.
/// For providers with documented profile/home override we use it (presence of these
/// variables is verified by strings in the binaries: CODEX_HOME, GROK_HOME, COPILOT_HOME,
/// VIBE_HOME, OPENCODE_DB/XDG_DATA_HOME); on top of that — always full isolation of the standard
/// home/config/data locations as insurance: if the vendor variable doesn't work in a specific
/// CLI version, the files still won't end up in the real home directory
/// of the user and won't overwrite the input of the main profile.
pub fn profile_env_overrides(provider: &str, account: &ProviderAccountConfig) -> HashMap<String, Option<String>> {
    let mut env = HashMap::new();
    let profile = PathBuf::from(&account.profile_dir);
    let profile_s = profile.to_string_lossy().to_string();

    if provider != "antigravity" {
        insert_home_isolation(&mut env, &profile);
    }

    match provider {
        "codex" => insert_env(&mut env, "CODEX_HOME", profile_s),
        "grok" => insert_env(&mut env, "GROK_HOME", profile_s),
        "copilot" => insert_env(&mut env, "COPILOT_HOME", profile_s),
        "mistral" => insert_env(&mut env, "VIBE_HOME", profile_s),
        "kimi" => insert_env(&mut env, "KIMI_CODE_HOME", profile_s),
        "hermes" => insert_env(&mut env, "HERMES_HOME", profile_s),
        "opencode" => {
            insert_env(&mut env, "OPENCODE_DB", profile.join("opencode.db").to_string_lossy().to_string());
        }
        _ => {}
    }

    // Agents commit in the working repos: without user.name/user.email the git user
    // from the isolated home the commit fails. Read the real global gitconfig
    // of the user directly — a copy would get outdated quickly, and this doesn't break honest isolation:
    // the file is only read, logins/passwords aren't stored there.
    if provider != "antigravity" {
        if let Some(real_home) = dirs::home_dir() {
            let gitconfig = real_home.join(".gitconfig");
            if gitconfig.is_file() {
                insert_env(&mut env, "GIT_CONFIG_GLOBAL", gitconfig.to_string_lossy().to_string());
            }
        }
    }
    env
}

pub fn prepare_profile_dirs(provider: &str, account: &ProviderAccountConfig) -> Result<(), String> {
    let profile = PathBuf::from(&account.profile_dir);
    std::fs::create_dir_all(&profile).map_err(|e| e.to_string())?;
    for child in ["home", "appdata", "local-appdata", "xdg-config", "xdg-data", "xdg-cache"] {
        std::fs::create_dir_all(profile.join(child)).map_err(|e| e.to_string())?;
    }
    if provider == "antigravity" {
        if let Some(app_data) = account.app_data_dir.as_deref().filter(|s| !s.trim().is_empty()) {
            std::fs::create_dir_all(profile.join(app_data)).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// File names in which the CLI stores machine/installation identity.
/// Verified against real profiles: gemini/antigravity writes `installation_id`,
/// grok writes `agent_id` — both are 36-character UUIDs inside the CLI's home directory.
const IDENTITY_ARTIFACT_NAMES: [&str; 2] = ["installation_id", "agent_id"];

fn looks_like_uuid(content: &str) -> bool {
    let t = content.trim();
    t.len() == 36 && t.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

fn collect_identity_artifacts(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        // Only real files/directories inside the profile: symlinks are skipped,
        // so that we never step outside the managed account directory.
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        if meta.is_symlink() {
            continue;
        }
        if meta.is_dir() {
            collect_identity_artifacts(&path, depth + 1, out);
        } else if meta.is_file() {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if IDENTITY_ARTIFACT_NAMES.contains(&name) {
                    out.push(path);
                }
            }
        }
    }
}

/// Machine-identity replacement inside the managed account profile.
///
/// The semantics — a stable machine for the account, not rotation per run:
/// for each file-artifact a random UUID is generated once, it
/// is remembered in `.aipx-machine-ids` inside the profile and after that only
/// *restored*, if the CLI overwrote or reissued it. The account
/// looks like the same physical machine between restarts (constant
/// machine-id changes are themselves a bot signal), while different accounts get
/// different identifiers, so the provider doesn't link them to each other and to
/// the user's main machine.
///
/// Returns the number of overwritten files. Never touches anything outside
/// the passed profile directory — the default (unisolated) user
/// profile is not passed here.
pub fn enforce_stable_profile_identity(profile_dir: &Path) -> usize {
    let store_path = profile_dir.join(".aipx-machine-ids");
    let mut assignments: Vec<(String, String)> = std::fs::read_to_string(&store_path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let (k, v) = line.split_once('=')?;
            if k.is_empty() || !looks_like_uuid(v) { None } else { Some((k.to_string(), v.to_string())) }
        })
        .collect();

    let mut artifacts = Vec::new();
    collect_identity_artifacts(profile_dir, 0, &mut artifacts);
    let mut rewritten = 0;
    let mut dirty = false;
    for path in artifacts {
        if path == store_path {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&path) else { continue };
        if !looks_like_uuid(&content) {
            continue;
        }
        let rel = path
            .strip_prefix(profile_dir)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| path.to_string_lossy().to_string());
        let desired = match assignments.iter().find(|(k, _)| k == &rel) {
            Some((_, v)) => v.clone(),
            None => {
                let fresh = uuid::Uuid::new_v4().to_string();
                assignments.push((rel, fresh.clone()));
                dirty = true;
                fresh
            }
        };
        if content.trim() != desired {
            if std::fs::write(&path, &desired).is_ok() {
                rewritten += 1;
            }
        }
    }
    if dirty {
        let body = assignments
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("\n");
        let _ = std::fs::write(&store_path, body);
    }
    rewritten
}

/// Regenerating the profile's machine-identity: forgets all saved UUIDs and
/// issues fresh ones for existing artifacts. After this the account looks like
/// a new machine — e.g. if the old identifier is compromised or
/// the user wants a clean history. Artifacts not yet present on disk,
/// will get fresh UUIDs automatically on first appearance — wiping the store
/// already guarantees that nothing old will be restored.
pub fn regenerate_profile_identity(profile_dir: &Path) -> usize {
    let _ = std::fs::remove_file(profile_dir.join(".aipx-machine-ids"));
    enforce_stable_profile_identity(profile_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_profile_envs_cover_main_providers() {
        let acc = ProviderAccountConfig {
            id: "work".into(),
            label: "Work".into(),
            profile_dir: if cfg!(windows) { r"C:\profiles\work".into() } else { "/tmp/work".into() },
            app_data_dir: None,
            email: None,
            enabled: true,
            managed: true,
        };
        for (provider, key) in [
            ("codex", "CODEX_HOME"),
            ("grok", "GROK_HOME"),
            ("copilot", "COPILOT_HOME"),
            ("mistral", "VIBE_HOME"),
            ("kimi", "KIMI_CODE_HOME"),
            ("hermes", "HERMES_HOME"),
        ] {
            let env = profile_env_overrides(provider, &acc);
            assert_eq!(env.get(key).and_then(|v| v.as_deref()), Some(acc.profile_dir.as_str()));
        }
        let env = profile_env_overrides("opencode", &acc);
        assert!(env.get("OPENCODE_DB").and_then(|v| v.as_deref()).unwrap().ends_with("opencode.db"));
    }

    #[test]
    fn full_home_isolation_applies_to_every_account_provider() {
        let acc = ProviderAccountConfig {
            id: "work".into(),
            label: "Work".into(),
            profile_dir: if cfg!(windows) { r"C:\profiles\work".into() } else { "/tmp/work".into() },
            app_data_dir: None,
            email: None,
            enabled: true,
            managed: true,
        };
        // Guard against non-working vendor-overrides: any provider with
        // managed accounts must get isolated home/data locations,
        // otherwise the second account's entry will overwrite the user's real login.
        for provider in ["codex", "grok", "copilot", "mistral", "kimi", "hermes", "opencode", "devin", "cline", "cursor"] {
            let env = profile_env_overrides(provider, &acc);
            for key in ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "XDG_DATA_HOME"] {
                let val = env.get(key).and_then(|v| v.as_deref());
                assert!(
                    val.map(|v| v.starts_with(&acc.profile_dir)).unwrap_or(false),
                    "{provider}: {key} must point inside the profile, got {val:?}"
                );
            }
        }
    }

    #[test]
    fn stable_identity_rewrites_once_and_keeps_uuid_stable() {
        let root = std::env::temp_dir().join(format!("aipx-idtest-{}", uuid::Uuid::new_v4()));
        let nested = root.join("home").join(".gemini");
        std::fs::create_dir_all(&nested).unwrap();
        let artifact = nested.join("installation_id");
        let original = uuid::Uuid::new_v4().to_string();
        std::fs::write(&artifact, &original).unwrap();
        // A file with the same name but not UUID content — leave alone.
        let odd = root.join("agent_id");
        std::fs::write(&odd, "not-a-uuid-content").unwrap();
        // A random other file — leave alone.
        let other = nested.join("settings.json");
        std::fs::write(&other, "{}").unwrap();

        let rewritten = enforce_stable_profile_identity(&root);
        assert_eq!(rewritten, 1);

        let stable = std::fs::read_to_string(&artifact).unwrap();
        assert_ne!(stable, original, "artifact must be replaced by the profile-owned uuid");
        assert!(looks_like_uuid(&stable), "replacement must remain a valid uuid");
        assert_eq!(std::fs::read_to_string(&odd).unwrap(), "not-a-uuid-content");
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "{}");

        // Re-run — nothing overwrites: the machine is stable.
        let rewritten2 = enforce_stable_profile_identity(&root);
        assert_eq!(rewritten2, 0);
        assert_eq!(std::fs::read_to_string(&artifact).unwrap(), stable);

        // CLI reissued its id — the replacement restores the stable one.
        let regenerated = uuid::Uuid::new_v4().to_string();
        std::fs::write(&artifact, &regenerated).unwrap();
        let rewritten3 = enforce_stable_profile_identity(&root);
        assert_eq!(rewritten3, 1);
        assert_eq!(std::fs::read_to_string(&artifact).unwrap(), stable);

        // Another profile gets another stable id.
        let root2 = std::env::temp_dir().join(format!("aipx-idtest-{}", uuid::Uuid::new_v4()));
        let nested2 = root2.join("home").join(".gemini");
        std::fs::create_dir_all(&nested2).unwrap();
        std::fs::write(nested2.join("installation_id"), &original).unwrap();
        assert_eq!(enforce_stable_profile_identity(&root2), 1);
        let stable2 = std::fs::read_to_string(nested2.join("installation_id")).unwrap();
        assert_ne!(stable2, stable, "different profiles must not share machine identity");

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&root2);
    }

    #[test]
    fn stable_identity_missing_dir_is_noop() {
        let missing = std::env::temp_dir().join("aipx-idtest-does-not-exist-xyz");
        assert_eq!(enforce_stable_profile_identity(&missing), 0);
    }

    #[test]
    fn regenerate_identity_issues_fresh_uuids() {
        let root = std::env::temp_dir().join(format!("aipx-idregen-{}", uuid::Uuid::new_v4()));
        let nested = root.join("home").join(".gemini");
        std::fs::create_dir_all(&nested).unwrap();
        let artifact = nested.join("installation_id");
        std::fs::write(&artifact, uuid::Uuid::new_v4().to_string()).unwrap();

        assert_eq!(enforce_stable_profile_identity(&root), 1);
        let first = std::fs::read_to_string(&artifact).unwrap();

        // Regeneration must yield a different UUID, not restore the old one.
        assert_eq!(regenerate_profile_identity(&root), 1);
        let second = std::fs::read_to_string(&artifact).unwrap();
        assert_ne!(second, first, "regeneration must not reuse the previous machine id");
        assert!(looks_like_uuid(&second));

        // After regeneration the machine is stable again.
        assert_eq!(enforce_stable_profile_identity(&root), 0);
        assert_eq!(std::fs::read_to_string(&artifact).unwrap(), second);

        // Even if the CLI reissues the id between the regeneration and the run —
        // it will already be restored to the new one, not the original.
        std::fs::write(&artifact, uuid::Uuid::new_v4().to_string()).unwrap();
        assert_eq!(enforce_stable_profile_identity(&root), 1);
        assert_eq!(std::fs::read_to_string(&artifact).unwrap(), second);

        let _ = std::fs::remove_dir_all(&root);
    }
}
