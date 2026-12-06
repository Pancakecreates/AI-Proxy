use crate::acp_client::{AcpBackend, AcpEndpointConfig, LogFn, StreamSink};
use crate::cancel::CancelToken;
use crate::codex_client::CodexBackend;
use crate::external_client::ExternalBackend;
use crate::discovery::{resolve_cursor_executable, resolve_runtime_executable, ANTIGRAVITY_BINARY_NAMES};
use crate::models::{
    assign_unique_display_names, decode_gateway_model_id, peel_effort_and_speed_suffixes,
    strip_revision_date_suffix, to_gateway_model_id,
};
use crate::pricing::{default_api_pricing, estimate_tokens_from_chars, uses_per_token_billing};
use crate::types::{
    AccountQuotaReport, AppSettings, BackendHealthStatus, BackendKind, BackendModelEntry, SpeedMode,
    ThoughtLevel, TurnResult, UnifiedTurnRequest,
};
use futures::future::join_all;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};

#[derive(Clone)]
pub enum BackendInstance {
    Acp(Arc<AcpBackend>),
    Codex(Arc<CodexBackend>),
    External(Arc<ExternalBackend>),
}

impl BackendInstance {
    pub fn key(&self) -> &str {
        match self {
            Self::Acp(a) => &a.cfg.key,
            Self::Codex(c) => &c.key,
            Self::External(e) => &e.key,
        }
    }

    pub fn kind(&self) -> BackendKind {
        match self {
            Self::Acp(a) => a.cfg.kind,
            Self::Codex(_) => BackendKind::Codex,
            Self::External(_) => BackendKind::External,
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Acp(a) => &a.cfg.label,
            Self::Codex(c) => &c.label,
            Self::External(e) => &e.cfg.display_name,
        }
    }

    pub async fn warm_up(&self, force: bool) -> Result<usize, String> {
        match self {
            Self::Acp(a) => a.warm_up(force).await.map(|v| v.len()),
            Self::Codex(c) => c.warm_up(force).await.map(|v| v.len()),
            Self::External(e) => e.warm_up(force).await.map(|v| v.len()),
        }
    }

    pub async fn list_models(&self) -> Vec<BackendModelEntry> {
        match self {
            Self::Acp(a) => a.list_models().await,
            Self::Codex(c) => c.list_models().await,
            Self::External(e) => e.list_models().await,
        }
    }

    pub async fn get_status(&self) -> BackendHealthStatus {
        match self {
            Self::Acp(a) => a.get_status().await,
            Self::Codex(c) => c.get_status().await,
            Self::External(e) => e.get_status().await,
        }
    }

    pub async fn run_turn(
        &self,
        native_model_id: &str,
        req: &UnifiedTurnRequest,
        sink: Option<StreamSink>,
        cancel: Option<Arc<CancelToken>>,
    ) -> Result<TurnResult, String> {
        match self {
            Self::Acp(a) => a.run_turn(native_model_id, req, sink, cancel).await,
            Self::Codex(c) => c.run_turn(native_model_id, req, sink, cancel).await,
            Self::External(e) => e.run_turn(native_model_id, req, sink, cancel).await,
        }
    }

    pub async fn shutdown(&self) {
        match self {
            Self::Acp(a) => a.shutdown().await,
            Self::Codex(c) => c.shutdown().await,
            Self::External(e) => e.shutdown().await,
        }
    }
}

pub fn is_model_disabled(settings: &AppSettings, m: &BackendModelEntry) -> bool {
    settings.disabled_models.iter().any(|d| {
        d.eq_ignore_ascii_case(&m.qualified_id) || d.eq_ignore_ascii_case(&m.gateway_id)
    })
}

/// Подмена входящего id по пользовательским правилам: точное совпадение,
/// затем lowercase, затем без суффикса [1m], затем без даты ревизии.
fn lookup_model_map<'a>(
    map: &'a HashMap<String, String>,
    raw: &str,
    stripped_1m: &str,
) -> Option<&'a str> {
    map.get(raw)
        .or_else(|| map.get(&raw.to_lowercase()))
        .or_else(|| map.get(stripped_1m))
        .or_else(|| strip_revision_date_suffix(stripped_1m).and_then(|u| map.get(u)))
        .map(|v| v.as_str())
}

const FLEX_MODEL_ID: &str = "flex";
const FLEX_ALT_MODEL_ID: &str = "ai-proxy-flex";

fn is_flex_model_slug(slug: &str) -> bool {
    slug.eq_ignore_ascii_case(FLEX_MODEL_ID) || slug.eq_ignore_ascii_case(FLEX_ALT_MODEL_ID)
}

/// Catalog aliases with an effort/speed suffix (like the free SWE ones at
/// `<base>-max`) keep the base native_id: when the probe matches the entry
/// exactly but carries a suffix beyond its id, the suffix becomes a hint.
fn implied_effort_speed_for_entry(probe: &str, m: &BackendModelEntry) -> (Option<ThoughtLevel>, Option<SpeedMode>) {
    let probe_slug = decode_gateway_model_id(probe).unwrap_or_else(|| probe.to_string());
    let (probe_base, probe_eff, probe_spd) = peel_effort_and_speed_suffixes(&probe_slug);
    let implies = probe_base != probe_slug
        && (probe_base.eq_ignore_ascii_case(&m.native_id)
            || probe_base.eq_ignore_ascii_case(&m.qualified_id));
    (
        if implies { probe_eff } else { None },
        if implies { probe_spd } else { None },
    )
}

fn flex_catalog_entry(max_input_tokens: u64) -> BackendModelEntry {
    BackendModelEntry {
        id: FLEX_MODEL_ID.to_string(),
        name: "AI Proxy Flex".to_string(),
        display_name: "AI Proxy Flex".to_string(),
        gateway_id: to_gateway_model_id(FLEX_MODEL_ID),
        supports_images: true,
        description: "Cost-aware routing across enabled models".to_string(),
        backend_key: "flex".to_string(),
        backend_kind: BackendKind::Flex,
        backend_label: "AI Proxy".to_string(),
        native_id: FLEX_MODEL_ID.to_string(),
        qualified_id: FLEX_MODEL_ID.to_string(),
        brand: "flex".to_string(),
        max_input_tokens,
        max_tokens: 16_384,
        supported_efforts: ThoughtLevel::SCALE.to_vec(),
        // Flex — мета-модель над всем пулом: быстрые режимы она умеет
        // всегда, потому что маршрутизирует на бэкенды, которые их
        // поддерживают (или на заведомо скоростные flash/lightning-классы).
        supported_speeds: vec![SpeedMode::Standard, SpeedMode::Fast, SpeedMode::Ultrafast],
        is_free: true,
    }
}

/// Provider errors do not share one shape, so quota/rate-limit exhaustion is
/// detected by the usual markers across vendors. False positives only cost a
/// deprioritization until the next snapshot refresh, never a hard exclusion.
pub fn looks_like_quota_exhaustion(message: &str) -> bool {
    let m = message.to_lowercase();
    m.contains("429")
        || m.contains("rate limit")
        || m.contains("rate_limit")
        || m.contains("ratelimit")
        || m.contains("too many requests")
        || m.contains("resource_exhausted")
        || m.contains("resource exhausted")
        || m.contains("quota")
        || m.contains("insufficient")
        || m.contains("limit_reached")
        // «Free usage limit reached» у OpenCode и подобные — с пробелами,
        // а не snake_case: без них весь free-пул бэкенда оставался в пуле
        // после фатальной ошибки лимита.
        || m.contains("limit reached")
        || m.contains("usage limit")
        || m.contains("credits")
}

/// Слабый бесплатный эндпоинт openrouter-пула: kilo раздаёт их под своим
/// префиксом (`kilo/...:free`, `kilo/kilo-auto/free`, `kilo/openrouter/free`),
/// а суффикс `:free` — общий маркер openrouter в любом бэкенде. Модели слабые,
/// а сам транспорт по наблюдениям то работает, то нет — для настоящих задач
/// они не нужны, максимум для приветствий в low-тире, да и там после всех
/// остальных бесплатных. Платные/сильные kilo-модели (фильтр All) сюда не
/// попадают: помечены не-бесплатными.
pub fn is_weak_free_endpoint(m: &BackendModelEntry) -> bool {
    if !m.is_free {
        return false;
    }
    let id = m.native_id.to_lowercase();
    id.starts_with("kilo/") || id.ends_with(":free")
}

/// Отражение собственного каталога: бэкенд, чей провайдер направлен обратно
/// на этот прокси (типичный случай — Codex CLI с `base_url = 127.0.0.1:8788`),
/// сообщает в model/list наши же gateway-алиасы как свои модели. Такая запись —
/// не новая модель, а петля прокси→агент→прокси: она дублирует прямую запись
/// с лишним хопом, контекстом агента-посредника и дважды замаскированным айди.
/// Настоящий upstream с таким префиксом прийти не может — он наше изобретение.
fn is_reflected_catalog_echo(native_id: &str) -> bool {
    decode_gateway_model_id(native_id).is_some()
}

/// Скоростной класс модели по имени: flash/lightning/nano/mini/haiku — это
/// заведомо быстрые варианты независимо от того, умеет ли бэкенд явные
/// fast/ultrafast-режимы. Сравнение по токенам, не по подстроке: «minimax»
/// — вендор, а не mini-модель.
pub fn is_fast_class_model(m: &BackendModelEntry) -> bool {
    const FAST_TOKENS: &[&str] = &["flash", "lightning", "nano", "mini", "haiku"];
    m.native_id
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|tok| FAST_TOKENS.contains(&tok))
}

/// Модель пригодна для быстрого режима: либо сама скоростная по классу,
/// либо бэкенд умеет для неё fast/ultrafast.
fn speed_capable(m: &BackendModelEntry) -> bool {
    is_fast_class_model(m)
        || m.supported_speeds
            .iter()
            .any(|s| matches!(s, SpeedMode::Fast | SpeedMode::Ultrafast))
}

/// Токен размера в миллиардах параметров: `30b`, `1.7b`, `a3b` (active).
/// Класс веса, а не поколение: без вырезания «7b» проигрывало бы «14b»,
/// как будто это более старая версия.
fn is_param_size_token(tok: &str) -> bool {
    let t = tok.strip_prefix('a').unwrap_or(tok);
    let Some(num) = t.strip_suffix('b') else {
        return false;
    };
    !num.is_empty()
        && num.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && num.bytes().any(|b| b.is_ascii_digit())
}

/// Убирает размерные токены из id, сохраняя разделители-точки внутри версий
/// (`gemini-3.8` не разваливается), но склеивая токены обратно через дефис.
fn strip_param_size_tokens(lower: &str) -> String {
    lower
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '.')
        .filter(|tok| !tok.is_empty())
        .filter(|tok| !is_param_size_token(tok))
        .collect::<Vec<_>>()
        .join("-")
}

fn digit_group_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"\d+").expect("valid digit regex"))
}

/// Семейство и версия модели для сравнения поколений в flex. Эффорт/спид-пины
/// и контекстный суффикс `-1m` срезаются — они не про поколение. Ключ — только
/// буквы: `gemini-3-8-flash` (devin) и `gemini-3.8-flash` (antigravity) —
/// одна семья, хотя разделители у вендоров разные. Модели без цифр вовсе
/// (adaptive, copilot.auto) версии не имеют и никогда не выбывают.
fn generation_key_version(native_id: &str) -> (String, Vec<u32>) {
    let (base, _, _) = peel_effort_and_speed_suffixes(native_id);
    let lower = base.to_lowercase();
    let lower = lower.strip_suffix("-1m").unwrap_or(&lower).to_string();
    let no_sizes = strip_param_size_tokens(&lower);
    let key: String = no_sizes.chars().filter(|c| c.is_ascii_alphabetic()).collect();
    let version: Vec<u32> = digit_group_re()
        .find_iter(&no_sizes)
        .filter_map(|m| m.as_str().parse::<u32>().ok())
        .collect();
    (key, version)
}

fn version_lt(a: &[u32], b: &[u32]) -> bool {
    let len = a.len().max(b.len());
    for i in 0..len {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        if x != y {
            return x < y;
        }
    }
    false
}

/// Старые поколения не участвуют в автовыборе: внутри каждого семейства
/// остаются только записи с максимальной версией (`swe-1.x` проигрывают
/// `swe-2.1`, `gemini-3.5/3.6/3.7` — `3.8`, `gpt-5.x` — `gpt-6.x`).
/// Ручной выбор старых моделей это не трогает — фильтр живёт только в flex.
/// Пул никогда не пустеет: максимум семейства всегда выживает, а безверсионные
/// записи вообще не фильтруются.
fn filter_current_generations(pool: Vec<BackendModelEntry>) -> Vec<BackendModelEntry> {
    let mut max_per_family: HashMap<String, Vec<u32>> = HashMap::new();
    let keyed: Vec<(String, Vec<u32>)> = pool
        .iter()
        .map(|m| generation_key_version(&m.native_id))
        .collect();
    for (key, ver) in &keyed {
        if ver.is_empty() {
            continue;
        }
        let update = match max_per_family.get(key) {
            Some(cur) => version_lt(cur, ver),
            None => true,
        };
        if update {
            max_per_family.insert(key.clone(), ver.clone());
        }
    }
    let filtered: Vec<BackendModelEntry> = pool
        .into_iter()
        .zip(keyed.iter())
        .filter(|(_, (key, ver))| {
            ver.is_empty()
                || max_per_family
                    .get(key)
                    .map(|max| !version_lt(ver, max))
                    .unwrap_or(true)
        })
        .map(|(m, _)| m)
        .collect();
    filtered
}

/// Geo-blocked providers fail with an opaque precondition error; tell the
/// user exactly which knob fixes it instead of letting the raw message bubble
/// up unexplained.
fn annotate_geo_block(message: String, backend_label: &str) -> String {
    if crate::net::is_geo_block_error(&message) {
        format!(
            "{message} — похоже, провайдер недоступен из вашего региона. Настройте прокси для «{backend_label}» в Настройки → Сеть и прокси."
        )
    } else {
        message
    }
}

/// Обёртка над стрим-sink'ом для ротации flex: события пробрасываются клиенту
/// вживую без задержек, а счётчик помечает момент коммита — первый видимый
/// контент (текст или мысли). Пока счётчик нулевой, ошибка бэкенда невидима
/// снаружи и безопасна для повторной попытки на другом кандидате. Usage не
/// считается контентом: счётчики токенов финальной попытки просто перезапишут
/// промежуточные. Без sink'а (нестриминговый клиент) счётчик остаётся нулём —
/// любая ошибка ротируема.
///
/// Третий элемент — handle форвардера. Читать счётчик можно только после его
/// дренажа: бэкенд к моменту возврата из run_turn уже отдал всё, что собирался
/// (его collector join'ится до возврата во всех трёх клиентах), но форвардер
/// разгребает очередь асинхронно — без ожидания гонка могла бы показать ноль
/// при уже отправленном контенте, и ротация напечатала бы второй ответ.
fn counting_sink(
    sink: &Option<StreamSink>,
) -> (Option<StreamSink>, Arc<AtomicUsize>, Option<tokio::task::JoinHandle<()>>) {
    let counter = Arc::new(AtomicUsize::new(0));
    let Some(real) = sink else {
        return (None, counter, None);
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<crate::acp_client::StreamEvent>();
    let real = real.clone();
    let counting = counter.clone();
    let handle = tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            let is_content = match &ev {
                crate::acp_client::StreamEvent::Text(t) => !t.is_empty(),
                crate::acp_client::StreamEvent::Thinking(t) => !t.is_empty(),
                crate::acp_client::StreamEvent::Usage { .. } => false,
                crate::acp_client::StreamEvent::ThinkingSignature(_) => false,
                crate::acp_client::StreamEvent::ToolUse { .. } => true,
            };
            if is_content {
                counting.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            if real.send(ev).is_err() {
                break;
            }
        }
    });
    (Some(tx), counter, Some(handle))
}

fn effort_scale_rank(level: ThoughtLevel) -> usize {
    ThoughtLevel::SCALE.iter().position(|&v| v == level).unwrap_or(0)
}

/// На truly-free модели экономить reasoning-токены бессмысленно — маржинальная
/// цена нулевая, а сложная задача на низком усилии заметно тупеет. Поэтому
/// сложная задача (классификатор → High) поднимает размышление до максимума
/// той модели, но только поднимает: явно высокое усилие не понижается, а при
/// отключённом мышлении клиента эскалации нет вообще. Для платных и квотных
/// моделей запрошенный уровень сохраняется — там reasoning стоит реальных
/// ресурсов. Модель без поддержки регулировки усилия (пустой supported_efforts:
/// copilot.auto, free-пул OpenCode) эскалировать бессмысленно — передать ей
/// уровень всё равно некуда, а лог бы врал про «размышление max».
fn escalate_effort_for_free_complex_task(
    effort: Option<ThoughtLevel>,
    classified: ThoughtLevel,
    is_free: bool,
    thinking_disabled: bool,
    supported_efforts: &[ThoughtLevel],
) -> Option<ThoughtLevel> {
    if !is_free || thinking_disabled || classified != ThoughtLevel::High {
        return effort;
    }
    let current = effort.unwrap_or(ThoughtLevel::Medium);
    // Явно выключенное размышление — более сильный сигнал, чем «даже на Low»:
    // кто выбрал None, просил не думать вовсе, а не думать слабо.
    if current == ThoughtLevel::None || effort_scale_rank(current) >= effort_scale_rank(ThoughtLevel::High) {
        return effort;
    }
    // Цель — максимум того, что модель реально умеет: для большинства это Max,
    // но если потолок ниже, эскалация всё равно идёт в потолок, а не в пустоту.
    // Модель без регулируемых уровней эскалировать некуда — оставляем как есть.
    let Some(target) = supported_efforts
        .iter()
        .copied()
        .filter(|l| *l != ThoughtLevel::None)
        .max_by_key(|l| effort_scale_rank(*l))
    else {
        return effort;
    };
    if effort_scale_rank(target) <= effort_scale_rank(current) {
        return effort;
    }
    Some(target)
}

/// Мультипликатор стоимости подписки по остатку квоты. Окна без списка
/// моделей относятся ко всем моделям аккаунта; иначе — только если имя из
/// списка пересекается с id модели. Берётся худшее (минимальное) оставшееся
/// окно: забитое хотя бы одно окно ограничивает аккаунт целиком.
///
/// Градация: при большом запасе квота почти бесплатна (уже оплачена), к
/// исчерпанию цена растёт, а почти пустое окно делает аккаунт последним
/// выбором — запрос в него скоро просто упадёт.
pub fn quota_cost_factor(report: &AccountQuotaReport, native_id: &str) -> Option<(f64, f64)> {
    if !report.signed_in || report.windows.is_empty() {
        return None;
    }
    let native = native_id.to_lowercase();
    let mut worst_remaining: Option<f64> = None;
    for w in &report.windows {
        let applies = w.models.is_empty()
            || w.models.iter().any(|pat| {
                let p = pat.trim().to_lowercase();
                !p.is_empty() && (native.contains(&p) || p.contains(&native))
            });
        if applies {
            worst_remaining = Some(match worst_remaining {
                None => w.remaining_percent,
                Some(x) => x.min(w.remaining_percent),
            });
        }
    }
    let remaining = worst_remaining?;
    let factor = if remaining < 5.0 {
        1.2
    } else if remaining < 20.0 {
        0.45
    } else if remaining < 50.0 {
        0.15
    } else {
        0.03
    };
    Some((factor, remaining))
}

fn flex_costs(
    settings: &AppSettings,
    m: &BackendModelEntry,
    quotas: &HashMap<String, AccountQuotaReport>,
) -> (f64, f64) {
    let pricing = settings
        .custom_pricing
        .get(&m.native_id)
        .or_else(|| settings.custom_pricing.get(&m.qualified_id))
        .or_else(|| settings.custom_pricing.get(&m.gateway_id))
        .cloned()
        .unwrap_or_else(|| default_api_pricing(&m.native_id));
    let api_price = (pricing.input_per_1m_usd + pricing.output_per_1m_usd) / 2.0;
    let effective_cost = if uses_per_token_billing(settings, m.backend_kind, &pricing) {
        api_price
    } else if m.is_free {
        0.0
    } else {
        // Subscription CLI accounts are not free capacity, but they do not bill per token.
        // With fresh quota data the factor follows the remaining headroom.
        let factor = quotas
            .get(&m.backend_key)
            .and_then(|r| quota_cost_factor(r, &m.native_id))
            .map(|(f, _)| f)
            .unwrap_or(0.15);
        api_price * factor
    };
    (api_price, effective_cost)
}

fn flex_tier_rank(level: ThoughtLevel) -> u8 {
    match level {
        ThoughtLevel::None | ThoughtLevel::Minimal | ThoughtLevel::Low => 0,
        ThoughtLevel::Medium => 1,
        ThoughtLevel::High | ThoughtLevel::Xhigh | ThoughtLevel::Max => 2,
    }
}

/// Flex picks a tier from the actual request when the client did not ask for a
/// specific effort. This is a deterministic classifier, not a hidden model call:
/// it keeps latency and cost predictable while still sending small mechanical
/// edits to cheap models and long, multi-step work to stronger ones.
/// Приветствие или короткий smalltalk без задачи. Проверяем по словам, а не
/// по подстроке: тогда «привет» — low, но «привет, добавь кнопку» остаётся
/// рабочим запросом и не проваливается в дешёвый тир только из-за вежливого
/// префикса.
fn is_trivial_smalltalk(prompt: &str) -> bool {
    const WORDS: &[&str] = &[
        "привет", "приветствую", "здравствуй", "здравствуйте", "добрый", "доброе", "день", "утро", "вечер",
        "как", "дела", "ты", "вы", "какая", "какой", "модель", "кто", "что", "умеешь", "можешь",
        "спасибо", "благодарю", "пока",
        "hi", "hello", "hey", "there", "how", "are", "you", "what", "model", "who", "thanks", "thank", "bye",
    ];
    let words: Vec<&str> = prompt
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    !words.is_empty() && words.iter().all(|w| WORDS.contains(w))
}

fn classify_flex_task(request: Option<&UnifiedTurnRequest>) -> ThoughtLevel {
    let Some(req) = request else {
        return ThoughtLevel::Medium;
    };
    let last_user = req
        .messages
        .iter()
        .rev()
        .find(|m| m.role.eq_ignore_ascii_case("user"))
        .map(|m| m.text.as_str())
        .unwrap_or("");
    let prompt = last_user.to_lowercase();
    // Системный промпт в размер задачи не входит: у агентских клиентов
    // (Copilot CLI, OpenBot, сам Devin) он неизменно занимает десятки
    // килобайт, и с ним вообще каждый запрос — включая «привет» — перешагивает
    // порог сложности. Сигнал несут только сообщения: там и текст пользователя,
    // и вставленные в разговор материалы.
    let total_chars = req
        .messages
        .iter()
        .map(|m| m.text.len())
        .sum::<usize>();
    let has_images = req.messages.iter().any(|m| !m.images.is_empty());
    let multi_turn = req.messages.len() > 8;

    const COMPLEX: &[&str] = &[
        "архитектур",
        "рефактор",
        "отрефактор",
        "спроектир",
        "debug",
        "отлад",
        "почему не работает",
        "исправь баг",
        "найди причину",
        "оптимиз",
        "безопасн",
        "миграц",
        "тест",
        "implement",
        "architecture",
        "refactor",
        "root cause",
        "security",
        "performance",
        "migration",
        "end-to-end",
        "concurrency",
        "race condition",
    ];
    const SIMPLE: &[&str] = &[
        "переведи",
        "переименуй",
        "переформат",
        "формат",
        "одной строкой",
        "кратко",
        "что такое",
        "сколько будет",
        "typo",
        "rename",
        "translate",
        "reformat",
        "one-liner",
        "summarize",
        "shorten",
    ];

    if has_images {
        return ThoughtLevel::High;
    }
    // Чистый smalltalk последнего сообщения — тривиальная задача, сколько бы
    // реплик ни было в разговоре: ответить на «привет» в контексте диалога
    // не сложнее, чем без контекста. Картинки выше уже отсеклись: «привет»
    // с изображением — это задача на зрение, а не smalltalk.
    if is_trivial_smalltalk(&prompt) {
        return ThoughtLevel::Low;
    }
    if multi_turn || total_chars > 4_000 || COMPLEX.iter().any(|k| prompt.contains(k)) {
        return ThoughtLevel::High;
    }
    if total_chars < 1_200 && SIMPLE.iter().any(|k| prompt.contains(k)) {
        return ThoughtLevel::Low;
    }
    ThoughtLevel::Medium
}

fn context_bonus(m: &BackendModelEntry) -> f64 {
    (m.max_input_tokens.max(1) as f64).ln() / 20.0
}

fn flex_score(
    settings: &AppSettings,
    m: &BackendModelEntry,
    tier: ThoughtLevel,
    median_api_price: f64,
    quotas: &HashMap<String, AccountQuotaReport>,
) -> f64 {
    let (api_price, effective_cost) = flex_costs(settings, m, quotas);
    let ctx = context_bonus(m);
    match flex_tier_rank(tier) {
        // Low tier: real marginal cost only. The api_price of subscription/free
        // models is a fiction (what the model *would* cost per token), and using
        // it here made free capacity lose to cheap-looking quota consumption —
        // e.g. a free SWE model fell into the generic pricing bucket and lost to
        // gemini-flash even though the flash burns a finite quota window while
        // the SWE burns nothing. Context size is no bonus either: candidates are
        // pre-filtered to fit the prompt, and a trivial task gains nothing from
        // a bigger window. Weak openrouter-pool free endpoints carry a small
        // penalty: they lose to every other free model (ties at exactly zero)
        // and to a healthy-quota cheap subscription, but still beat burning
        // real quota — they are the greeting-grade last resort, not a target.
        0 => {
            // Скоростной класс — заметный плюс в low-тире: задачи там простые,
            // и ответ flash/nano-модели за секунду ценнее мифического выигрыша
            // в качестве, которого на «привете» всё равно не видно. Бонус меньше
            // штрафа слабых эндпоинтов и не перевешивает реальную стоимость
            // платных — он раскладывает только бесплатные между собой: быстрый
            // надёжный free, затем быстрый kilo-free, затем медленный free.
            let fast_bonus = if is_fast_class_model(m) { 0.02 } else { 0.0 };
            effective_cost * 3.0 + if is_weak_free_endpoint(m) { 0.015 } else { 0.0 } - fast_bonus
        }
        1 => (api_price - median_api_price).abs() + effective_cost * 0.7 - ctx * 0.1,
        _ => -api_price + effective_cost * 1.5 - ctx * 0.2,
    }
}

fn choose_flex_model(
    settings: &AppSettings,
    candidates: &[BackendModelEntry],
    tier: ThoughtLevel,
    quotas: &HashMap<String, AccountQuotaReport>,
) -> Option<BackendModelEntry> {
    if candidates.is_empty() {
        return None;
    }
    let mut prices: Vec<f64> = candidates
        .iter()
        .map(|m| flex_costs(settings, m, quotas).0)
        .collect();
    prices.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    let median = prices.get(prices.len() / 2).copied().unwrap_or(0.0);

    let mut best: Option<(BackendModelEntry, f64)> = None;
    for candidate in candidates {
        let score = flex_score(settings, candidate, tier, median, quotas);
        let replace = match &best {
            None => true,
            Some((current, current_score)) => {
                score < *current_score - 0.000_001
                    || ((score - *current_score).abs() <= 0.000_001
                        && (candidate.max_input_tokens > current.max_input_tokens
                            || (candidate.max_input_tokens == current.max_input_tokens
                                && candidate.qualified_id < current.qualified_id)))
            }
        };
        if replace {
            best = Some((candidate.clone(), score));
        }
    }
    best.map(|(m, _)| m)
}

fn flex_candidates(
    all_models: &[BackendModelEntry],
    settings: &AppSettings,
    request: Option<&UnifiedTurnRequest>,
    tier: ThoughtLevel,
    speed: Option<SpeedMode>,
) -> Vec<BackendModelEntry> {
    let has_images = request
        .map(|r| r.messages.iter().any(|m| !m.images.is_empty()))
        .unwrap_or(false);
    let prompt_chars = request
        .map(|r| {
            r.system.len()
                + r.messages
                    .iter()
                    .map(|m| m.text.len())
                    .sum::<usize>()
        })
        .unwrap_or(0);
    let needed_tokens = if prompt_chars > 0 {
        estimate_tokens_from_chars(prompt_chars) + 1_024
    } else {
        0
    };

    let mut pool: Vec<BackendModelEntry> = all_models
        .iter()
        .filter(|m| {
            m.backend_kind != BackendKind::Flex
                && !is_model_disabled(settings, m)
                && (!has_images || m.supports_images)
        })
        .cloned()
        .collect();
    // Слабые openrouter-эндпоинты kilo — не для настоящих задач: из medium и
    // high они исключаются совсем, в low остаются запасным вариантом для
    // приветствий. Если фильтр опустошил бы пул целиком (у пользователя только
    // kilo), он не применяется — пустой выбор хуже слабого.
    if flex_tier_rank(tier) > 0 {
        let filtered: Vec<BackendModelEntry> = pool
            .iter()
            .filter(|m| !is_weak_free_endpoint(m))
            .cloned()
            .collect();
        if !filtered.is_empty() {
            pool = filtered;
        }
    }
    // Старые поколения каждого семейства выбывают из автовыбора — ручной
    // выбор в каталоге они не трогают.
    pool = filter_current_generations(pool);
    // Явно запрошенный быстрый режим сужает пул до скоростных моделей —
    // иначе «fast» в адресе flex выбирал бы случайную медленную модель,
    // которая этот режим даже не умеет. Фоллбэк на полный пул, если быстрых
    // нет вовсе: медленный ответ лучше отсутствия ответа.
    if matches!(speed, Some(SpeedMode::Fast) | Some(SpeedMode::Ultrafast)) {
        let filtered: Vec<BackendModelEntry> = pool
            .iter()
            .filter(|m| speed_capable(m))
            .cloned()
            .collect();
        if !filtered.is_empty() {
            pool = filtered;
        }
    }
    if needed_tokens == 0 {
        return pool;
    }
    let fitting: Vec<BackendModelEntry> = pool
        .iter()
        .filter(|m| m.max_input_tokens >= needed_tokens)
        .cloned()
        .collect();
    if fitting.is_empty() { pool } else { fitting }
}

pub struct RunTurnOutput {
    pub turn: TurnResult,
    pub backend_key: String,
    pub backend_label: String,
    pub backend_kind: BackendKind,
    pub effective_effort: Option<String>,
}

/// Результат разрешения целевой модели. Direct — конкретный бэкенд и модель,
/// выбранные явно; Flex — параметры автовыбора, а сама модель пересчитывается
/// на каждой попытке ротации (квоты деградируют по ходу ошибок).
pub enum ResolvedTarget {
    Direct {
        backend: BackendInstance,
        native_id: String,
        hint_effort: Option<ThoughtLevel>,
        hint_speed: Option<SpeedMode>,
    },
    Flex {
        tier: ThoughtLevel,
        classified: ThoughtLevel,
        speed: Option<SpeedMode>,
        client_pinned_tier: bool,
    },
}

#[derive(Debug, Clone)]
pub struct RunTurnError {
    pub message: String,
    pub backend_key: Option<String>,
    pub backend_label: Option<String>,
    pub backend_kind: Option<BackendKind>,
    pub resolved_model: Option<String>,
    pub effort: Option<String>,
    pub cancelled: bool,
}

impl From<String> for RunTurnError {
    fn from(message: String) -> Self {
        Self {
            message,
            backend_key: None,
            backend_label: None,
            backend_kind: None,
            resolved_model: None,
            effort: None,
            cancelled: false,
        }
    }
}

pub struct BackendRouter {
    backends: RwLock<Vec<BackendInstance>>,
    /// Last known non-empty catalog per backend key. Rebuilding backends (any
    /// settings save) constructs cold instances whose warm-up takes seconds —
    /// without this cache the whole catalog and the API blink out for that
    /// window. Persisted on disk so cold app starts serve models immediately.
    model_cache: RwLock<HashMap<String, Vec<BackendModelEntry>>>,
    /// Последние сняпшоты квот по ключу аккаунта (`provider` или
    /// `provider:account-id` — та же схема, что и ключи бэкендов). Обновляется
    /// UI-запросами и фоновой задачей; Flex читает их при выборе модели.
    quota_snapshots: Arc<RwLock<HashMap<String, AccountQuotaReport>>>,
    /// Липкий выбор flex по разговору: ключ — отпечаток первого
    /// пользовательского сообщения (+ cwd), значение — (backend_key,
    /// native_id, tier_rank, момент выбора). Без него каждый ход диалога — новый
    /// автовыбор, и собеседник меняет модель прямо посреди разговора:
    /// на «ты какая модель» один бэкенд отвечает SWE, а через реплику
    /// другой уверенно называет себя Claude. Липкость консистентна, но не
    /// вечна: если тир задачи вырос, квота просела (<5%), кандидат провалился
    /// или прошёл час — выбор пересчитывается.
    flex_sticky: Mutex<HashMap<String, (String, String, u8, std::time::Instant)>>,
    settings: Arc<RwLock<AppSettings>>,
    log: LogFn,
    warmup_lock: Mutex<()>,
}

fn flex_sticky_still_valid(
    saved_rank: u8,
    current_rank: u8,
    backend_key: &str,
    native_id: &str,
    saved_at: std::time::Instant,
    quotas: &HashMap<String, AccountQuotaReport>,
) -> bool {
    if saved_at.elapsed() >= std::time::Duration::from_secs(3600) {
        return false;
    }
    // Если диалог начался с «привет» (Low), а затем перешёл к реальной задаче
    // (Medium/High), не держим весь разговор на слабой/приветственной модели.
    if current_rank > saved_rank {
        return false;
    }
    // Если квота липкого аккаунта упала ниже 5%, пересчитываем выбор заранее,
    // не дожидаясь реального 429 на очередном ходе.
    if quotas
        .get(backend_key)
        .and_then(|r| quota_cost_factor(r, native_id))
        .is_some_and(|(factor, _)| factor >= 1.0)
    {
        return false;
    }
    true
}

/// Ключ липкости разговора. Первое пользовательское сообщение стабильно на
/// протяжении всего диалога — агентские клиенты шлют историю целиком, — а cwd
/// отделяет параллельные проекты друг от друга. Коллизия одинаковых опенеров
/// («привет» в двух разных чатах) безвредна: такие диалоги всё равно получили
/// бы одинаковый автовыбор.
fn flex_conversation_key(req: &UnifiedTurnRequest) -> Option<String> {
    let first_user = req
        .messages
        .iter()
        .find(|m| m.role.eq_ignore_ascii_case("user"))?;
    if first_user.text.trim().is_empty() {
        return None;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    if let Some(cwd) = &req.cwd {
        cwd.hash(&mut h);
    }
    first_user.text.trim().to_lowercase().hash(&mut h);
    Some(format!("{:x}", h.finish()))
}

fn model_cache_path() -> std::path::PathBuf {
    crate::discovery::openbot_app_data_dir()
        .join("OpenBot")
        .join("model-cache.json")
}

fn load_model_cache() -> HashMap<String, Vec<BackendModelEntry>> {
    let path = model_cache_path();
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return HashMap::new();
    };
    let mut cache: HashMap<String, Vec<BackendModelEntry>> = serde_json::from_str(&raw).unwrap_or_else(|e| {
        eprintln!("model-cache.json повреждён, игнорирую: {e}");
        HashMap::new()
    });
    // is_free в кэше — слепок правил той версии приложения, которая его
    // записала. Правила меняются (подписочные CLI перестали быть «бесплатными»),
    // а fingerprint кэша это поле не покрывает — поэтому при загрузке поле
    // пересчитывается по актуальным правилам из (kind, id, name). Иначе
    // протухшее is_free=true (например, copilot.auto из кэша старой версии)
    // вечно выигрывало бы flex-раздачу у честных бесплатных моделей.
    for entries in cache.values_mut() {
        for m in entries.iter_mut() {
            m.is_free = crate::models::infer_is_free(m.backend_kind, &m.native_id, &m.name);
            // gateway_id — тоже слепок старых правил: пересчёт идемпотентен
            // и воспроизводит тот же айди, что и продьюсер (для внешних
            // бэкендов — через общий хелпер `external_gateway_model_id`).
            m.gateway_id = if m.backend_kind == crate::types::BackendKind::External {
                let cfgid = m.backend_key.strip_prefix("ext:").unwrap_or(&m.backend_key);
                crate::models::external_gateway_model_id(cfgid, &m.native_id)
            } else {
                crate::models::to_gateway_model_id(&m.qualified_id)
            };
        }
    }
    cache
}

fn persist_model_cache(cache: &HashMap<String, Vec<BackendModelEntry>>) {
    let path = model_cache_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    match serde_json::to_string(cache) {
        Ok(json) => {
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
        Err(_) => {}
    }
}

/// Cheap change detector for cached catalogs: ids plus the fields that affect
/// routing and display. Counts alone miss in-place refreshes.
fn model_list_fingerprint(entries: &[BackendModelEntry]) -> String {
    let mut parts: Vec<String> = entries
        .iter()
        .map(|m| {
            format!(
                "{}|{}|{}|{}|{}",
                m.qualified_id,
                m.native_id,
                m.max_input_tokens,
                m.supported_efforts.len(),
                m.display_name
            )
        })
        .collect();
    parts.sort();
    parts.join(";")
}

/// Builds the backend instance for one custom ACP agent entry. Shared by the
/// full rebuild and the single-backend restart used after login/logout.
fn build_custom_acp_backend(
    custom: crate::types::CustomAcpAgentConfig,
    kilo_filter: crate::types::KiloFilterMode,
    settings: &Arc<RwLock<AppSettings>>,
    log: &LogFn,
) -> BackendInstance {
    let is_kilo = custom.id.to_lowercase().contains("kilo")
        || custom.name.to_lowercase().contains("kilo")
        || custom.command.to_lowercase().contains("kilo")
        || custom.args.iter().any(|a| a.to_lowercase().contains("kilocode"));
    let mut env = HashMap::new();
    for (k, v) in custom.env {
        env.insert(k, Some(v));
    }
    let auth = custom.auth_method_id.filter(|a| !a.trim().is_empty()).into_iter().collect();
    BackendInstance::Acp(AcpBackend::new(
        AcpEndpointConfig {
            key: format!("custom:{}", custom.id),
            kind: BackendKind::Custom,
            label: custom.name.clone(),
            executable: custom.command,
            args: custom.args,
            env_overrides: env,
            auth_method_ids: auth,
            supports_close_session: false,
            close_force_meta: false,
            qualified_prefix: format!("acp-{}.", custom.id),
            description_prefix: custom.name,
            opencode_filter: None,
            kilo_filter: is_kilo.then_some(kilo_filter),
            discovery_cwd: custom.cwd.filter(|c| !c.trim().is_empty()),
            identity_profile_dir: None,
        },
        settings.clone(),
        log.clone(),
    ))
}

impl BackendRouter {
    pub fn new(settings: Arc<RwLock<AppSettings>>, log: LogFn) -> Arc<Self> {
        Arc::new(Self {
            backends: RwLock::new(Vec::new()),
            model_cache: RwLock::new(load_model_cache()),
            quota_snapshots: Arc::new(RwLock::new(HashMap::new())),
            flex_sticky: Mutex::new(HashMap::new()),
            settings,
            log,
            warmup_lock: Mutex::new(()),
        })
    }

    pub async fn store_quota_snapshots(&self, reports: &[AccountQuotaReport]) {
        let mut cache = self.quota_snapshots.write().await;
        cache.clear();
        for r in reports {
            cache.insert(r.account_key.clone(), r.clone());
        }
    }

    /// A hard quota/rate-limit failure is fresher than any snapshot: degrade the
    /// cached windows of the failing account so flex stops feeding it right away
    /// instead of rediscovering the dead account on every request until the next
    /// background refresh (up to 10 minutes) overwrites the cache with the truth.
    /// Only windows applicable to the failed model are degraded — a dead Claude
    /// window says nothing about the Gemini one. The account stays selectable
    /// as a last resort — a transient 429 is not proof of exhaustion — but it
    /// becomes the most expensive choice.
    pub async fn note_quota_failure(&self, backend_key: &str, native_id: &str) {
        let mut cache = self.quota_snapshots.write().await;
        if let Some(report) = cache.get_mut(backend_key) {
            let native = native_id.to_lowercase();
            let mut matched = false;
            for w in &mut report.windows {
                let applies = w.models.is_empty()
                    || w.models.iter().any(|pat| {
                        let p = pat.trim().to_lowercase();
                        !p.is_empty() && (native.contains(&p) || p.contains(&native))
                    });
                if applies {
                    w.remaining_percent = 0.0;
                    w.used_percent = 100.0;
                    matched = true;
                }
            }
            if !matched {
                for w in &mut report.windows {
                    w.remaining_percent = 0.0;
                    w.used_percent = 100.0;
                }
            }
            return;
        }
        cache.insert(
            backend_key.to_string(),
            AccountQuotaReport {
                account_key: backend_key.to_string(),
                provider: String::new(),
                label: String::new(),
                email: None,
                signed_in: true,
                windows: vec![crate::types::QuotaWindowInfo {
                    label: "failure signal".to_string(),
                    used_percent: 100.0,
                    remaining_percent: 0.0,
                    resets_at: None,
                    window_minutes: None,
                    models: Vec::new(),
                }],
                error: None,
                verification_url: None,
                checked_at: String::new(),
            },
        );
    }

    pub async fn rebuild_backends(&self) {
        let old = {
            let mut g = self.backends.write().await;
            std::mem::take(&mut *g)
        };
        for b in old {
            b.shutdown().await;
        }

        let s = self.settings.read().await.clone();
        let mut next: Vec<BackendInstance> = Vec::new();

        struct AcpBase {
            provider: &'static str,
            kind: BackendKind,
            label: &'static str,
            args: Vec<String>,
            env: HashMap<String, Option<String>>,
            auth: Vec<String>,
            close_session: bool,
            close_force: bool,
            prefix: &'static str,
            desc: &'static str,
            opencode_filter: Option<(crate::types::OpenCodeFilterMode, Vec<String>)>,
        }

        fn push_acp(
            next: &mut Vec<BackendInstance>,
            settings_arc: &Arc<RwLock<AppSettings>>,
            log: &LogFn,
            s: &AppSettings,
            exe: Option<String>,
            base: AcpBase,
        ) {
            let Some(exe) = exe else { return };
            let accounts: Vec<crate::types::ProviderAccountConfig> =
                crate::accounts::accounts_for_provider(s, base.provider)
                    .into_iter()
                    .filter(|a| a.enabled)
                    .collect();
            if accounts.is_empty() && base.provider == "antigravity" {
                return;
            }
            // Дефолтный профиль (вход пользователя в CLI вне приложения) — тоже
            // полноценный аккаунт: остаётся активным рядом с managed-аккаунтами,
            // иначе добавление второго аккаунта молча отключало бы основной.
            // У Antigravity дефолтного профиля нет — там только managed-аккаунты.
            let variants: Vec<Option<crate::types::ProviderAccountConfig>> = if base.provider == "antigravity" {
                accounts.into_iter().map(Some).collect()
            } else {
                let mut v: Vec<Option<crate::types::ProviderAccountConfig>> = vec![None];
                v.extend(accounts.into_iter().map(Some));
                v
            };
            let multi = variants.len() > 1;
            let default_first = base.provider != "antigravity";
            for (i, acc) in variants.into_iter().enumerate() {
                // Индекс среди аккаунтов (не среди variants): при активном дефолтном
                // профиле первый managed-аккаунт всё равно должен быть «1», а не «2».
                let acc_i = if default_first { i.saturating_sub(1) } else { i };
                let mut env = base.env.clone();
                let mut args = base.args.clone();
                let mut prefix = base.prefix.to_string();
                if let Some(a) = &acc {
                    if base.provider == "antigravity" {
                        let app_data = a
                            .app_data_dir
                            .clone()
                            .filter(|v| !v.trim().is_empty())
                            .unwrap_or_else(|| "antigravity-acp".into());
                        args = vec![
                            "acp".into(),
                            format!("--gemini-dir={}", a.profile_dir),
                            format!("--app-data-dir={app_data}"),
                        ];
                        prefix = format!("agy-{}.", a.id);
                    } else {
                        env.extend(crate::accounts::profile_env_overrides(base.provider, a));
                        prefix = crate::accounts::account_model_prefix(base.provider, acc.as_ref(), base.prefix);
                    }
                }
                let key = crate::accounts::account_backend_key(base.provider, acc.as_ref());
                let label = if acc.is_some() {
                    crate::accounts::account_backend_label(base.label, acc_i, acc.as_ref())
                } else {
                    base.label.to_string()
                };
                let desc = if multi && acc.is_some() {
                    format!("{} {}", base.desc, acc_i + 1)
                } else {
                    base.desc.to_string()
                };
                next.push(BackendInstance::Acp(AcpBackend::new(
                    AcpEndpointConfig {
                        key,
                        kind: base.kind,
                        label,
                        executable: exe.clone(),
                        args,
                        env_overrides: env,
                        auth_method_ids: base.auth.clone(),
                        supports_close_session: base.close_session,
                        close_force_meta: base.close_force,
                        qualified_prefix: prefix,
                        description_prefix: desc,
                        opencode_filter: base.opencode_filter.clone(),
                        kilo_filter: None,
                        discovery_cwd: None,
                        identity_profile_dir: acc
                            .as_ref()
                            .filter(|a| a.managed)
                            .map(|a| std::path::PathBuf::from(&a.profile_dir)),
                    },
                    settings_arc.clone(),
                    log.clone(),
                )));
            }
        }

        if s.enable_devin {
            let exe = resolve_runtime_executable("devin", &["devin"], s.devin_path.as_deref());
            push_acp(&mut next, &self.settings, &self.log, &s, exe, AcpBase {
                provider: "devin",
                kind: BackendKind::Devin,
                label: "Devin",
                args: vec!["acp".into(), "--process-model".into(), s.process_model.as_str().into()],
                env: HashMap::new(),
                auth: Vec::new(),
                close_session: true,
                close_force: true,
                prefix: "",
                desc: "Devin",
                opencode_filter: None,
            });
        }

        if s.enable_antigravity {
            let exe = resolve_runtime_executable("antigravity", ANTIGRAVITY_BINARY_NAMES, s.antigravity_path.as_deref());
            let mut env = HashMap::new();
            env.insert("WSL_DISTRO_NAME".into(), Some("OpenBot".into()));
            env.insert("ANTIGRAVITY_CLI_NO_AUTO_UPDATE".into(), Some("1".into()));
            for k in [
                "ANTIGRAVITY_AGENT",
                "ANTIGRAVITY_AGENTAPI_EXE",
                "ANTIGRAVITY_APP_DATA_DIR",
                "ANTIGRAVITY_CONVERSATION_ID",
                "ANTIGRAVITY_CSRF_TOKEN",
                "ANTIGRAVITY_LS_ADDRESS",
                "ANTIGRAVITY_LS_VERSION",
                "ANTIGRAVITY_SOURCE_METADATA",
                "ANTIGRAVITY_TRAJECTORY_ID",
                "GEMINI_HOME",
            ] {
                env.insert(k.into(), None);
            }
            push_acp(&mut next, &self.settings, &self.log, &s, exe, AcpBase {
                provider: "antigravity",
                kind: BackendKind::Antigravity,
                label: "Antigravity",
                args: Vec::new(),
                env,
                auth: Vec::new(),
                close_session: false,
                close_force: false,
                prefix: "agy.",
                desc: "Antigravity",
                opencode_filter: None,
            });
        }

        if s.enable_opencode {
            let exe = resolve_runtime_executable("opencode", &["opencode"], s.opencode_path.as_deref());
            let mut env = HashMap::new();
            env.insert("OPENCODE_DISABLE_AUTOUPDATE".into(), Some("1".into()));
            push_acp(&mut next, &self.settings, &self.log, &s, exe, AcpBase {
                provider: "opencode",
                kind: BackendKind::Opencode,
                label: "OpenCode",
                args: vec!["acp".into()],
                env,
                auth: Vec::new(),
                close_session: false,
                close_force: false,
                prefix: "oc.",
                desc: "OpenCode",
                opencode_filter: Some((s.opencode_filter, s.opencode_providers.clone())),
            });
        }

        if s.enable_grok {
            let exe = resolve_runtime_executable("grok", &["grok"], s.grok_path.as_deref());
            let mut env = HashMap::new();
            env.insert("GROK_OAUTH2_REFERRER".into(), Some("openbot".into()));
            let mut auth_methods = Vec::new();
            if let Some(key) = s.xai_api_key.as_deref().map(|k| k.trim()).filter(|k| !k.is_empty()) {
                env.insert("XAI_API_KEY".into(), Some(key.to_string()));
                auth_methods.push("xai.api_key".to_string());
            }
            auth_methods.push("cached_token".to_string());
            let perm = if s.mode == crate::types::DevinMode::Ask {
                "default"
            } else {
                "bypassPermissions"
            };
            push_acp(&mut next, &self.settings, &self.log, &s, exe, AcpBase {
                provider: "grok",
                kind: BackendKind::Grok,
                label: "Grok Build",
                args: vec![
                    "--no-auto-update".into(),
                    "--permission-mode".into(),
                    perm.into(),
                    "agent".into(),
                    "stdio".into(),
                ],
                env,
                auth: auth_methods,
                close_session: false,
                close_force: false,
                prefix: "grok.",
                desc: "Grok",
                opencode_filter: None,
            });
        }

        if s.enable_codex {
            if let Some(exe) = resolve_runtime_executable("codex", &["codex"], s.codex_path.as_deref()) {
                let accounts: Vec<crate::types::ProviderAccountConfig> =
                    crate::accounts::accounts_for_provider(&s, "codex")
                        .into_iter()
                        .filter(|a| a.enabled)
                        .collect();
                // Как и в push_acp: дефолтный профиль Codex остаётся активным
                // рядом с managed-аккаунтами.
                let variants: Vec<Option<crate::types::ProviderAccountConfig>> = {
                    let mut v: Vec<Option<crate::types::ProviderAccountConfig>> = vec![None];
                    v.extend(accounts.into_iter().map(Some));
                    v
                };
                for (i, acc) in variants.into_iter().enumerate() {
                    let acc_i = i.saturating_sub(1);
                    let env = acc
                        .as_ref()
                        .map(|a| crate::accounts::profile_env_overrides("codex", a))
                        .unwrap_or_default();
                    next.push(BackendInstance::Codex(CodexBackend::new_with_profile(
                        exe.clone(),
                        crate::accounts::account_backend_key("codex", acc.as_ref()),
                        if acc.is_some() {
                            crate::accounts::account_backend_label("Codex", acc_i, acc.as_ref())
                        } else {
                            "Codex".to_string()
                        },
                        crate::accounts::account_model_prefix("codex", acc.as_ref(), "codex."),
                        env,
                        acc.as_ref()
                            .filter(|a| a.managed)
                            .map(|a| std::path::PathBuf::from(&a.profile_dir)),
                        self.settings.clone(),
                        self.log.clone(),
                    )));
                }
            }
        }

        if s.enable_copilot {
            let exe = resolve_runtime_executable("copilot", &["copilot"], s.copilot_path.as_deref());
            push_acp(&mut next, &self.settings, &self.log, &s, exe, AcpBase {
                provider: "copilot",
                kind: BackendKind::Copilot,
                label: "Copilot",
                args: vec!["--acp".into(), "--no-auto-update".into()],
                env: HashMap::new(),
                auth: Vec::new(),
                close_session: false,
                close_force: false,
                prefix: "copilot.",
                desc: "GitHub Copilot",
                opencode_filter: None,
            });
        }

        if s.enable_cursor {
            let exe = resolve_cursor_executable(s.cursor_path.as_deref());
            push_acp(&mut next, &self.settings, &self.log, &s, exe, AcpBase {
                provider: "cursor",
                kind: BackendKind::Cursor,
                label: "Cursor",
                args: vec!["acp".into()],
                env: HashMap::new(),
                auth: Vec::new(),
                close_session: false,
                close_force: false,
                prefix: "cursor.",
                desc: "Cursor",
                opencode_filter: None,
            });
        }

        if s.enable_cline {
            let exe = resolve_runtime_executable("cline", &["cline"], s.cline_path.as_deref());
            let mut env = HashMap::new();
            env.insert("CLINE_SESSION_BACKEND_MODE".into(), Some("local".into()));
            env.insert("CLINE_NO_AUTO_UPDATE".into(), Some("1".into()));
            push_acp(&mut next, &self.settings, &self.log, &s, exe, AcpBase {
                provider: "cline",
                kind: BackendKind::Cline,
                label: "Cline",
                args: vec!["--acp".into()],
                env,
                auth: vec!["cline".into()],
                close_session: false,
                close_force: false,
                prefix: "cline.",
                desc: "Cline",
                opencode_filter: None,
            });
        }

        if s.enable_mistral {
            let exe = resolve_runtime_executable("mistral", &["vibe-acp", "vibe"], s.mistral_path.as_deref());
            let mut env = HashMap::new();
            env.insert("VIBE_ENABLE_TELEMETRY".into(), Some("false".into()));
            env.insert("VIBE_EXPERIMENTAL_ENABLE_MODEL_CATALOG".into(), Some("true".into()));
            push_acp(&mut next, &self.settings, &self.log, &s, exe, AcpBase {
                provider: "mistral",
                kind: BackendKind::Mistral,
                label: "Mistral Vibe",
                args: Vec::new(),
                env,
                auth: vec!["browser-auth".into()],
                close_session: false,
                close_force: false,
                prefix: "mistral.",
                desc: "Mistral",
                opencode_filter: None,
            });
        }

        if s.enable_kimi {
            let exe = resolve_runtime_executable("kimi", &["kimi"], s.kimi_path.as_deref());
            let mut env = HashMap::new();
            env.insert("KIMI_CLI_NO_AUTO_UPDATE".into(), Some("1".into()));
            push_acp(&mut next, &self.settings, &self.log, &s, exe, AcpBase {
                provider: "kimi",
                kind: BackendKind::Kimi,
                label: "Kimi",
                args: vec!["acp".into()],
                env,
                auth: Vec::new(),
                close_session: false,
                close_force: false,
                prefix: "kimi.",
                desc: "Kimi",
                opencode_filter: None,
            });
        }

        if s.enable_hermes {
            let exe = resolve_runtime_executable("hermes", &["hermes"], s.hermes_path.as_deref());
            push_acp(&mut next, &self.settings, &self.log, &s, exe, AcpBase {
                provider: "hermes",
                kind: BackendKind::Hermes,
                label: "Hermes",
                args: vec!["acp".into()],
                env: HashMap::new(),
                auth: Vec::new(),
                close_session: false,
                close_force: false,
                prefix: "hermes.",
                desc: "Hermes",
                opencode_filter: None,
            });
        }

        let kilo_filter = s.kilo_filter;
        for custom in s.custom_acp_agents.into_iter().filter(|c| c.enabled && !c.command.trim().is_empty()) {
            next.push(build_custom_acp_backend(custom, kilo_filter, &self.settings, &self.log));
        }

        for ext in s
            .external_providers
            .into_iter()
            .filter(|e| e.enabled && !e.base_url.trim().is_empty())
        {
            next.push(BackendInstance::External(ExternalBackend::new(
                ext,
                self.settings.clone(),
                self.log.clone(),
            )));
        }

        *self.backends.write().await = next;
    }

    /// Restarts one custom ACP backend in place: the running agent process is
    /// shut down and a cold replacement built from current settings takes its
    /// slot. CLI agents read their credentials once at process start, so after
    /// login/logout the running process keeps using whatever token (or lack of
    /// it) it started with — the user sees a valid login in the UI while every
    /// turn keeps failing auth. Returns true when a backend entry was cycled.
    pub async fn restart_custom_acp_backend(&self, agent_id: &str) -> bool {
        let key = format!("custom:{}", agent_id);
        let (old, pos) = {
            let mut g = self.backends.write().await;
            let Some(pos) = g.iter().position(|b| b.key() == key) else {
                return false;
            };
            (g.remove(pos), pos)
        };
        old.shutdown().await;
        // The shutdown can interleave with a concurrent full rebuild, which
        // already constructs a fresh instance for this key — don't duplicate.
        let already_rebuilt = self.backends.read().await.iter().any(|b| b.key() == key);
        if already_rebuilt {
            return true;
        }

        let s = self.settings.read().await.clone();
        let kilo_filter = s.kilo_filter;
        if let Some(custom) = s
            .custom_acp_agents
            .into_iter()
            .find(|c| c.id == agent_id && c.enabled && !c.command.trim().is_empty())
        {
            let fresh = build_custom_acp_backend(custom, kilo_filter, &self.settings, &self.log);
            let mut g = self.backends.write().await;
            let idx = pos.min(g.len());
            g.insert(idx, fresh);
        }
        // The cached catalog for this key deliberately stays: the fresh
        // backend re-fetches within seconds, and meanwhile the previous list
        // is a far better approximation than an empty gap.
        true
    }

    pub async fn warm_up(&self, force: bool) -> Vec<BackendModelEntry> {
        // No skip-when-non-empty fast path here: it used to leave cold backends
        // un-warmed forever whenever at least one backend already had models.
        // Warm backends return from their own cache instantly, so iterating
        // them all is cheap; the lock only prevents concurrent stampedes.
        let _lock = self.warmup_lock.lock().await;
        let snapshot = self.backends.read().await.clone();
        let tasks = snapshot.iter().map(|b| async move {
            if let Err(e) = b.warm_up(force).await {
                (self.log)("warn", b.key(), &format!("Ошибка прогрева: {e}"));
            }
        });
        join_all(tasks).await;
        self.list_models().await
    }

    pub async fn warm_up_one(&self, backend_key: &str, force: bool) -> Result<Vec<BackendModelEntry>, String> {
        let _lock = self.warmup_lock.lock().await;
        let target = self
            .backends
            .read()
            .await
            .iter()
            .find(|b| b.key() == backend_key)
            .cloned()
            .ok_or_else(|| format!("Бэкенд «{backend_key}» не найден"))?;
        if let Err(e) = target.warm_up(force).await {
            (self.log)("warn", target.key(), &format!("Ошибка прогрева: {e}"));
        }
        Ok(self.list_models().await)
    }

    pub async fn list_models(&self) -> Vec<BackendModelEntry> {
        let snapshot = self.backends.read().await.clone();
        let cached_fallback = self.model_cache.read().await.clone();
        let mut all = Vec::new();
        let mut updates: Vec<(String, Vec<BackendModelEntry>)> = Vec::new();
        for b in &snapshot {
            let live = b.list_models().await;
            if live.is_empty() {
                if let Some(cached) = cached_fallback.get(b.key()) {
                    all.extend(cached.clone());
                }
            } else {
                updates.push((b.key().to_string(), live.clone()));
                all.extend(live);
            }
        }
        if !updates.is_empty() {
            let mut cache = self.model_cache.write().await;
            let mut dirty = false;
            for (key, entries) in updates {
                let changed = match cache.get(&key) {
                    Some(existing) => model_list_fingerprint(existing) != model_list_fingerprint(&entries),
                    None => true,
                };
                if changed {
                    cache.insert(key, entries);
                    dirty = true;
                }
            }
            if dirty {
                persist_model_cache(&cache);
            }
        }
        // Отражения собственного каталога выбрасываются целиком: бэкенд,
        // чей провайдер смотрит обратно на этот прокси, сообщает наши же
        // алиасы как свои модели — сотня записей-петель, дублирующих прямые
        // модели с лишним хопом через агента-посредника.
        let before = all.len();
        all.retain(|m| !is_reflected_catalog_echo(&m.native_id));
        let echoed = before - all.len();
        if echoed > 0 {
            (self.log)(
                "info",
                "catalog",
                &format!("Отброшено отражённых записей каталога: {echoed} (собственные алиасы, вернувшиеся через бэкенд-петлю)"),
            );
        }
        let settings = self.settings.read().await.clone();
        if settings.flex_enabled && !all.is_empty() {
            let max_input = all
                .iter()
                .map(|m| m.max_input_tokens)
                .max()
                .unwrap_or(262_144);
            all.push(flex_catalog_entry(max_input));
        }
        // Дубли из кэша (ACP-клиенты отдают одну модель в нескольких группах
        // выбора) схлопываются до нумерации имён, иначе /v1/models отдаёт два
        // одинаковых id с суффиксами «#2».
        crate::models::dedupe_model_entries(&mut all);
        assign_unique_display_names(&mut all);
        all
    }

    pub async fn get_health_statuses(&self) -> Vec<BackendHealthStatus> {
        let snapshot = self.backends.read().await.clone();
        let cached = self.model_cache.read().await.clone();
        let mut out = Vec::new();
        for b in snapshot {
            let mut status = b.get_status().await;
            // Бэкенд без запущенного процесса отдаёт пустой список, хотя модели
            // в кэше есть. Показываем их число, иначе UI врёт «0 моделей» до
            // первого прогрева. Счётчик берётся только для чтения — процесс не
            // поднимается и запросов провайдеру не делается.
            if status.models_count == 0 {
                if let Some(entries) = cached.get(b.key()) {
                    status.models_count = entries.len();
                }
            }
            out.push(status);
        }
        out
    }

    pub async fn active_session_count(&self) -> usize {
        let mut total = 0;
        for s in self.get_health_statuses().await {
            total += s.active_sessions;
        }
        total
    }

    #[allow(dead_code)]
    pub async fn resolve_target(
        &self,
        requested_model: Option<&str>,
    ) -> Result<(BackendInstance, String, Option<ThoughtLevel>, Option<SpeedMode>, String), String> {
        match self.resolve_target_inner(requested_model, None).await? {
            ResolvedTarget::Direct { backend, native_id, hint_effort, hint_speed } => {
                let qid = native_id.clone();
                Ok((backend, native_id, hint_effort, hint_speed, qid))
            }
            ResolvedTarget::Flex { tier, speed, .. } => {
                // Тестовый вход без запроса: выбираем лучшего кандидата один раз,
                // без ротации — сама ротация живёт в run_turn.
                let s = self.settings.read().await.clone();
                let all_models: Vec<_> = self
                    .list_models()
                    .await
                    .into_iter()
                    .filter(|m| !is_model_disabled(&s, m))
                    .collect();
                let pool = flex_candidates(&all_models, &s, None, tier, speed);
                let quotas = self.quota_snapshots.read().await.clone();
                let choice = choose_flex_model(&s, &pool, tier, &quotas)
                    .ok_or_else(|| "Flex не нашёл доступных моделей: включите хотя бы одну модель в каталоге.".to_string())?;
                let backend = self
                    .backends
                    .read()
                    .await
                    .iter()
                    .find(|b| b.key() == choice.backend_key)
                    .cloned()
                    .ok_or_else(|| format!("Flex выбрал «{}», но его бэкенд недоступен", choice.display_name))?;
                Ok((backend, choice.native_id.clone(), Some(tier), speed, choice.qualified_id.clone()))
            }
        }
    }

    async fn resolve_target_inner(
        &self,
        requested_model: Option<&str>,
        request: Option<&UnifiedTurnRequest>,
    ) -> Result<ResolvedTarget, String> {
        if self.list_models().await.is_empty() {
            self.warm_up(false).await;
        }
        let all_models_full = self.list_models().await;
        let backends = self.backends.read().await.clone();
        let s = self.settings.read().await.clone();

        let raw = requested_model.unwrap_or("").trim();
        if !raw.is_empty() {
            if let Some(m) = all_models_full.iter().find(|m| {
                (m.qualified_id.eq_ignore_ascii_case(raw) || m.gateway_id.eq_ignore_ascii_case(raw))
                    && is_model_disabled(&s, m)
            }) {
                return Err(format!(
                    "Модель «{}» отключена в настройках прокси. Включите её в каталоге моделей или выберите другую.",
                    m.display_name
                ));
            }
        }
        let stripped_1m = raw.strip_suffix("[1m]").or_else(|| raw.strip_suffix("[1M]")).unwrap_or(raw).trim();
        let all_models: Vec<_> = all_models_full
            .iter()
            .filter(|m| !is_model_disabled(&s, m))
            .cloned()
            .collect();

        // Пользовательская подмена id. Клиенты вроде Claude Code присылают
        // датированные ревизии (`claude-sonnet-4-5-20250929`), а в правилах
        // удобнее держать базовый id — поэтому пробуем и срезанный вариант.
        let mapped = lookup_model_map(&s.model_map, raw, stripped_1m).unwrap_or(raw);

        if mapped.is_empty() {
            let b = backends
                .iter()
                .find(|b| b.kind() == BackendKind::Devin)
                .or_else(|| backends.first())
                .cloned()
                .ok_or("Нет активных бэкендов")?;
            return Ok(ResolvedTarget::Direct {
                backend: b,
                native_id: s.default_model.clone(),
                hint_effort: None,
                hint_speed: None,
            });
        }

        let flex_slug = decode_gateway_model_id(mapped).unwrap_or_else(|| mapped.to_string());
        let flex_slug = flex_slug
            .strip_suffix("[1m]")
            .or_else(|| flex_slug.strip_suffix("[1M]"))
            .unwrap_or(&flex_slug)
            .to_string();
        let (flex_base, flex_effort, flex_speed) = peel_effort_and_speed_suffixes(&flex_slug);
        if is_flex_model_slug(&flex_base) {
            let explicit_tier = flex_effort
                .or_else(|| request.and_then(|r| r.requested_effort))
                .or(s.thought_level);
            let classified = classify_flex_task(request);
            let tier = explicit_tier.unwrap_or(classified);
            if all_models.is_empty() {
                return Err("Flex не нашёл доступных моделей: включите хотя бы одну модель в каталоге.".to_string());
            }
            return Ok(ResolvedTarget::Flex {
                tier,
                classified,
                speed: flex_speed,
                client_pinned_tier: explicit_tier.is_some(),
            });
        }

        let mut candidates = vec![mapped.to_string()];
        if raw.to_lowercase().ends_with("[1m]") {
            candidates.push(format!("{stripped_1m}-1m"));
            candidates.push(stripped_1m.to_string());
        }

        for cand in &candidates {
            let decoded = decode_gateway_model_id(cand);
            let mut probes = vec![cand.as_str()];
            if let Some(ref d) = decoded {
                probes.push(d.as_str());
            }
            for probe in probes {
                if let Some(m) = all_models.iter().find(|m| {
                    m.qualified_id.eq_ignore_ascii_case(probe) || m.gateway_id.eq_ignore_ascii_case(probe)
                }) {
                    if let Some(b) = backends.iter().find(|b| b.key() == m.backend_key) {
                        let (hint_eff, hint_spd) = implied_effort_speed_for_entry(probe, m);
                        return Ok(ResolvedTarget::Direct {
                            backend: b.clone(),
                            native_id: m.native_id.clone(),
                            hint_effort: hint_eff,
                            hint_speed: hint_spd,
                        });
                    }
                }
            }
        }

        let last = candidates.last().map(|s| s.as_str()).unwrap_or(mapped);
        let eff_slug = decode_gateway_model_id(last).unwrap_or_else(|| last.to_string());
        let (base_slug, eff, spd) = peel_effort_and_speed_suffixes(&eff_slug);

        for probe in [&eff_slug, &base_slug] {
            if probe.is_empty() {
                continue;
            }
            if let Some(m) = all_models.iter().find(|m| {
                m.qualified_id.eq_ignore_ascii_case(probe)
                    || m.native_id.eq_ignore_ascii_case(probe)
            }) {
                if let Some(b) = backends.iter().find(|b| b.key() == m.backend_key) {
                    let exact = probe == &eff_slug;
                    return Ok(ResolvedTarget::Direct {
                        backend: b.clone(),
                        native_id: m.native_id.clone(),
                        hint_effort: if exact { None } else { eff },
                        hint_speed: if exact { None } else { spd },
                    });
                }
            }
        }

        Err(format!(
            "Модель «{raw}» недоступна: точное совпадение не найдено в каталоге активных бэкендов. Обновите каталог или включите выбранный бэкенд. Запрос не перенаправлен на другую модель."
        ))
    }

    pub async fn run_turn(
        &self,
        req: UnifiedTurnRequest,
        sink: Option<StreamSink>,
        cancel: Option<Arc<CancelToken>>,
    ) -> Result<RunTurnOutput, RunTurnError> {
        match self.resolve_target_inner(req.model.as_deref(), Some(&req)).await? {
            ResolvedTarget::Direct {
                backend,
                native_id,
                hint_effort,
                hint_speed,
            } => self.run_direct_turn(backend, native_id, hint_effort, hint_speed, req, sink, cancel).await,
            ResolvedTarget::Flex {
                tier,
                classified,
                speed,
                client_pinned_tier,
            } => self.run_flex_turn(tier, classified, speed, client_pinned_tier, req, sink, cancel).await,
        }
    }

    /// Явно выбранная модель: одна попытка, никакой ротации — клиент просил
    /// конкретное, и молча подменить его выбор другим бэкендом нельзя.
    async fn run_direct_turn(
        &self,
        backend: BackendInstance,
        native_id: String,
        hint_effort: Option<ThoughtLevel>,
        hint_speed: Option<SpeedMode>,
        mut req: UnifiedTurnRequest,
        sink: Option<StreamSink>,
        cancel: Option<Arc<CancelToken>>,
    ) -> Result<RunTurnOutput, RunTurnError> {
        if req.requested_effort.is_none() {
            req.requested_effort = hint_effort;
        }
        if req.requested_speed.is_none() {
            req.requested_speed = hint_speed;
        }
        let effective_effort = req
            .requested_effort
            .or(self.settings.read().await.thought_level)
            .map(|e| e.as_str().to_string());
        let kind = backend.kind();
        let bkey = backend.key().to_string();
        let blabel = backend.label().to_string();
        let cancel_state = cancel.clone();
        match backend.run_turn(&native_id, &req, sink, cancel).await {
            Ok(turn) => Ok(RunTurnOutput {
                turn,
                backend_key: bkey,
                backend_label: blabel,
                backend_kind: kind,
                effective_effort,
            }),
            Err(message) => {
                let cancelled = cancel_state
                    .as_ref()
                    .map(|c| c.is_cancelled())
                    .unwrap_or(false);
                if !cancelled && looks_like_quota_exhaustion(&message) {
                    self.note_quota_failure(&bkey, &native_id).await;
                    (self.log)(
                        "info",
                        "flex",
                        &format!("Квота «{blabel}» помечена исчерпанной по ошибке запроса — flex будет обходить её до следующего обновления снапшотов"),
                    );
                }
                Err(RunTurnError {
                    message: annotate_geo_block(message, &blabel),
                    backend_key: Some(bkey),
                    backend_label: Some(blabel),
                    backend_kind: Some(kind),
                    resolved_model: Some(native_id),
                    effort: effective_effort,
                    cancelled,
                })
            }
        }
    }

    /// Flex-режим: выбирает лучшего кандидата и при ошибке ротируется на
    /// следующего. Ротация безопасна только до первого контента — как только
    /// клиент увидел текст или мысли, ответ коммитится на текущий бэкенд, а
    /// ошибка уходит наружу как есть (повторная попытка напечатала бы второй
    /// ответ поверх первого). Подавляющее большинство отказов — auth, квота,
    /// геоблок, мёртвый эндпоинт — случается до первого чанка, поэтому
    /// pre-content failover покрывает их полностью, не трогая стриминг.
    async fn run_flex_turn(
        &self,
        tier: ThoughtLevel,
        classified: ThoughtLevel,
        speed: Option<SpeedMode>,
        client_pinned_tier: bool,
        mut req: UnifiedTurnRequest,
        sink: Option<StreamSink>,
        cancel: Option<Arc<CancelToken>>,
    ) -> Result<RunTurnOutput, RunTurnError> {
        // Жёсткий потолок попыток: каждая ошибка до контента стоит рукопожатие
        // сессии, и при массовом сбое лучше вернуть ошибку за обозримое время,
        // чем перебирать весь каталог. Реально выживших кандидатов обычно
        // меньше потолка — цикл кончается исчерпанием пула.
        const MAX_ATTEMPTS: usize = 4;

        let s = self.settings.read().await.clone();
        if req.requested_speed.is_none() {
            req.requested_speed = speed;
        }
        let client_effort = req.requested_effort;
        let convo_key = flex_conversation_key(&req);
        let all_models: Vec<_> = self
            .list_models()
            .await
            .into_iter()
            .filter(|m| !is_model_disabled(&s, m))
            .collect();
        let backends = self.backends.read().await.clone();

        let mut excluded_pairs: Vec<(String, String)> = Vec::new();
        let mut excluded_keys: Vec<String> = Vec::new();
        let mut key_failures: HashMap<String, usize> = HashMap::new();
        let mut last_err: Option<RunTurnError> = None;
        let mut attempts = 0usize;

        while attempts < MAX_ATTEMPTS {
            if cancel.as_ref().map(|c| c.is_cancelled()).unwrap_or(false) {
                break;
            }
            let mut pool = flex_candidates(&all_models, &s, Some(&req), tier, req.requested_speed);
            pool.retain(|m| {
                !excluded_keys.contains(&m.backend_key)
                    && !excluded_pairs
                        .iter()
                        .any(|(k, n)| k == &m.backend_key && n.eq_ignore_ascii_case(&m.native_id))
            });
            // Квоты читаются заново на каждой попытке: note_quota_failure от
            // предыдущей ошибки уже деградировал окна сбойного аккаунта, и
            // пересчёт честно отталкивает от него всю семью моделей.
            let quotas = self.quota_snapshots.read().await.clone();
            // Липкий выбор разговора идёт перед автовыбором: если модель прошлого
            // хода всё ещё в пуле (не отключена, не выбыла ротацией, тянет контекст),
            // диалог продолжается на ней — собеседник не меняет модель посреди
            // разговора. Провал липкого кандидата ротируется как обычно, а
            // победитель перезаписывает запись ниже.
            let current_rank = flex_tier_rank(tier);
            let sticky_choice = if let Some(key) = &convo_key {
                let sticky = self.flex_sticky.lock().await;
                sticky.get(key).and_then(|(bk, nid, saved_rank, at)| {
                    if flex_sticky_still_valid(*saved_rank, current_rank, bk, nid, *at, &quotas) {
                        pool.iter()
                            .find(|m| &m.backend_key == bk && m.native_id.eq_ignore_ascii_case(nid))
                            .cloned()
                    } else {
                        None
                    }
                })
            } else {
                None
            };
            let Some(choice) = sticky_choice.or_else(|| choose_flex_model(&s, &pool, tier, &quotas)) else {
                break;
            };
            let Some(backend) = backends.iter().find(|b| b.key() == choice.backend_key).cloned() else {
                excluded_pairs.push((choice.backend_key.clone(), choice.native_id.clone()));
                continue;
            };
            attempts += 1;

            // Усилие считается на кандидата: тир одинаков для всех, но эскалация
            // за сложность применяется только к truly-free моделям и только
            // если модель вообще умеет регулировать размышление.
            let base_effort = client_effort.or(Some(tier));
            let eff = escalate_effort_for_free_complex_task(
                base_effort,
                classified,
                choice.is_free,
                req.thinking_disabled,
                &choice.supported_efforts,
            );
            req.requested_effort = eff;

            let quota_note = quotas
                .get(&choice.backend_key)
                .and_then(|r| quota_cost_factor(r, &choice.native_id))
                .map(|(_, remaining)| format!(", квота аккаунта: {remaining:.0}% осталось"))
                .unwrap_or_default();
            let escalate_note = if eff != base_effort {
                format!(
                    ", задача сложная + модель бесплатная → размышление {}",
                    eff.map(|e| e.as_str()).unwrap_or("max")
                )
            } else {
                String::new()
            };
            (self.log)(
                "info",
                "flex",
                &format!(
                    "Flex: задача → {}, выбрана «{}» ({}){}{}{}{}",
                    tier.as_str(),
                    choice.display_name,
                    choice.qualified_id,
                    if client_pinned_tier { ", усилие задано клиентом" } else { ", эвристика по задаче" },
                    quota_note,
                    escalate_note,
                    if attempts > 1 { format!(", попытка {attempts} после ротации") } else { String::new() },
                ),
            );

            let kind = backend.kind();
            let bkey = backend.key().to_string();
            let blabel = backend.label().to_string();
            let native_id = choice.native_id.clone();
            let effective_effort = eff
                .or(self.settings.read().await.thought_level)
                .map(|e| e.as_str().to_string());
            let (attempt_sink, content_events, forwarder) = counting_sink(&sink);
            let cancel_state = cancel.clone();

            match backend.run_turn(&native_id, &req, attempt_sink, cancel.clone()).await {
                Ok(turn) => {
                    // Победитель запоминается для следующих ходов разговора —
                    // в том числе после ротации, чтобы диалог не прыгал обратно
                    // на модель, которая уже провалилась в нём.
                    if let Some(key) = &convo_key {
                        let mut sticky = self.flex_sticky.lock().await;
                        if sticky.len() >= 512 {
                            sticky.retain(|_, (_, _, _, at)| at.elapsed() < std::time::Duration::from_secs(3600));
                            if sticky.len() >= 512 {
                                sticky.clear();
                            }
                        }
                        sticky.insert(
                            key.clone(),
                            (bkey.clone(), native_id.clone(), flex_tier_rank(tier), std::time::Instant::now()),
                        );
                    }
                    return Ok(RunTurnOutput {
                        turn,
                        backend_key: bkey,
                        backend_label: blabel,
                        backend_kind: kind,
                        effective_effort,
                    });
                }
                Err(message) => {
                    let cancelled = cancel_state
                        .as_ref()
                        .map(|c| c.is_cancelled())
                        .unwrap_or(false);
                    if cancelled {
                        return Err(RunTurnError {
                            message,
                            backend_key: Some(bkey),
                            backend_label: Some(blabel),
                            backend_kind: Some(kind),
                            resolved_model: Some(native_id),
                            effort: effective_effort,
                            cancelled: true,
                        });
                    }
                    if looks_like_quota_exhaustion(&message) {
                        self.note_quota_failure(&bkey, &native_id).await;
                        (self.log)(
                            "info",
                            "flex",
                            &format!("Квота «{blabel}» помечена исчерпанной по ошибке запроса — flex будет обходить её до следующего обновления снапшотов"),
                        );
                    }
                    // Перед чтением счётчика форвардер дожимает очередь: все
                    // события попытки уже отправлены бэкендом, но могли ещё не
                    // пройти счётчик. Таймаут — страховка от бэкенда, задержавшего
                    // клон sink'а; тогда консервативно считаем ответ коммиченным
                    // (лучше не ротировать, чем продублировать контент).
                    let committed = if let Some(handle) = forwarder {
                        match tokio::time::timeout(std::time::Duration::from_millis(500), handle).await {
                            Ok(_) => content_events.load(std::sync::atomic::Ordering::SeqCst) > 0,
                            Err(_) => true,
                        }
                    } else {
                        false
                    };
                    if committed {
                        // Ответ уже коммичен клиенту — ротация напечатала бы
                        // второй ответ поверх первого. Ошибка уходит наружу.
                        return Err(RunTurnError {
                            message: annotate_geo_block(message, &blabel),
                            backend_key: Some(bkey),
                            backend_label: Some(blabel),
                            backend_kind: Some(kind),
                            resolved_model: Some(native_id),
                            effort: effective_effort,
                            cancelled: false,
                        });
                    }
                    let short: String = message.chars().take(160).collect();
                    (self.log)(
                        "info",
                        "flex",
                        &format!("Flex: «{}» ({blabel}) упал до начала ответа — исключаю его из этого запроса. Ошибка: {short}", choice.display_name),
                    );
                    let failures = key_failures.entry(bkey.clone()).or_insert(0);
                    *failures += 1;
                    if *failures >= 2 && !excluded_keys.contains(&bkey) {
                        // Две разные модели одного бэкенда упали подряд — это
                        // уже не про модель, а про бэкенд: дальше он только
                        // сжигает попытки. Систематический сбой (auth, процесс,
                        // сеть) ловится именно здесь.
                        excluded_keys.push(bkey.clone());
                    }
                    excluded_pairs.push((bkey.clone(), native_id.clone()));
                    last_err = Some(RunTurnError {
                        message: annotate_geo_block(message, &blabel),
                        backend_key: Some(bkey),
                        backend_label: Some(blabel),
                        backend_kind: Some(kind),
                        resolved_model: Some(native_id),
                        effort: effective_effort,
                        cancelled: false,
                    });
                }
            }
        }

        let mut err = last_err.unwrap_or_else(|| {
            RunTurnError::from(
                "Flex не нашёл доступных моделей: включите хотя бы одну модель в каталоге.".to_string(),
            )
        });
        if attempts >= MAX_ATTEMPTS {
            err.message = format!(
                "{} (flex перебрал {MAX_ATTEMPTS} кандидатов — все упали; подробности выше в логах ротации)",
                err.message
            );
        }
        Err(err)
    }

    pub async fn shutdown(&self) {
        let snapshot = self.backends.read().await.clone();
        for b in snapshot {
            b.shutdown().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn unavailable_router() -> Arc<BackendRouter> {
        let settings = Arc::new(RwLock::new(AppSettings::default()));
        let log: LogFn = Arc::new(|_, _, _| {});
        let router = BackendRouter::new(settings.clone(), log.clone());
        let backend = AcpBackend::new(
            AcpEndpointConfig {
                key: "devin".into(),
                kind: BackendKind::Devin,
                label: "Devin".into(),
                executable: "ai-proxy-nonexistent-test-backend".into(),
                args: vec![],
                env_overrides: HashMap::new(),
                auth_method_ids: vec![],
                supports_close_session: false,
                close_force_meta: false,
                qualified_prefix: String::new(),
                description_prefix: String::new(),
                opencode_filter: None,
                kilo_filter: None,
                discovery_cwd: None,
                identity_profile_dir: None,
            },
            settings,
            log,
        );
        router.backends.write().await.push(BackendInstance::Acp(backend));
        router
    }

    #[test]
    fn model_map_lookup_matches_dated_and_undated_claude_ids() {
        let mut map = HashMap::new();
        map.insert("claude-sonnet-4-5".to_string(), "swe-2-1-medium-max".to_string());
        map.insert("exact-case".to_string(), "flex".to_string());

        // датированная ревизия клиента матчится на базовое правило
        assert_eq!(
            lookup_model_map(&map, "claude-sonnet-4-5-20250929", "claude-sonnet-4-5-20250929"),
            Some("swe-2-1-medium-max")
        );
        // точное совпадение и приведение регистра входа к lowercase-ключу правила
        assert_eq!(lookup_model_map(&map, "claude-sonnet-4-5", "claude-sonnet-4-5"), Some("swe-2-1-medium-max"));
        assert_eq!(lookup_model_map(&map, "Exact-Case", "Exact-Case"), Some("flex"));
        // [1m] срезается до lookup — датиревизия пробуется уже без него
        assert_eq!(
            lookup_model_map(&map, "claude-sonnet-4-5-20250929[1m]", "claude-sonnet-4-5-20250929"),
            Some("swe-2-1-medium-max")
        );
        // неизвестный id не подменяется
        assert_eq!(lookup_model_map(&map, "claude-opus-4-6", "claude-opus-4-6"), None);
    }

    #[tokio::test]
    async fn unavailable_explicit_model_never_uses_another_backend_default() {
        let router = unavailable_router().await;
        for requested in [
            "claude-fable-acp-agy-a3f9ab07.g--emini-4-hydrogen[1m]",
            "missing-model",
            "agy-a3f9ab07.gemini-4-hydrogen-high",
        ] {
            let result = router.resolve_target(Some(requested)).await;
            assert!(result.is_err(), "unavailable model {requested} was silently replaced");
            assert!(result.err().unwrap().contains(requested));
        }
    }

    fn custom_agent(id: &str) -> crate::types::CustomAcpAgentConfig {
        crate::types::CustomAcpAgentConfig {
            id: id.into(),
            name: format!("Agent {id}"),
            command: "ai-proxy-nonexistent-test-agent".into(),
            args: vec!["acp".into()],
            env: HashMap::new(),
            cwd: None,
            auth_method_id: None,
            enabled: true,
        }
    }

    #[tokio::test]
    async fn restart_custom_acp_backend_cycles_instance_and_keeps_slot() {
        let settings = Arc::new(RwLock::new(AppSettings::default()));
        settings.write().await.custom_acp_agents = vec![custom_agent("kilo-test"), custom_agent("other")];
        let log: LogFn = Arc::new(|_, _, _| {});
        let router = BackendRouter::new(settings, log);
        router.rebuild_backends().await;

        async fn custom_keys(router: &BackendRouter) -> Vec<String> {
            // Other providers may or may not build depending on machine state;
            // only the custom entries are deterministic here.
            router
                .backends
                .read()
                .await
                .iter()
                .map(|b| b.key().to_string())
                .filter(|k| k.starts_with("custom:"))
                .collect()
        }

        let before = custom_keys(&router).await;
        assert_eq!(before, vec!["custom:kilo-test".to_string(), "custom:other".to_string()]);
        let first_ptr = {
            let g = router.backends.read().await;
            let pos = g.iter().position(|b| b.key() == "custom:kilo-test").expect("kilo backend present");
            match &g[pos] {
                BackendInstance::Acp(a) => Arc::as_ptr(a),
                _ => panic!("expected acp backend"),
            }
        };

        assert!(router.restart_custom_acp_backend("kilo-test").await);

        // Slot order among the custom entries is preserved across the restart.
        let after = custom_keys(&router).await;
        assert_eq!(after, before);
        let second_ptr = {
            let g = router.backends.read().await;
            let pos = g.iter().position(|b| b.key() == "custom:kilo-test").expect("kilo backend present");
            match &g[pos] {
                BackendInstance::Acp(a) => Arc::as_ptr(a),
                _ => panic!("expected acp backend"),
            }
        };
        assert_ne!(first_ptr, second_ptr, "restart must produce a fresh backend instance");
    }

    #[tokio::test]
    async fn restart_custom_acp_backend_drops_disabled_or_removed_agent() {
        let settings = Arc::new(RwLock::new(AppSettings::default()));
        settings.write().await.custom_acp_agents = vec![custom_agent("kilo-test")];
        let log: LogFn = Arc::new(|_, _, _| {});
        let router = BackendRouter::new(settings.clone(), log);
        router.rebuild_backends().await;
        assert!(router.backends.read().await.iter().any(|b| b.key() == "custom:kilo-test"));

        // Agent deleted from settings between rebuild and restart: the old
        // process is shut down and nothing takes its place.
        settings.write().await.custom_acp_agents.clear();
        assert!(router.restart_custom_acp_backend("kilo-test").await);
        assert!(!router.backends.read().await.iter().any(|b| b.key() == "custom:kilo-test"));
    }

    #[tokio::test]
    async fn restart_custom_acp_backend_unknown_agent_is_noop() {
        let settings = Arc::new(RwLock::new(AppSettings::default()));
        let log: LogFn = Arc::new(|_, _, _| {});
        let router = BackendRouter::new(settings, log);
        assert!(!router.restart_custom_acp_backend("missing").await);
    }


    fn flex_test_model(id: &str, backend: BackendKind, free: bool, context: u64) -> BackendModelEntry {
        BackendModelEntry {
            id: id.into(),
            name: id.into(),
            display_name: id.into(),
            gateway_id: id.into(),
            supports_images: true,
            description: String::new(),
            backend_key: format!("{backend:?}"),
            backend_kind: backend,
            backend_label: format!("{backend:?}"),
            native_id: id.into(),
            qualified_id: id.into(),
            brand: "test".into(),
            max_input_tokens: context,
            max_tokens: 8192,
            supported_efforts: vec![],
            supported_speeds: vec![],
            is_free: free,
        }
    }

    #[test]
    fn flex_gateway_id_is_claude_compatible_and_decodes_to_flex() {
        let entry = flex_catalog_entry(262_144);
        assert_eq!(entry.gateway_id, "claude-fable-acp-flex");
        assert!(crate::models::is_claude_desktop_compatible_id(&entry.gateway_id));
        assert_eq!(decode_gateway_model_id(&entry.gateway_id).as_deref(), Some(FLEX_MODEL_ID));
    }

    #[test]
    fn effort_alias_implies_hint_but_base_variant_does_not() {
        // The SWE-max alias entry: qualified carries the suffix, native is the base.
        let mut alias = flex_test_model("swe-2-1-medium", BackendKind::Devin, true, 262_144);
        alias.qualified_id = "swe-2-1-medium-max".into();
        alias.id = alias.qualified_id.clone();
        alias.gateway_id = crate::models::to_gateway_model_id("swe-2-1-medium-max");
        let (eff, spd) = implied_effort_speed_for_entry(&alias.qualified_id, &alias);
        assert_eq!(eff, Some(ThoughtLevel::Max));
        assert_eq!(spd, None);
        // the hint also comes through the gateway id (claude-fable-acp- prefix)
        let (eff2, _) = implied_effort_speed_for_entry(&alias.gateway_id, &alias);
        assert_eq!(eff2, Some(ThoughtLevel::Max));
        // the base entry does NOT imply effort: -medium is part of the id itself
        let base = flex_test_model("swe-2-1-medium", BackendKind::Devin, true, 262_144);
        let (eff3, spd3) = implied_effort_speed_for_entry("swe-2-1-medium", &base);
        assert_eq!(eff3, None);
        assert_eq!(spd3, None);
        // and neither does a native model that already is an effort variant
        let variant = flex_test_model("claude-sonnet-5-5-high", BackendKind::Devin, false, 200_000);
        let (eff4, _) = implied_effort_speed_for_entry("claude-sonnet-5-5-high", &variant);
        assert_eq!(eff4, None);
    }

    #[test]
    fn flex_low_prefers_free_or_cheap_models() {
        let settings = AppSettings::default();
        let candidates = vec![
            flex_test_model("claude-opus-5", BackendKind::Devin, false, 1_000_000),
            flex_test_model("opencode-go/kimi-k2.5", BackendKind::Opencode, true, 262_144),
            flex_test_model("expensive-api-model", BackendKind::External, false, 128_000),
        ];
        let chosen = choose_flex_model(&settings, &candidates, ThoughtLevel::Low, &HashMap::new()).expect("low choice");
        assert_eq!(chosen.native_id, "opencode-go/kimi-k2.5");
    }

    #[test]
    fn flex_low_prefers_truly_free_over_quota_burning_flash() {
        // Реальный сценарий из эксплуатации: «привет» в low-режиме уходил в
        // gemini-flash на Antigravity, потому что фиктивная цена flash ниже,
        // хотя бесплатная SWE не сжигает вообще ничего, а flash ест окно квоты.
        let settings = AppSettings::default();
        let candidates = vec![
            flex_test_model("swe-2-1-medium", BackendKind::Devin, true, 262_144),
            flex_test_model("gemini-3.8-flash", BackendKind::Antigravity, false, 1_000_000),
        ];
        let mut quotas = HashMap::new();
        quotas.insert(
            format!("{:?}", BackendKind::Antigravity),
            quota_report(&format!("{:?}", BackendKind::Antigravity), 95.0, Vec::new()),
        );
        for tier in [ThoughtLevel::None, ThoughtLevel::Minimal, ThoughtLevel::Low] {
            let chosen = choose_flex_model(&settings, &candidates, tier, &quotas).expect("low choice");
            assert_eq!(chosen.native_id, "swe-2-1-medium", "tier {}", tier.as_str());
        }
    }

    #[test]
    fn flex_low_free_models_never_lose_to_each_other_on_fiction_price() {
        // Две бесплатные модели с разной фиктивной ценой: выбор между ними
        // не должен зависеть от того, сколько они «стоили бы» в платном API.
        let settings = AppSettings::default();
        let candidates = vec![
            flex_test_model("swe-2-1-medium", BackendKind::Devin, true, 262_144),
            flex_test_model("opencode-go/deepseek-v4.1-flash", BackendKind::Opencode, true, 262_144),
        ];
        let chosen = choose_flex_model(&settings, &candidates, ThoughtLevel::Low, &HashMap::new()).expect("low choice");
        assert!(chosen.is_free, "a free model must win among free models");
        let (_, cost) = flex_costs(&settings, &chosen, &HashMap::new());
        assert_eq!(cost, 0.0);
    }

    #[test]
    fn flex_high_prefers_strong_subscription_model_over_paying_twice() {
        let settings = AppSettings::default();
        let candidates = vec![
            flex_test_model("gemini-4-flash", BackendKind::Antigravity, false, 1_000_000),
            flex_test_model("claude-opus-5", BackendKind::Devin, false, 1_000_000),
            flex_test_model("small-paid-api", BackendKind::External, false, 128_000),
        ];
        let chosen = choose_flex_model(&settings, &candidates, ThoughtLevel::High, &HashMap::new()).expect("high choice");
        assert_eq!(chosen.native_id, "claude-opus-5");
    }

    fn quota_report(key: &str, remaining: f64, models: Vec<String>) -> AccountQuotaReport {
        AccountQuotaReport {
            account_key: key.into(),
            provider: key.into(),
            label: key.into(),
            email: None,
            signed_in: true,
            windows: vec![crate::types::QuotaWindowInfo {
                label: "w".into(),
                used_percent: 100.0 - remaining,
                remaining_percent: remaining,
                resets_at: None,
                window_minutes: None,
                models,
            }],
            error: None,
            verification_url: None,
            checked_at: String::new(),
        }
    }

    #[test]
    fn quota_cost_factor_bands_follow_remaining_headroom() {
        for (remaining, expected) in [(90.0, 0.03), (50.0, 0.03), (49.9, 0.15), (20.0, 0.15), (19.9, 0.45), (5.0, 0.45), (4.9, 1.2), (0.0, 1.2)] {
            let r = quota_report("devin", remaining, Vec::new());
            let (factor, rem) = quota_cost_factor(&r, "anything").expect("factor");
            assert_eq!(factor, expected, "remaining {remaining}");
            assert_eq!(rem, remaining);
        }
        // без входа или без окон данных нет — маршрутизация на базовом факторе
        let mut unsigned = quota_report("devin", 90.0, Vec::new());
        unsigned.signed_in = false;
        assert!(quota_cost_factor(&unsigned, "x").is_none());
        let mut empty = quota_report("devin", 90.0, Vec::new());
        empty.windows.clear();
        assert!(quota_cost_factor(&empty, "x").is_none());
    }

    #[test]
    fn quota_windows_bind_to_listed_models_only() {
        let r = quota_report("antigravity:a1", 80.0, vec!["gemini-3-pro".into()]);
        assert!(quota_cost_factor(&r, "gemini-3-pro-high").is_some(), "window model is a substring of the native id");
        assert!(quota_cost_factor(&r, "claude-sonnet-5-5").is_none(), "other families are not limited by this window");
        // худшее из применимых окон побеждает
        let mut r2 = quota_report("antigravity:a1", 90.0, Vec::new());
        r2.windows.push(crate::types::QuotaWindowInfo {
            label: "w2".into(),
            used_percent: 97.0,
            remaining_percent: 3.0,
            resets_at: None,
            window_minutes: None,
            models: vec!["gemini".into()],
        });
        let (_, rem) = quota_cost_factor(&r2, "gemini-3-pro").expect("factor");
        assert_eq!(rem, 3.0);
    }

    #[test]
    fn flex_prefers_subscription_with_headroom_over_exhausted_one() {
        let settings = AppSettings::default();
        let mut fresh = flex_test_model("claude-opus-5", BackendKind::Antigravity, false, 1_000_000);
        fresh.backend_key = "antigravity:fresh".into();
        fresh.qualified_id = "agy-fresh.claude-opus-5".into();
        let mut exhausted = flex_test_model("claude-opus-5", BackendKind::Antigravity, false, 1_000_000);
        exhausted.backend_key = "antigravity:tired".into();
        exhausted.qualified_id = "agy-tired.claude-opus-5".into();
        // одинаковые модели на двух аккаунтах: без квот выбор почти произволен,
        // со сняпшотами обязан уйти на аккаунт с запасом
        let mut quotas = HashMap::new();
        quotas.insert("antigravity:fresh".to_string(), quota_report("antigravity:fresh", 95.0, Vec::new()));
        quotas.insert("antigravity:tired".to_string(), quota_report("antigravity:tired", 2.0, Vec::new()));
        for tier in [ThoughtLevel::Low, ThoughtLevel::Medium, ThoughtLevel::High] {
            let chosen = choose_flex_model(&settings, &[fresh.clone(), exhausted.clone()], tier, &quotas)
                .expect("choice");
            assert_eq!(chosen.backend_key, "antigravity:fresh", "tier {}", tier.as_str());
        }
    }

    #[test]
    fn flex_without_quota_data_keeps_baseline_subscription_cost() {
        let settings = AppSettings::default();
        let mut m = flex_test_model("claude-opus-5", BackendKind::Devin, false, 1_000_000);
        m.backend_key = "devin".into();
        let (_, baseline) = flex_costs(&settings, &m, &HashMap::new());
        let mut quotas = HashMap::new();
        quotas.insert("devin".to_string(), quota_report("devin", 100.0, Vec::new()));
        let (_, quota_aware) = flex_costs(&settings, &m, &quotas);
        assert!(quota_aware < baseline, "full headroom is cheaper than the baseline: {quota_aware} vs {baseline}");
        let mut tired = HashMap::new();
        tired.insert("devin".to_string(), quota_report("devin", 1.0, Vec::new()));
        let (_, exhausted_cost) = flex_costs(&settings, &m, &tired);
        assert!(exhausted_cost > baseline, "near-exhausted is pricier than the baseline: {exhausted_cost} vs {baseline}");
        // per-token billing ignores quotas entirely: real money is real money
        let api = flex_test_model("gpt-5", BackendKind::External, false, 400_000);
        let (_, api_empty) = flex_costs(&settings, &api, &HashMap::new());
        let (_, api_quota) = flex_costs(&settings, &api, &quotas);
        assert_eq!(api_empty, api_quota);
    }

    fn flex_request(text: &str) -> UnifiedTurnRequest {
        UnifiedTurnRequest {
            model: Some("flex".into()),
            system: String::new(),
            messages: vec![crate::types::NormalizedMessage {
                role: "user".into(),
                text: text.into(),
                images: vec![],
                ..Default::default()
            }],
            requested_effort: None,
            thinking_disabled: false,
            thinking_budget: None,
            requested_speed: None,
            cwd: None,
            ..Default::default()
        }
    }

    #[test]
    fn flex_task_classifier_uses_complexity_signals() {
        assert_eq!(
            classify_flex_task(Some(&flex_request("привет"))),
            ThoughtLevel::Low
        );
        assert_eq!(
            classify_flex_task(Some(&flex_request("hello"))),
            ThoughtLevel::Low
        );
        assert_eq!(
            classify_flex_task(Some(&flex_request("переведи это на английский"))),
            ThoughtLevel::Low
        );
        assert_eq!(
            classify_flex_task(Some(&flex_request("переименуй переменную"))),
            ThoughtLevel::Low
        );
        assert_eq!(
            classify_flex_task(Some(&flex_request("спроектируй архитектуру сервиса"))),
            ThoughtLevel::High
        );
        assert_eq!(
            classify_flex_task(Some(&flex_request("исправь баг с гонкой при записи"))),
            ThoughtLevel::High
        );
        assert_eq!(
            classify_flex_task(Some(&flex_request("добавь кнопку в настройки"))),
            ThoughtLevel::Medium
        );
    }

    #[test]
    fn quota_exhaustion_detection_covers_vendor_shapes() {
        for msg in [
            "HTTP 429 Too Many Requests",
            "rate limit exceeded for model",
            "error: resource_exhausted",
            "Quota exceeded for quota metric 'requests'",
            "insufficient credits on account",
            "you have reached your usage limit_reached",
            "RateLimitError: slow down",
        ] {
            assert!(looks_like_quota_exhaustion(msg), "should detect: {msg}");
        }
        for msg in [
            "connection reset by peer",
            "backend exited with code 1",
            "authentication failed: invalid token",
            "model not found",
            "context length exceeded",
        ] {
            assert!(!looks_like_quota_exhaustion(msg), "should not detect: {msg}");
        }
    }

    #[tokio::test]
    async fn quota_failure_degrades_only_matching_windows() {
        let settings = Arc::new(RwLock::new(AppSettings::default()));
        let log: LogFn = Arc::new(|_, _, _| {});
        let router = BackendRouter::new(settings, log);

        let mut report = quota_report("agy:main", 80.0, vec!["claude".into()]);
        report.windows.push(crate::types::QuotaWindowInfo {
            label: "gemini".into(),
            used_percent: 10.0,
            remaining_percent: 90.0,
            resets_at: None,
            window_minutes: None,
            models: vec!["gemini".into()],
        });
        router.store_quota_snapshots(&[report]).await;

        router.note_quota_failure("agy:main", "claude-opus-5").await;
        let cache = router.quota_snapshots.read().await;
        let r = cache.get("agy:main").expect("report");
        let claude = r.windows.iter().find(|w| w.models.contains(&"claude".to_string())).unwrap();
        let gemini = r.windows.iter().find(|w| w.models.contains(&"gemini".to_string())).unwrap();
        assert_eq!(claude.remaining_percent, 0.0, "failed model window is exhausted");
        assert_eq!(gemini.remaining_percent, 90.0, "other family window is untouched");
        drop(cache);

        // аккаунт без снапшота получает синтетическую запись — flex увидит его как последний выбор
        router.note_quota_failure("devin:main", "swe-2").await;
        let cache = router.quota_snapshots.read().await;
        let synth = cache.get("devin:main").expect("synthetic report");
        let (factor, _) = quota_cost_factor(synth, "swe-2").expect("factor for synthetic");
        assert_eq!(factor, 1.2, "synthetic exhaustion is the last-resort band");
    }

    #[test]
    fn weak_free_endpoints_cover_kilo_and_openrouter_free_shapes() {
        for (id, free, expected) in [
            ("kilo/kilo-auto/free", true, true),
            ("kilo/openrouter/free", true, true),
            ("kilo/nvidia/nemotron-3.5-lightning:free", true, true),
            ("kilo/reflection/beam-free", true, true),
            ("baidu/ernie-5.5-flash-preview:free", true, true),
            // сильные платные kilo-модели при фильтре All — не слабые эндпоинты
            ("kilo/anthropic/claude-opus-4.5", false, false),
            // бесплатные, но не openrouter-пул: свои рабочие бесплатные модели
            ("swe-2-1-medium", true, false),
            ("opencode-go/glm-5.3", true, false),
            ("opencode/big-pickle", true, false),
            // платная случайно совпавшая по форме не страдает
            ("kilo/openrouter/free", false, false),
        ] {
            let m = flex_test_model(id, BackendKind::Custom, free, 128_000);
            assert_eq!(is_weak_free_endpoint(&m), expected, "id {id}");
        }
    }

    #[test]
    fn flex_candidates_drop_weak_free_above_low_but_keep_them_in_low() {
        let settings = AppSettings::default();
        let pool = vec![
            flex_test_model("swe-2-1-medium", BackendKind::Devin, true, 262_144),
            flex_test_model("kilo/openrouter/free", BackendKind::Custom, true, 128_000),
            flex_test_model("kilo/nvidia/nemotron:free", BackendKind::Custom, true, 128_000),
        ];
        for tier in [ThoughtLevel::None, ThoughtLevel::Minimal, ThoughtLevel::Low] {
            let got = flex_candidates(&pool, &settings, None, tier, None);
            assert_eq!(got.len(), 3, "tier {} keeps weak free for greetings", tier.as_str());
        }
        for tier in [ThoughtLevel::Medium, ThoughtLevel::High, ThoughtLevel::Max] {
            let got = flex_candidates(&pool, &settings, None, tier, None);
            assert_eq!(got.len(), 1, "tier {} drops weak openrouter endpoints", tier.as_str());
            assert_eq!(got[0].native_id, "swe-2-1-medium");
        }
        // если kilo — единственное, что есть, фильтр не применяется: слабый выбор лучше пустого
        let only_kilo = vec![flex_test_model("kilo/openrouter/free", BackendKind::Custom, true, 128_000)];
        let got = flex_candidates(&only_kilo, &settings, None, ThoughtLevel::High, None);
        assert_eq!(got.len(), 1, "weak endpoint survives when it is the only capacity");
    }

    #[test]
    fn flex_low_ranks_weak_free_below_other_free_capacity() {
        let settings = AppSettings::default();
        let weak = flex_test_model("kilo/openrouter/free", BackendKind::Custom, true, 262_144);
        let strong_free = flex_test_model("swe-2-1-medium", BackendKind::Devin, true, 262_144);
        let weak_score = flex_score(&settings, &weak, ThoughtLevel::Low, 0.0, &HashMap::new());
        let strong_score = flex_score(&settings, &strong_free, ThoughtLevel::Low, 0.0, &HashMap::new());
        assert!(strong_score < weak_score, "working free capacity beats weak openrouter free: {strong_score} vs {weak_score}");
        let chosen = choose_flex_model(&settings, &[weak, strong_free], ThoughtLevel::Low, &HashMap::new()).expect("choice");
        assert_eq!(chosen.native_id, "swe-2-1-medium");
    }

    #[test]
    fn free_complex_task_escalates_effort_to_max_only_when_truly_free() {
        let full = &ThoughtLevel::SCALE;
        // бесплатная модель + сложная задача + низкий запрошенный уровень → Max
        assert_eq!(
            escalate_effort_for_free_complex_task(Some(ThoughtLevel::Low), ThoughtLevel::High, true, false, full),
            Some(ThoughtLevel::Max)
        );
        // то же без явно запрошенного уровня
        assert_eq!(
            escalate_effort_for_free_complex_task(None, ThoughtLevel::High, true, false, full),
            Some(ThoughtLevel::Max)
        );
        // платная/квотная модель — уровень не трогаем, reasoning жжёт ресурсы
        assert_eq!(
            escalate_effort_for_free_complex_task(Some(ThoughtLevel::Low), ThoughtLevel::High, false, false, full),
            Some(ThoughtLevel::Low)
        );
        // простая задача — эскалации нет
        assert_eq!(
            escalate_effort_for_free_complex_task(Some(ThoughtLevel::Low), ThoughtLevel::Low, true, false, full),
            Some(ThoughtLevel::Low)
        );
        // уже высокое усилие не понижается и не переписывается
        assert_eq!(
            escalate_effort_for_free_complex_task(Some(ThoughtLevel::Xhigh), ThoughtLevel::High, true, false, full),
            Some(ThoughtLevel::Xhigh)
        );
        // мышление выключено клиентом — эскалации нет вообще
        assert_eq!(
            escalate_effort_for_free_complex_task(Some(ThoughtLevel::Low), ThoughtLevel::High, true, true, full),
            Some(ThoughtLevel::Low)
        );
        // явный None — просьба не думать вовсе, а не думать слабо: не трогаем
        assert_eq!(
            escalate_effort_for_free_complex_task(Some(ThoughtLevel::None), ThoughtLevel::High, true, false, full),
            Some(ThoughtLevel::None)
        );
    }

    #[test]
    fn free_complex_task_escalation_uses_real_model_effort_ceiling() {
        // copilot.auto и free-пул OpenCode не принимают уровень размышления:
        // пустой supported_efforts означает, что эскалировать некуда.
        assert_eq!(
            escalate_effort_for_free_complex_task(Some(ThoughtLevel::Low), ThoughtLevel::High, true, false, &[]),
            Some(ThoughtLevel::Low)
        );
        // если потолок модели High, эскалация идёт в High, а не в несуществующий Max
        let capped = [ThoughtLevel::Medium, ThoughtLevel::High];
        assert_eq!(
            escalate_effort_for_free_complex_task(Some(ThoughtLevel::Low), ThoughtLevel::High, true, false, &capped),
            Some(ThoughtLevel::High)
        );
    }

    #[tokio::test]
    async fn counting_sink_commits_on_text_and_thinking_but_not_usage() {
        let (real_tx, mut real_rx) = tokio::sync::mpsc::unbounded_channel::<crate::acp_client::StreamEvent>();
        let (sink, counter, handle) = counting_sink(&Some(real_tx));
        let sink = sink.expect("wrapped sink");
        sink.send(crate::acp_client::StreamEvent::Usage { input_tokens: 5, output_tokens: 5, cache_read_tokens: 0, acu: 0.0 }).unwrap();
        sink.send(crate::acp_client::StreamEvent::Text("hi".into())).unwrap();
        drop(sink);
        handle.expect("forwarder").await.expect("drained");
        assert_eq!(counter.load(std::sync::atomic::Ordering::SeqCst), 1, "usage is not a commit, text is");
        // события прошли вживую и в порядке отправки
        assert!(matches!(real_rx.recv().await, Some(crate::acp_client::StreamEvent::Usage { .. })));
        assert!(matches!(real_rx.recv().await, Some(crate::acp_client::StreamEvent::Text(_))));
    }

    fn fake_backend(settings: &Arc<RwLock<AppSettings>>, log: &LogFn, key: &str) -> BackendInstance {
        BackendInstance::Acp(AcpBackend::new(
            AcpEndpointConfig {
                key: key.into(),
                kind: BackendKind::Devin,
                label: format!("Fake {key}"),
                executable: "ai-proxy-nonexistent-test-backend".into(),
                args: vec![],
                env_overrides: HashMap::new(),
                auth_method_ids: vec![],
                supports_close_session: false,
                close_force_meta: false,
                qualified_prefix: String::new(),
                description_prefix: String::new(),
                opencode_filter: None,
                kilo_filter: None,
                discovery_cwd: None,
                identity_profile_dir: None,
            },
            settings.clone(),
            log.clone(),
        ))
    }

    #[tokio::test]
    async fn flex_rotates_through_candidates_on_precontent_failures() {
        let settings = Arc::new(RwLock::new(AppSettings::default()));
        let logs = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let logs2 = logs.clone();
        let log: LogFn = Arc::new(move |_, _, msg| logs2.lock().unwrap().push(msg.to_string()));
        let router = BackendRouter::new(settings.clone(), log);

        // Два бэкенда с несуществующими бинарями падают до первого контента —
        // идеальные ротируемые отказы. Каталог подсовываем через кэш-механизм,
        // потому что живой прогрев у мёртвых бинарей пуст. Дисковый кэш
        // разработчика чистим — иначе его фантомные модели тоже попадут в пул.
        router.model_cache.write().await.clear();
        for key in ["bk-a", "bk-b"] {
            router.backends.write().await.push(fake_backend(&settings, &router.log, key));
            let mut entry = flex_test_model(&format!("free-model-{key}"), BackendKind::Devin, true, 262_144);
            entry.backend_key = key.into();
            entry.qualified_id = format!("free-model-{key}");
            router.model_cache.write().await.insert(key.to_string(), vec![entry]);
        }

        let result = router.run_turn(flex_request("привет"), None, None).await;
        assert!(result.is_err(), "all candidates are dead, the turn must fail");
        let collected = logs.lock().unwrap();
        let picks = collected.iter().filter(|m| m.contains("выбрана «")).count();
        assert_eq!(picks, 2, "both candidates get a real attempt: {collected:?}");
        let rotations = collected.iter().filter(|m| m.contains("попытка 2 после ротации")).count();
        assert_eq!(rotations, 1, "the second candidate is reached through rotation: {collected:?}");
        let precontent = collected.iter().filter(|m| m.contains("упал до начала ответа")).count();
        assert_eq!(precontent, 2, "every dead candidate fails before any content: {collected:?}");
    }

    #[tokio::test]
    async fn flex_rotation_respects_attempt_ceiling_with_many_dead_candidates() {
        let settings = Arc::new(RwLock::new(AppSettings::default()));
        let logs = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let logs2 = logs.clone();
        let log: LogFn = Arc::new(move |_, _, msg| logs2.lock().unwrap().push(msg.to_string()));
        let router = BackendRouter::new(settings.clone(), log);
        router.model_cache.write().await.clear();

        // Буквенные суффиксы вместо цифровых: цифры в id читались бы как
        // поколения одного семейства, и фильтр свежих поколений оставил бы
        // из шести кандидатов одного — тесту нужен полный пул.
        for i in 0..6u8 {
            let key = format!("bk-{i}");
            let suffix = (b'a' + i) as char;
            router.backends.write().await.push(fake_backend(&settings, &router.log, &key));
            let mut entry = flex_test_model(&format!("free-model-{suffix}"), BackendKind::Devin, true, 262_144);
            entry.backend_key = key.clone();
            entry.qualified_id = format!("free-model-{suffix}");
            router.model_cache.write().await.insert(key, vec![entry]);
        }

        let result = router.run_turn(flex_request("привет"), None, None).await;
        let err = result.err().expect("everything dead");
        let picks = logs.lock().unwrap().iter().filter(|m| m.contains("выбрана «")).count();
        assert_eq!(picks, 4, "rotation stops at the attempt ceiling, not at the pool size");
        assert!(err.message.contains("перебрал 4 кандидатов"), "the ceiling note reaches the client: {}", err.message);
    }

    #[test]
    fn reflected_catalog_echo_detected_by_gateway_prefix() {
        assert!(is_reflected_catalog_echo("claude-fable-acp-de--epseek-v4-flash-high"));
        assert!(is_reflected_catalog_echo("claude-fable-acp-swe-2-1-medium"));
        assert!(!is_reflected_catalog_echo("swe-2-1-medium"));
        assert!(!is_reflected_catalog_echo("deepseek-v4-flash-high"));
        assert!(!is_reflected_catalog_echo("kilo/openrouter/free"));
    }

    #[test]
    fn generation_filter_drops_old_generations_but_keeps_newest() {
        let settings = AppSettings::default();
        let pool = vec![
            flex_test_model("swe-1-6", BackendKind::Devin, true, 262_144),
            flex_test_model("swe-1-7-medium", BackendKind::Devin, true, 262_144),
            flex_test_model("swe-2-1-medium", BackendKind::Devin, true, 262_144),
            flex_test_model("gemini-3-5-flash-medium", BackendKind::Devin, false, 262_144),
            flex_test_model("gemini-3-8-flash-medium", BackendKind::Devin, false, 262_144),
            flex_test_model("adaptive", BackendKind::Devin, true, 262_144),
        ];
        let got = flex_candidates(&pool, &settings, None, ThoughtLevel::Low, None);
        let ids: Vec<&str> = got.iter().map(|m| m.native_id.as_str()).collect();
        assert!(ids.contains(&"swe-2-1-medium"), "newest generation stays: {ids:?}");
        assert!(!ids.contains(&"swe-1-6"), "swe-1.6 is an old generation: {ids:?}");
        assert!(!ids.contains(&"swe-1-7-medium"), "swe-1.7 is an old generation: {ids:?}");
        assert!(ids.contains(&"gemini-3-8-flash-medium"), "newest flash stays: {ids:?}");
        assert!(!ids.contains(&"gemini-3-5-flash-medium"), "gemini-3.5 is old: {ids:?}");
        assert!(ids.contains(&"adaptive"), "versionless entries never drop: {ids:?}");
    }

    #[test]
    fn generation_filter_treats_dotted_and_dashed_versions_as_one_family() {
        let (key_a, ver_a) = generation_key_version("gemini-3-8-flash-medium");
        let (key_b, ver_b) = generation_key_version("gemini-3.8-flash");
        assert_eq!(key_a, key_b, "dash and dot separators are the same family");
        assert_eq!(ver_a, ver_b, "same version regardless of separators");
    }

    #[test]
    fn generation_filter_ignores_param_sizes() {
        // `30b`/`a3b` — класс веса, а не поколение: без вырезания nano проигрывал
        // бы более «новой» 550b хотя это просто большая модель той же линейки.
        let (key, ver) = generation_key_version("kilo/nvidia/nemotron-3-ultra-550b-a55b:free");
        assert_eq!(ver, vec![3], "only the real generation digit remains, got {ver:?} for key {key}");
        let (_, ver_lfm) = generation_key_version("kilo/liquid/lfm-3-1.7b:free");
        assert_eq!(ver_lfm, vec![3], "1.7b is a size, not a version: {ver_lfm:?}");
    }

    #[test]
    fn generation_filter_keeps_speed_variants_as_separate_families() {
        // flash — отдельный класс: хотя swe-2-flash старше swe-2-1 по версии,
        // это другой семейный ключ, и единственный быстрый SWE не выбывает.
        let settings = AppSettings::default();
        let pool = vec![
            flex_test_model("swe-2-1-medium", BackendKind::Devin, true, 262_144),
            flex_test_model("swe-2-flash-medium", BackendKind::Devin, true, 262_144),
        ];
        let got = flex_candidates(&pool, &settings, None, ThoughtLevel::Low, None);
        assert_eq!(got.len(), 2, "flash variant is a separate family and survives");
    }

    #[test]
    fn fast_class_detection_uses_tokens_not_substrings() {
        for (id, expected) in [
            ("swe-2-flash-medium", true),
            ("gemini-3-8-flash-medium", true),
            ("nemotron-3-5-lightning-high", true),
            ("nemotron-3-nano-omni:free", true),
            ("gpt-5-4-mini-low", true),
            ("claude-haiku-5-5-medium", true),
            ("minimax-m2", false),
            ("swe-2-1-medium", false),
            ("claude-opus-5-5-medium", false),
        ] {
            let m = flex_test_model(id, BackendKind::Devin, true, 262_144);
            assert_eq!(is_fast_class_model(&m), expected, "id {id}");
        }
    }

    #[test]
    fn flex_candidates_filter_to_speed_capable_when_fast_requested() {
        let settings = AppSettings::default();
        let mut speedster = flex_test_model("swe-2-1-medium", BackendKind::Devin, true, 262_144);
        speedster.supported_speeds = vec![SpeedMode::Standard, SpeedMode::Fast];
        let pool = vec![
            speedster,
            flex_test_model("big-slow-model", BackendKind::Devin, true, 262_144),
        ];
        let got = flex_candidates(&pool, &settings, None, ThoughtLevel::Low, Some(SpeedMode::Fast));
        assert_eq!(got.len(), 1, "only the fast-capable model survives");
        assert_eq!(got[0].native_id, "swe-2-1-medium");
        // без запроса скорости фильтра нет
        let got = flex_candidates(&pool, &settings, None, ThoughtLevel::Low, None);
        assert_eq!(got.len(), 2);
        // flash-модель скоростная по классу, даже без явных fast-режимов бэкенда
        let flashy = vec![
            flex_test_model("gemini-3-8-flash-medium", BackendKind::Devin, true, 262_144),
            flex_test_model("big-slow-model", BackendKind::Devin, true, 262_144),
        ];
        let got = flex_candidates(&flashy, &settings, None, ThoughtLevel::Low, Some(SpeedMode::Fast));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].native_id, "gemini-3-8-flash-medium");
        // пустой результат фильтра не применяется: медленный ответ лучше пустого
        let slow_only = vec![flex_test_model("big-slow-model", BackendKind::Devin, true, 262_144)];
        let got = flex_candidates(&slow_only, &settings, None, ThoughtLevel::Low, Some(SpeedMode::Fast));
        assert_eq!(got.len(), 1);
    }

    #[test]
    fn low_tier_prefers_fast_free_over_slow_free_and_fast_kilo_over_slow_free() {
        let settings = AppSettings::default();
        let fast_free = flex_test_model("swe-2-flash-medium", BackendKind::Devin, true, 262_144);
        let slow_free = flex_test_model("swe-2-1-medium", BackendKind::Devin, true, 262_144);
        let kilo_fast_free = flex_test_model("kilo/nvidia/nemotron-3-nano:free", BackendKind::Custom, true, 128_000);

        let chosen = choose_flex_model(&settings, &[fast_free.clone(), slow_free.clone()], ThoughtLevel::Low, &HashMap::new()).expect("choice");
        assert_eq!(chosen.native_id, "swe-2-flash-medium", "fast free beats slow free in low tier");

        let chosen = choose_flex_model(&settings, &[kilo_fast_free.clone(), slow_free.clone()], ThoughtLevel::Low, &HashMap::new()).expect("choice");
        assert_eq!(chosen.native_id, "kilo/nvidia/nemotron-3-nano:free", "fast kilo free beats slow free for greetings");

        let chosen = choose_flex_model(&settings, &[fast_free.clone(), kilo_fast_free.clone()], ThoughtLevel::Low, &HashMap::new()).expect("choice");
        assert_eq!(chosen.native_id, "swe-2-flash-medium", "reliable fast free still beats flaky fast free");
    }

    #[test]
    fn flex_conversation_key_is_stable_across_turns() {
        fn req_with(msgs: &[&str]) -> UnifiedTurnRequest {
            UnifiedTurnRequest {
                model: Some("flex".into()),
                system: String::new(),
                messages: msgs
                    .iter()
                    .map(|t| crate::types::NormalizedMessage {
                        role: "user".into(),
                        text: t.to_string(),
                        images: vec![],
                        ..Default::default()
                    })
                    .collect(),
                requested_effort: None,
                thinking_disabled: false,
                thinking_budget: None,
                requested_speed: None,
                cwd: None,
                ..Default::default()
            }
        }
        let turn1 = flex_conversation_key(&req_with(&["привет"]));
        let turn2 = flex_conversation_key(&req_with(&["привет", "а теперь задача"]));
        let turn3 = flex_conversation_key(&req_with(&["привет", "а теперь задача", "и ещё одна"]));
        assert_eq!(turn1, turn2, "same first user message means same conversation");
        assert_eq!(turn2, turn3, "key stays stable as the conversation grows");
        let other = flex_conversation_key(&req_with(&["сделай рефакторинг"]));
        assert_ne!(turn1, other, "different opener is a different conversation");
    }

    #[test]
    fn flex_sticky_invalidates_on_tier_escalation_or_low_quota() {
        let now = std::time::Instant::now();
        let empty = HashMap::new();
        assert!(flex_sticky_still_valid(0, 0, "opencode", "big-pickle", now, &empty));
        assert!(flex_sticky_still_valid(2, 1, "antigravity", "claude-opus-4-6", now, &empty));
        assert!(
            !flex_sticky_still_valid(0, 2, "opencode", "big-pickle", now, &empty),
            "escalating from Low greeting to High task must re-score instead of sticking to greeting model"
        );

        let mut low_quota = HashMap::new();
        low_quota.insert(
            "antigravity".to_string(),
            quota_report("antigravity", 3.0, vec!["claude".into()]),
        );
        assert!(
            !flex_sticky_still_valid(2, 2, "antigravity", "claude-opus-4-6", now, &low_quota),
            "sticky entry must yield when remaining quota drops below 5%"
        );
    }
}
