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

/// Переменные окружения, которые дают CLI отдельное домашнее состояние для аккаунта.
/// Для провайдеров с documented profile/home override используем его (наличие этих
/// переменных проверено по строкам в бинарниках: CODEX_HOME, GROK_HOME, COPILOT_HOME,
/// VIBE_HOME, OPENCODE_DB/XDG_DATA_HOME); поверх — всегда полная изоляция стандартных
/// home/config/data locations как страховка: если vendor-переменная в конкретной
/// версии CLI не сработает, файлы всё равно не попадут в реальный домашний каталог
/// пользователя и не перезапишут вход основного профиля.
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

    // Агенты коммитят в рабочих репозиториях: без user.name/user.email git-пользователя
    // из изолированного home коммит падает. Читаем реальный глобальный gitconfig
    // пользователя напрямую — копия быстро устарела бы, а честной изоляции это не ломает:
    // файл только читается, логин/пароли там не хранятся.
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

/// Имена файлов, в которых CLI хранят machine/installation identity.
/// Проверено по реальным профилям: gemini/antigravity пишет `installation_id`,
/// grok пишет `agent_id` — оба 36-символьные UUID внутри домашней директории CLI.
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
        // Только реальные файлы/директории внутри профиля: симлинки пропускаем,
        // чтобы никогда не выйти за пределы управляемой директории аккаунта.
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

/// Подмена machine-identity внутри управляемого профиля аккаунта.
///
/// Семантика — стабильная машина на аккаунт, а не ротация на каждый запуск:
/// для каждого файла-артефакта один раз генерируется случайный UUID, он
/// запоминается в `.aipx-machine-ids` внутри профиля и дальше только
/// *восстанавливается*, если CLI его перезаписал или перевыпустил. Аккаунт
/// выглядит одной и той же физической машиной между перезапусками (постоянная
/// смена machine-id — сама по себе бот-сигнал), а разные аккаунты получают
/// разные идентификаторы, так что провайдер не связывает их между собой и с
/// основной машиной пользователя.
///
/// Возвращает число перезаписанных файлов. Никогда не трогает ничего вне
/// переданной директории профиля — дефолтный (неизолированный) профиль
/// пользователя сюда не передают.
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

/// Перегенерация machine-identity профиля: забывает все сохранённые UUID и
/// выписывает свежие для существующих артефактов. Аккаунт после этого выглядит
/// новой машиной — например, если старый идентификатор скомпрометирован или
/// пользователь хочет чистую историю. Артефакты, которых пока нет на диске,
/// получат свежие UUID автоматически при первом появлении — стирание хранилища
/// уже гарантирует, что ничего старого не восстановится.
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
        // Страховка против неработающих vendor-overrides: любой провайдер с
        // managed-аккаунтами обязан получать изолированные home/data locations,
        // иначе вход второго аккаунта перезапишет реальный логин пользователя.
        for provider in ["codex", "grok", "copilot", "mistral", "kimi", "hermes", "opencode", "devin", "cline", "cursor"] {
            let env = profile_env_overrides(provider, &acc);
            for key in ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "XDG_DATA_HOME"] {
                let val = env.get(key).and_then(|v| v.as_deref());
                assert!(
                    val.map(|v| v.starts_with(&acc.profile_dir)).unwrap_or(false),
                    "{provider}: {key} должен указывать внутрь профиля, got {val:?}"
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
        // Файл с тем же именем, но не UUID-содержимым — не трогаем.
        let odd = root.join("agent_id");
        std::fs::write(&odd, "not-a-uuid-content").unwrap();
        // Случайный другой файл — не трогаем.
        let other = nested.join("settings.json");
        std::fs::write(&other, "{}").unwrap();

        let rewritten = enforce_stable_profile_identity(&root);
        assert_eq!(rewritten, 1);

        let stable = std::fs::read_to_string(&artifact).unwrap();
        assert_ne!(stable, original, "artifact must be replaced by the profile-owned uuid");
        assert!(looks_like_uuid(&stable), "replacement must remain a valid uuid");
        assert_eq!(std::fs::read_to_string(&odd).unwrap(), "not-a-uuid-content");
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "{}");

        // Повторный прогон — ничего не перезаписывает: машина стабильна.
        let rewritten2 = enforce_stable_profile_identity(&root);
        assert_eq!(rewritten2, 0);
        assert_eq!(std::fs::read_to_string(&artifact).unwrap(), stable);

        // CLI перевыпустил свой id — подмена восстанавливает стабильный.
        let regenerated = uuid::Uuid::new_v4().to_string();
        std::fs::write(&artifact, &regenerated).unwrap();
        let rewritten3 = enforce_stable_profile_identity(&root);
        assert_eq!(rewritten3, 1);
        assert_eq!(std::fs::read_to_string(&artifact).unwrap(), stable);

        // Другой профиль получает другой стабильный id.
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

        // Перегенерация обязана выдать другой UUID, а не восстановить старый.
        assert_eq!(regenerate_profile_identity(&root), 1);
        let second = std::fs::read_to_string(&artifact).unwrap();
        assert_ne!(second, first, "regeneration must not reuse the previous machine id");
        assert!(looks_like_uuid(&second));

        // После перегенерации машина снова стабильна.
        assert_eq!(enforce_stable_profile_identity(&root), 0);
        assert_eq!(std::fs::read_to_string(&artifact).unwrap(), second);

        // Даже если CLI перевыпустит id между перегенерацией и запуском —
        // восстановится уже новый, а не исходный.
        std::fs::write(&artifact, uuid::Uuid::new_v4().to_string()).unwrap();
        assert_eq!(enforce_stable_profile_identity(&root), 1);
        assert_eq!(std::fs::read_to_string(&artifact).unwrap(), second);

        let _ = std::fs::remove_dir_all(&root);
    }
}
