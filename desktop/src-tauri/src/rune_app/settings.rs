//! Settings page: appearance, gateways, ACP engines, model overrides and network.

use ai_proxy_desktop_lib::facade::{
    DevinMode, ExternalApiFormat, IdentityMode, KiloFilterMode, OpenCodeFilterMode, ProcessModel,
    ProxyMode, ShowToolsMode, SpeedMode, SystemProxyState, ThoughtLevel,
};
use rune::tok::{radius, type_};
use rune::{El, Tx, col, el, row, text, text_input};

use crate::common::{
    Btn, badge, button, card_title, message_line, page_header, page_scroll, panel, select_menu,
    select_trigger, setting_row, toggle_row, update_panel,
};
use crate::state::{
    CLI_PROXY_PROVIDERS, State, apply_system_proxy_action, edit_external_provider_action,
    parse_model_map, refresh_system_proxy_state_action, regenerate_api_key_action,
    remove_external_provider_draft, reset_external_form, reset_settings_draft,
    restore_system_proxy_action, router_add_rule, router_cycle_rule_action, router_remove_rule,
    router_reset_rules, router_toggle_rule, save_external_form_action, save_settings_action,
    test_external_form_action, test_proxy_connection_action, toggle_external_provider_draft,
};
use crate::theme::{Paint, mask_key};

const THEMES: &[(&str, &str)] = &[("auto", "Авто"), ("light", "Светлая"), ("dark", "Тёмная")];
const LANGUAGES: &[(&str, &str)] = &[("auto", "Авто"), ("ru", "Русский"), ("en", "English")];
const ACCENTS: &[(&str, &str)] = &[
    ("copper", "Оранжевый"),
    ("emerald", "Зелёный"),
    ("cobalt", "Синий"),
    ("zinc", "Нейтральный"),
];
const DENSITIES: &[(&str, &str)] = &[("comfortable", "Обычная"), ("compact", "Компактная")];

// Visible option lists replacing the old click-to-cycle controls (audit S-3).
const DEVIN_MODE_OPTIONS: &[(&str, &str)] = &[
    ("bypass", "Без подтверждений"),
    ("accept-edits", "Принимать правки"),
    ("smart", "Умный"),
    ("ask", "Спрашивать"),
    ("plan", "План"),
];
const THOUGHT_OPTIONS: &[(&str, &str)] = &[
    ("auto", "По выбору клиента"),
    ("none", "Выкл"),
    ("minimal", "Минимальное"),
    ("low", "Низкое"),
    ("medium", "Среднее"),
    ("high", "Высокое"),
    ("xhigh", "Очень высокое"),
    ("max", "Максимум"),
];
const SPEED_OPTIONS: &[(&str, &str)] = &[
    ("default", "По умолчанию"),
    ("standard", "Стандартная"),
    ("fast", "Быстрая"),
    ("ultrafast", "Максимальная"),
];
const SHOW_TOOLS_OPTIONS: &[(&str, &str)] = &[
    ("thinking", "В блоке мыслей"),
    ("text", "В тексте ответа"),
    ("none", "Скрывать"),
];
const OPENCODE_FILTER_OPTIONS: &[(&str, &str)] = &[
    ("go-free", "Go и бесплатные"),
    ("all", "Все модели"),
    ("custom", "Свой список провайдеров"),
];
const KILO_FILTER_OPTIONS: &[(&str, &str)] = &[
    ("free", "Только бесплатные"),
    ("all", "Все модели"),
];
const PROCESS_MODEL_OPTIONS: &[(&str, &str)] = &[
    ("in-process", "in-process"),
    ("daemon", "daemon"),
];
const EXT_FORMAT_OPTIONS: &[(&str, &str)] = &[
    ("openai", "OpenAI-compatible"),
    ("anthropic", "Anthropic-compatible"),
];
const PROXY_MODE_GLOBAL_OPTIONS: &[(&str, &str)] = &[
    ("inherit", "Как глобально"),
    ("disabled", "Напрямую"),
    ("custom", "Свой прокси"),
];
const PROXY_MODE_ACCOUNT_OPTIONS: &[(&str, &str)] = &[
    ("inherit", "Как у провайдера"),
    ("disabled", "Напрямую"),
    ("custom", "Свой прокси"),
];
const IDENTITY_PROVIDER_OPTIONS: &[(&str, &str)] = &[
    ("inherit", "Подмена: выкл"),
    ("enabled", "Подмена: вкл"),
];
const IDENTITY_ACCOUNT_OPTIONS: &[(&str, &str)] = &[
    ("inherit", "Подмена: как у провайдера"),
    ("enabled", "Подмена: вкл"),
    ("disabled", "Подмена: выкл"),
];
const ROUTER_TRAFFIC_OPTIONS: &[(&str, &str)] = &[
    ("rules", "Только домены из правил"),
    ("all", "Весь трафик через прокси"),
];

fn pick_theme(s: &mut State, value: &'static str) {
    s.draft.theme = value.to_string();
}

fn pick_language(s: &mut State, value: &'static str) {
    s.draft.language = value.to_string();
}

fn pick_density(s: &mut State, value: &'static str) {
    s.draft.density = value.to_string();
}

fn pick_devin_mode(s: &mut State, value: &'static str) {
    s.draft.mode = match value {
        "bypass" => DevinMode::Bypass,
        "accept-edits" => DevinMode::AcceptEdits,
        "smart" => DevinMode::Smart,
        "ask" => DevinMode::Ask,
        _ => DevinMode::Plan,
    };
}

fn pick_thought_level(s: &mut State, value: &'static str) {
    s.draft.thought_level = match value {
        "auto" => None,
        "none" => Some(ThoughtLevel::None),
        "minimal" => Some(ThoughtLevel::Minimal),
        "low" => Some(ThoughtLevel::Low),
        "medium" => Some(ThoughtLevel::Medium),
        "high" => Some(ThoughtLevel::High),
        "xhigh" => Some(ThoughtLevel::Xhigh),
        _ => Some(ThoughtLevel::Max),
    };
}

fn pick_speed(s: &mut State, value: &'static str) {
    s.draft.speed = match value {
        "default" => None,
        "standard" => Some(SpeedMode::Standard),
        "fast" => Some(SpeedMode::Fast),
        _ => Some(SpeedMode::Ultrafast),
    };
}

fn pick_show_tools(s: &mut State, value: &'static str) {
    s.draft.show_tools = match value {
        "thinking" => ShowToolsMode::Thinking,
        "text" => ShowToolsMode::Text,
        _ => ShowToolsMode::None,
    };
}

fn pick_opencode_filter(s: &mut State, value: &'static str) {
    s.draft.opencode_filter = match value {
        "go-free" => OpenCodeFilterMode::GoFree,
        "all" => OpenCodeFilterMode::All,
        _ => OpenCodeFilterMode::Custom,
    };
}

fn pick_kilo_filter(s: &mut State, value: &'static str) {
    s.draft.kilo_filter = match value {
        "all" => KiloFilterMode::All,
        _ => KiloFilterMode::FreeOnly,
    };
}

fn pick_process_model(s: &mut State, value: &'static str) {
    s.draft.process_model = match value {
        "daemon" => ProcessModel::Daemon,
        _ => ProcessModel::InProcess,
    };
}

fn pick_router_all_traffic(s: &mut State, value: &'static str) {
    s.draft.router_proxy_all_traffic = value == "all";
}

fn pick_ext_format(s: &mut State, value: &'static str) {
    s.ext_format = if value == "anthropic" {
        ExternalApiFormat::Anthropic
    } else {
        ExternalApiFormat::Openai
    };
}

fn proxy_mode_from_value(value: &'static str) -> ProxyMode {
    match value {
        "disabled" => ProxyMode::Disabled,
        "custom" => ProxyMode::Custom,
        _ => ProxyMode::Inherit,
    }
}

fn proxy_mode_value(mode: ProxyMode) -> &'static str {
    match mode {
        ProxyMode::Inherit => "inherit",
        ProxyMode::Disabled => "disabled",
        ProxyMode::Custom => "custom",
    }
}

fn pick_ext_proxy_mode(s: &mut State, value: &'static str) {
    s.ext_proxy_mode = proxy_mode_from_value(value);
}

fn devin_mode_value(mode: DevinMode) -> &'static str {
    match mode {
        DevinMode::Bypass => "bypass",
        DevinMode::AcceptEdits => "accept-edits",
        DevinMode::Smart => "smart",
        DevinMode::Ask => "ask",
        DevinMode::Plan => "plan",
    }
}

fn thought_value(level: Option<ThoughtLevel>) -> &'static str {
    match level {
        None => "auto",
        Some(ThoughtLevel::None) => "none",
        Some(ThoughtLevel::Minimal) => "minimal",
        Some(ThoughtLevel::Low) => "low",
        Some(ThoughtLevel::Medium) => "medium",
        Some(ThoughtLevel::High) => "high",
        Some(ThoughtLevel::Xhigh) => "xhigh",
        Some(ThoughtLevel::Max) => "max",
    }
}

fn speed_value(speed: Option<SpeedMode>) -> &'static str {
    match speed {
        None => "default",
        Some(SpeedMode::Standard) => "standard",
        Some(SpeedMode::Fast) => "fast",
        Some(SpeedMode::Ultrafast) => "ultrafast",
    }
}

fn show_tools_value(mode: ShowToolsMode) -> &'static str {
    match mode {
        ShowToolsMode::Thinking => "thinking",
        ShowToolsMode::Text => "text",
        ShowToolsMode::None => "none",
    }
}

fn opencode_filter_value(mode: OpenCodeFilterMode) -> &'static str {
    match mode {
        OpenCodeFilterMode::GoFree => "go-free",
        OpenCodeFilterMode::All => "all",
        OpenCodeFilterMode::Custom => "custom",
    }
}

fn kilo_filter_value(mode: KiloFilterMode) -> &'static str {
    match mode {
        KiloFilterMode::FreeOnly => "free",
        KiloFilterMode::All => "all",
    }
}

fn process_model_value(mode: ProcessModel) -> &'static str {
    match mode {
        ProcessModel::InProcess => "in-process",
        ProcessModel::Daemon => "daemon",
    }
}

fn ext_format_value(format: ExternalApiFormat) -> &'static str {
    match format {
        ExternalApiFormat::Openai => "openai",
        ExternalApiFormat::Anthropic => "anthropic",
    }
}

fn identity_provider_value(identity: IdentityMode) -> &'static str {
    match identity {
        IdentityMode::Enabled => "enabled",
        _ => "inherit",
    }
}

fn identity_account_value(identity: IdentityMode) -> &'static str {
    match identity {
        IdentityMode::Inherit => "inherit",
        IdentityMode::Enabled => "enabled",
        IdentityMode::Disabled => "disabled",
    }
}

fn field(p: Paint, label: &str, control: El) -> El {
    let label = crate::i18n::tr(p, label).into_owned();
    col()
        .gap(5.0)
        .grow(1.0)
        .min_w(0.0)
        .child(text(label).font(type_::LABEL).color(p.muted))
        .child(control)
}

fn input_base(p: Paint, field: El) -> El {
    field
        .single_line()
        .color(p.text)
        .grow(1.0)
        .h(30.0)
        .padding(8.0)
        .radius(radius::MD)
        .fill(p.subtle)
}

fn option_label(p: Paint, options: &[(&'static str, &'static str)], current: &str) -> String {
    options
        .iter()
        .find(|(value, _)| *value == current)
        .map(|(_, title)| crate::i18n::tr(p, title).into_owned())
        .unwrap_or_else(|| current.to_string())
}

fn tr_options(p: Paint, options: &[(&'static str, &'static str)]) -> Vec<(String, String)> {
    options
        .iter()
        .map(|(value, title)| ((*value).to_string(), crate::i18n::tr(p, title).into_owned()))
        .collect()
}

fn static_picker(
    options: &'static [(&'static str, &'static str)],
    pick: fn(&mut State, &'static str),
) -> std::rc::Rc<dyn Fn(&mut State, &str)> {
    std::rc::Rc::new(move |s: &mut State, value: &str| {
        if let Some((v, _)) = options.iter().find(|(v, _)| *v == value) {
            pick(s, *v);
        }
    })
}

/// Labelled dropdown field (label above the trigger), like React `<Field><Select/></Field>`.
fn labelled_select(
    p: Paint,
    s: &State,
    id: &'static str,
    label: &str,
    width: f32,
    options: &[(&'static str, &'static str)],
    current: &str,
) -> El {
    let label_tr = crate::i18n::tr(p, label).into_owned();
    col()
        .gap(5.0)
        .grow(1.0)
        .min_w(0.0)
        .max_w(width)
        .child(
            text(label_tr.clone())
                .font(type_::LABEL)
                .color(p.muted)
                .a11y_hidden(),
        )
        .child(select_trigger(
            p,
            s,
            id,
            &label_tr,
            option_label(p, options, current),
            width,
        ))
}

/// Small action button that can look disabled (dimmed, skipped by keyboard focus).
fn disabled_small_action(
    p: Paint,
    key: String,
    label: impl Into<String>,
    style: Btn,
    disabled: bool,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    let btn = small_action(p, key, label, style, on_press);
    if disabled {
        btn.disabled(true).opacity(0.45)
    } else {
        btn
    }
}

/// Copy-to-clipboard button with a "Copied" state read from `State::copied_link`.
fn copy_button(
    p: Paint,
    key: &'static str,
    copy_label: &str,
    copied_label: &str,
    copied: bool,
    text_to_copy: String,
) -> El {
    let label = if copied {
        crate::i18n::tr(p, copied_label).into_owned()
    } else {
        crate::i18n::tr(p, copy_label).into_owned()
    };
    el()
        .key(key)
        .role("button")
        .label(label.clone())
        .checked(copied)
        .focusable(true)
        .h(30.0)
        .px(10.0)
        .center_y()
        .radius(radius::SM)
        .fill(p.subtle)
        .hover(p.hover)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            tx.copy(text_to_copy.clone());
            s.copied_link = Some(key);
        })
        .child(
            text(label)
                .font(type_::LABEL)
                .color(if copied { p.success } else { p.text })
                .a11y_hidden(),
        )
}

/// Field with an optional inline validation hint rendered under the control (audit S-12).
fn field_with_hint(p: Paint, label: &str, control: El, hint: Option<String>) -> El {
    let mut column = field(p, label, control);
    if let Some(hint) = hint {
        column = column.child(
            text(hint)
                .font(type_::LABEL)
                .color(p.danger)
                .wrap(),
        );
    }
    column
}

fn port_valid(raw: &str) -> bool {
    raw.trim()
        .parse::<u16>()
        .is_ok_and(|port| (1024..=65535).contains(&port))
}

fn port_range_hint(p: Paint, raw: &str) -> Option<String> {
    if port_valid(raw) {
        return None;
    }
    Some(if p.lang == crate::i18n::Lang::En {
        "Port: number 1024–65535".to_string()
    } else {
        "Порт: число от 1024 до 65535".to_string()
    })
}

fn int_range_hint(p: Paint, raw: &str, min: u64, max: u64, what: &str) -> Option<String> {
    let valid = raw
        .trim()
        .parse::<u64>()
        .is_ok_and(|value| (min..=max).contains(&value));
    if valid {
        return None;
    }
    Some(if p.lang == crate::i18n::Lang::En {
        format!("{what}: number {min}–{max}")
    } else {
        format!("{what}: число от {min} до {max}")
    })
}

fn normalized_providers(raw: &str) -> Vec<String> {
    raw.split(|c: char| c == ',' || c.is_whitespace())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .collect()
}

/// Whether the page has edits that are not applied yet (audit S-1).
/// Compares the draft and the text inputs against the saved settings; no extra
/// State fields are needed, so the indicator works with the current state.rs.
fn is_dirty(s: &State) -> bool {
    if serde_json::to_value(&s.draft).ok() != serde_json::to_value(&s.settings).ok() {
        return true;
    }
    let saved = &s.settings;
    let api_key = saved.api_key.clone().unwrap_or_default();
    let xai_key = saved.xai_api_key.clone().unwrap_or_default();
    let proxy_url = saved.proxy_url.clone().unwrap_or_default();
    s.host_input.text.trim() != saved.host
        || s.anthropic_port_input.text.trim() != saved.anthropic_port.to_string()
        || s.openai_port_input.text.trim() != saved.openai_port.to_string()
        || s.api_key_input.text.trim() != api_key
        || s.cwd_input.text.trim() != saved.cwd
        || s.request_timeout_min_input.text.trim()
            != (saved.request_timeout_ms / 60_000).max(1).to_string()
        || s.max_sessions_input.text.trim() != saved.max_sessions.max(1).to_string()
        || s.idle_ttl_min_input.text.trim()
            != (saved.idle_session_ttl_ms / 60_000).max(1).to_string()
        || s.xai_key_input.text.trim() != xai_key
        || s.proxy_url_input.text.trim() != proxy_url
        || s.router_port_input.text.trim() != saved.router_proxy_port.to_string()
        || normalized_providers(&s.opencode_providers_input.text) != saved.opencode_providers
        || parse_model_map(&s.model_map_input.text).0 != saved.model_map
}

/// Save handler for the page: validates port ranges (React: 1024–65535) and turns
/// model-map lines without «=» into a warning instead of a hard block (audit S-10/S-12),
/// then delegates to the shared save action.
fn save_settings_from_ui(s: &mut State) {
    for (label, raw) in [
        ("Порт Anthropic", s.anthropic_port_input.text.clone()),
        ("Порт OpenAI", s.openai_port_input.text.clone()),
        ("Порт роутер-прокси", s.router_port_input.text.clone()),
    ] {
        if !port_valid(&raw) {
            s.settings_message = Some((
                false,
                format!("{label} должен быть числом от 1024 до 65535"),
            ));
            return;
        }
    }

    let (_, invalid_lines) = parse_model_map(&s.model_map_input.text);
    if invalid_lines > 0 {
        let cleaned: Vec<&str> = s
            .model_map_input
            .text
            .lines()
            .filter(|line| {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    return false;
                }
                trimmed
                    .split_once('=')
                    .is_some_and(|(from, to)| !from.trim().is_empty() && !to.trim().is_empty())
            })
            .collect();
        s.model_map_input = rune::TextEdit::new(cleaned.join("\n"));
    }

    save_settings_action(s);
    if invalid_lines > 0 {
        if let Some((true, message)) = s.settings_message.take() {
            s.settings_message = Some((
                true,
                format!("{message} · строк без «=»: {invalid_lines} — игнорируются"),
            ));
        }
    }
}


fn small_action(
    p: Paint,
    key: String,
    label: impl Into<String>,
    style: Btn,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    let raw: String = label.into();
    let label = crate::i18n::tr(p, &raw).into_owned();
    let (fill, hover, fg) = match style {
        Btn::Primary => (p.accent, p.accent.alpha(0.90), p.accent_fg),
        Btn::Secondary => (p.subtle, p.hover, p.text),
        Btn::Danger => (p.danger_soft, p.danger.alpha(0.22), p.danger),
        Btn::Ghost => (p.subtle, p.hover, p.muted),
    };
    el()
        .key(key)
        .role("button")
        .label(label.clone())
        .focusable(true)
        .h(30.0)
        .px(10.0)
        .center_y()
        .radius(radius::SM)
        .fill(fill)
        .hover(hover)
        .on_press(on_press)
        .child(
            text(label)
                .font(type_::LABEL)
                .color(fg)
                .a11y_hidden(),
        )
}

fn pick_accent(s: &mut State, value: &'static str) {
    s.draft.accent = value.to_string();
}

fn ext_format_label(format: ExternalApiFormat) -> &'static str {
    match format {
        ExternalApiFormat::Openai => "OpenAI-compatible",
        ExternalApiFormat::Anthropic => "Anthropic-compatible",
    }
}

/// Options for the chat-title model select: «as in chat», «any free» and up to 40 free
/// catalog models. Returns the options and the current value (`none` when disabled).
fn auto_title_state(p: Paint, s: &State) -> (Vec<(String, String)>, String) {
    let mut options = vec![
        (
            "none".to_string(),
            crate::i18n::tr(p, "Не генерировать").into_owned(),
        ),
        (
            "free".to_string(),
            crate::i18n::tr(p, "Любая бесплатная").into_owned(),
        ),
    ];
    for m in s.models.iter().filter(|m| m.is_free).take(40) {
        let display = if m.display_name.trim().is_empty() {
            m.qualified_id.clone()
        } else {
            format!("{} · {}", m.display_name, m.backend_label)
        };
        options.push((m.qualified_id.clone(), display));
    }
    let current = s
        .draft
        .auto_title_model
        .clone()
        .unwrap_or_else(|| "none".to_string());
    (options, current)
}

fn auto_title_trigger(p: Paint, s: &State) -> El {
    let (options, current) = auto_title_state(p, s);
    let label = crate::i18n::tr(p, "Модель для названий чатов").into_owned();
    let current_tr = options
        .iter()
        .find(|(value, _)| *value == current)
        .map(|(_, title)| title.clone())
        .unwrap_or_else(|| current.clone());
    select_trigger(p, s, "auto-title-select", &label, current_tr, 280.0)
}

/// Root-level dropdown list for whichever Settings select is currently open.
pub(crate) fn select_overlay(p: Paint, s: &State) -> Vec<El> {
    let Some(id) = s.open_select.as_deref() else {
        return Vec::new();
    };
    enum Spec {
        Static {
            menu_key: &'static str,
            width: f32,
            options: &'static [(&'static str, &'static str)],
            current: String,
            picker: std::rc::Rc<dyn Fn(&mut State, &str)>,
        },
        TitleModel,
    }
    let static_spec = |menu_key,
                       width,
                       options: &'static [(&'static str, &'static str)],
                       current: &str,
                       picker| Spec::Static {
        menu_key,
        width,
        options,
        current: current.to_string(),
        picker,
    };
    let spec = match id {
        "theme-select" => static_spec(
            "theme-select-menu",
            170.0,
            THEMES,
            s.draft.theme.as_str(),
            static_picker(THEMES, pick_theme),
        ),
        "accent-select" => static_spec(
            "accent-select-menu",
            170.0,
            ACCENTS,
            s.draft.accent.as_str(),
            static_picker(ACCENTS, pick_accent),
        ),
        "language-select" => static_spec(
            "language-select-menu",
            170.0,
            LANGUAGES,
            s.draft.language.as_str(),
            static_picker(LANGUAGES, pick_language),
        ),
        "density-select" => static_spec(
            "density-select-menu",
            170.0,
            DENSITIES,
            s.draft.density.as_str(),
            static_picker(DENSITIES, pick_density),
        ),
        "auto-title-select" => Spec::TitleModel,
        "mode-select" => static_spec(
            "mode-select-menu",
            190.0,
            DEVIN_MODE_OPTIONS,
            devin_mode_value(s.draft.mode),
            static_picker(DEVIN_MODE_OPTIONS, pick_devin_mode),
        ),
        "thought-select" => static_spec(
            "thought-select-menu",
            190.0,
            THOUGHT_OPTIONS,
            thought_value(s.draft.thought_level),
            static_picker(THOUGHT_OPTIONS, pick_thought_level),
        ),
        "speed-select" => static_spec(
            "speed-select-menu",
            190.0,
            SPEED_OPTIONS,
            speed_value(s.draft.speed),
            static_picker(SPEED_OPTIONS, pick_speed),
        ),
        "show-tools-select" => static_spec(
            "show-tools-select-menu",
            190.0,
            SHOW_TOOLS_OPTIONS,
            show_tools_value(s.draft.show_tools),
            static_picker(SHOW_TOOLS_OPTIONS, pick_show_tools),
        ),
        "opencode-filter-select" => static_spec(
            "opencode-filter-select-menu",
            220.0,
            OPENCODE_FILTER_OPTIONS,
            opencode_filter_value(s.draft.opencode_filter),
            static_picker(OPENCODE_FILTER_OPTIONS, pick_opencode_filter),
        ),
        "kilo-filter-select" => static_spec(
            "kilo-filter-select-menu",
            190.0,
            KILO_FILTER_OPTIONS,
            kilo_filter_value(s.draft.kilo_filter),
            static_picker(KILO_FILTER_OPTIONS, pick_kilo_filter),
        ),
        "process-model-select" => static_spec(
            "process-model-select-menu",
            170.0,
            PROCESS_MODEL_OPTIONS,
            process_model_value(s.draft.process_model),
            static_picker(PROCESS_MODEL_OPTIONS, pick_process_model),
        ),
        "router-traffic-select" => static_spec(
            "router-traffic-select-menu",
            230.0,
            ROUTER_TRAFFIC_OPTIONS,
            if s.draft.router_proxy_all_traffic {
                "all"
            } else {
                "rules"
            },
            static_picker(ROUTER_TRAFFIC_OPTIONS, pick_router_all_traffic),
        ),
        "ext-format-select" => static_spec(
            "ext-format-select-menu",
            210.0,
            EXT_FORMAT_OPTIONS,
            ext_format_value(s.ext_format),
            static_picker(EXT_FORMAT_OPTIONS, pick_ext_format),
        ),
        "ext-proxy-mode-select" => static_spec(
            "ext-proxy-mode-select-menu",
            190.0,
            PROXY_MODE_GLOBAL_OPTIONS,
            proxy_mode_value(s.ext_proxy_mode),
            static_picker(PROXY_MODE_GLOBAL_OPTIONS, pick_ext_proxy_mode),
        ),
        other => {
            if let Some(provider) = other.strip_prefix("provider-proxy-mode-") {
                let provider = provider.to_string();
                let mode = s
                    .draft
                    .provider_proxies
                    .get(&provider)
                    .map(|c| c.mode)
                    .unwrap_or(ProxyMode::Inherit);
                let picker_provider = provider.clone();
                Spec::Static {
                    menu_key: "provider-proxy-mode-menu",
                    width: 190.0,
                    options: PROXY_MODE_GLOBAL_OPTIONS,
                    current: proxy_mode_value(mode).to_string(),
                    picker: std::rc::Rc::new(move |s: &mut State, value: &str| {
                        let entry = s
                            .draft
                            .provider_proxies
                            .entry(picker_provider.clone())
                            .or_default();
                        entry.mode = match value {
                            "disabled" => ProxyMode::Disabled,
                            "custom" => ProxyMode::Custom,
                            _ => ProxyMode::Inherit,
                        };
                    }),
                }
            } else if let Some(provider) = other.strip_prefix("provider-identity-") {
                let provider = provider.to_string();
                let identity = s
                    .draft
                    .provider_proxies
                    .get(&provider)
                    .map(|c| c.identity_mode)
                    .unwrap_or(IdentityMode::Inherit);
                let picker_provider = provider.clone();
                Spec::Static {
                    menu_key: "provider-identity-menu",
                    width: 190.0,
                    options: IDENTITY_PROVIDER_OPTIONS,
                    current: identity_provider_value(identity).to_string(),
                    picker: std::rc::Rc::new(move |s: &mut State, value: &str| {
                        let entry = s
                            .draft
                            .provider_proxies
                            .entry(picker_provider.clone())
                            .or_default();
                        entry.identity_mode = if value == "enabled" {
                            IdentityMode::Enabled
                        } else {
                            IdentityMode::Inherit
                        };
                    }),
                }
            } else if let Some(row_key) = other.strip_prefix("account-proxy-mode-") {
                let row_key = row_key.to_string();
                let mode = s
                    .draft
                    .provider_proxies
                    .get(&row_key)
                    .map(|c| c.mode)
                    .unwrap_or(ProxyMode::Inherit);
                let picker_key = row_key.clone();
                Spec::Static {
                    menu_key: "account-proxy-mode-menu",
                    width: 190.0,
                    options: PROXY_MODE_ACCOUNT_OPTIONS,
                    current: proxy_mode_value(mode).to_string(),
                    picker: std::rc::Rc::new(move |s: &mut State, value: &str| {
                        let entry = s
                            .draft
                            .provider_proxies
                            .entry(picker_key.clone())
                            .or_default();
                        entry.mode = match value {
                            "disabled" => ProxyMode::Disabled,
                            "custom" => ProxyMode::Custom,
                            _ => ProxyMode::Inherit,
                        };
                    }),
                }
            } else if let Some(row_key) = other.strip_prefix("account-identity-") {
                let row_key = row_key.to_string();
                let identity = s
                    .draft
                    .provider_proxies
                    .get(&row_key)
                    .map(|c| c.identity_mode)
                    .unwrap_or(IdentityMode::Inherit);
                let picker_key = row_key.clone();
                Spec::Static {
                    menu_key: "account-identity-menu",
                    width: 190.0,
                    options: IDENTITY_ACCOUNT_OPTIONS,
                    current: identity_account_value(identity).to_string(),
                    picker: std::rc::Rc::new(move |s: &mut State, value: &str| {
                        let entry = s
                            .draft
                            .provider_proxies
                            .entry(picker_key.clone())
                            .or_default();
                        entry.identity_mode = match value {
                            "enabled" => IdentityMode::Enabled,
                            "disabled" => IdentityMode::Disabled,
                            _ => IdentityMode::Inherit,
                        };
                    }),
                }
            } else {
                return Vec::new();
            }
        }
    };
    let menu = match spec {
        Spec::TitleModel => {
            let (options, current) = auto_title_state(p, s);
            select_menu(
                p,
                id,
                "auto-title-select-menu",
                300.0,
                options,
                &current,
                std::rc::Rc::new(|s: &mut State, value: &str| {
                    s.draft.auto_title_model = if value == "none" {
                        None
                    } else {
                        Some(value.to_string())
                    };
                }),
            )
        }
        Spec::Static {
            menu_key,
            width,
            options,
            current,
            picker,
        } => select_menu(
            p,
            id,
            menu_key,
            width,
            tr_options(p, options),
            &current,
            picker,
        ),
    };
    let scrim = el()
        .key("select-scrim")
        .w_full()
        .h_full()
        .anchored_backdrop(id)
        .on_press(|s: &mut State| s.open_select = None);
    vec![scrim, menu]
}

pub(crate) fn page(p: Paint, s: &State) -> El {
    let dirty = is_dirty(s);
    let save_label = if s.busy.saving {
        "Сохранение…"
    } else if dirty {
        "Сохранить и применить"
    } else {
        "Сохранить"
    };
    let mut header_actions = Vec::new();
    if dirty {
        header_actions.push(badge(
            p,
            "Есть несохранённые изменения",
            p.warning,
            p.hover,
        ));
    }
    header_actions.push(button(
        p,
        "settings-reset",
        "Сбросить",
        Btn::Ghost,
        |s| reset_settings_draft(s),
    ));
    header_actions.push(button(
        p,
        "settings-save",
        save_label,
        Btn::Primary,
        |s| save_settings_from_ui(s),
    ));
    let header = col()
        .w_full()
        .gap(6.0)
        .child(page_header(
            p,
            "Настройки",
            "Параметры HTTP-шлюзов, ACP-выполнения, внешнего вида, сети и автозапуска.",
            header_actions,
        ))
        .children(
            s.settings_message
                .as_ref()
                .map(|(ok, msg)| message_line(p, !*ok, msg)),
        );

    // --- Appearance and behavior -------------------------------------------
    let interface = panel(p)
        .child(card_title(
            p,
            "Внешний вид и поведение",
            Some("Тема, язык, плотность и автозапуск"),
        ))
        .child(setting_row(
            p,
            "theme-row",
            "Тема",
            select_trigger(
                p,
                s,
                "theme-select",
                &crate::i18n::tr(p, "Тема").into_owned(),
                option_label(p, THEMES, &s.draft.theme),
                170.0,
            ),
        ))
        .child(setting_row(
            p,
            "accent-row",
            "Акцентный цвет",
            select_trigger(
                p,
                s,
                "accent-select",
                &crate::i18n::tr(p, "Акцентный цвет").into_owned(),
                option_label(p, ACCENTS, &s.draft.accent),
                170.0,
            ),
        ))
        .child(setting_row(
            p,
            "language-row",
            "Язык приложения",
            select_trigger(
                p,
                s,
                "language-select",
                &crate::i18n::tr(p, "Язык приложения").into_owned(),
                option_label(p, LANGUAGES, &s.draft.language),
                170.0,
            ),
        ))
        .child(setting_row(
            p,
            "density-row",
            "Плотность интерфейса",
            select_trigger(
                p,
                s,
                "density-select",
                &crate::i18n::tr(p, "Плотность интерфейса").into_owned(),
                option_label(p, DENSITIES, &s.draft.density),
                170.0,
            ),
        ))
        .child(setting_row(
            p,
            "auto-title-row",
            "Модель для названий чатов",
            auto_title_trigger(p, s),
        ))
        .child(el().w_full().h(p.hair).fill(p.border).a11y_hidden())
        .child(toggle_row(
            p,
            "autostart-os",
            "Запускать AI Proxy вместе с системой",
            Some("Стартует свёрнутым в трей через корневой лаунчер — всегда открывает новую версию"),
            s.autostart_enabled,
            |s| crate::state::toggle_autostart(s),
        ))
        .child(toggle_row(
            p,
            "auto-start-proxy",
            "Запускать прокси при открытии приложения",
            Some("Локальные слушатели поднимаются сразу после старта"),
            s.draft.auto_start_proxy,
            |s| s.draft.auto_start_proxy = !s.draft.auto_start_proxy,
        ))
        .child(toggle_row(
            p,
            "minimize-to-tray",
            "Сворачивать в системный трей",
            Some("При закрытии окна приложение остаётся в трее; иначе полностью завершает работу"),
            s.draft.minimize_to_tray,
            |s| s.draft.minimize_to_tray = !s.draft.minimize_to_tray,
        ))
        .child(toggle_row(
            p,
            "show-thinking-toggle",
            "Раскрывать блок мыслей в плейграунде",
            Some("Показывать рассуждения модели по умолчанию"),
            s.draft.show_thinking_in_chat,
            |s| s.draft.show_thinking_in_chat = !s.draft.show_thinking_in_chat,
        ))
        .child(toggle_row(
            p,
            "check-updates-on-start",
            "Проверять обновления при запуске",
            Some("Один запрос к GitHub Releases при открытии приложения"),
            s.draft.check_updates_on_start,
            |s| s.draft.check_updates_on_start = !s.draft.check_updates_on_start,
        ))
        .child(toggle_row(
            p,
            "beta-toggle",
            "Получать бета-версии",
            Some("Предлагать бета-сборки вместе со стабильными версиями"),
            s.draft.receive_beta_updates,
            |s| s.draft.receive_beta_updates = !s.draft.receive_beta_updates,
        ));

    // --- HTTP gateways ------------------------------------------------------
    let host_input = input_base(
        p,
        text_input(&s.host_input, type_::BODY)
            .key("host-input")
            .label(crate::i18n::tr(p, "Хост"))
            .placeholder("127.0.0.1", p.faint),
    )
    .on_edit(|s: &mut State| &mut s.host_input);
    let anthropic_input = input_base(
        p,
        text_input(&s.anthropic_port_input, type_::BODY)
            .key("anthropic-port-input")
            .label(crate::i18n::tr(p, "Порт Anthropic"))
            .placeholder("8787", p.faint),
    )
    .on_edit(|s: &mut State| &mut s.anthropic_port_input);
    let openai_input = input_base(
        p,
        text_input(&s.openai_port_input, type_::BODY)
            .key("openai-port-input")
            .label(crate::i18n::tr(p, "Порт OpenAI"))
            .placeholder("8788", p.faint),
    )
    .on_edit(|s: &mut State| &mut s.openai_port_input);
    // S-4: the key is masked in the UI exactly like React's `type="password"`;
    // the field itself is a regular TextEdit, only the view is secure.
    let api_key_input = input_base(
        p,
        text_input(&s.api_key_input, type_::BODY)
            .key("api-key-input")
            .label(crate::i18n::tr(p, "API ключ"))
            .placeholder(crate::i18n::tr(p, "Без ключа"), p.faint)
            .secure(),
    )
    .on_edit(|s: &mut State| &mut s.api_key_input);

    let anthropic_port_hint = port_range_hint(p, &s.anthropic_port_input.text);
    let openai_port_hint = port_range_hint(p, &s.openai_port_input.text);

    let network = panel(p)
        .child(card_title(
            p,
            "HTTP-шлюзы",
            Some("Локальные адреса, которые слушает прокси после запуска"),
        ))
        .child(
            row()
                .w_full()
                .gap(10.0)
                .flex_wrap()
                .child(field(p, "Хост", host_input))
                .child(field_with_hint(
                    p,
                    "Порт Anthropic",
                    anthropic_input,
                    anthropic_port_hint,
                ))
                .child(field_with_hint(
                    p,
                    "Порт OpenAI",
                    openai_input,
                    openai_port_hint,
                ))
                .child(field(p, "API ключ", api_key_input)),
        )
        .child(
            text(crate::i18n::tr(p, "Изменения портов применяются после сохранения: запущенный прокси перезапустится автоматически."))
                .font(type_::LABEL)
                .color(p.faint)
                .wrap(),
        )
        .child(el().w_full().h(p.hair).fill(p.border).a11y_hidden())
        .child(toggle_row(
            p,
            "enable-anthropic",
            "Принимать Anthropic-совместимые запросы",
            Some("Эндпоинты /v1/messages для Claude Code и других клиентов"),
            s.draft.enable_anthropic,
            |s| s.draft.enable_anthropic = !s.draft.enable_anthropic,
        ))
        .child(toggle_row(
            p,
            "enable-openai",
            "Принимать OpenAI-совместимые запросы",
            Some("Эндпоинты /v1/chat/completions и /v1/models"),
            s.draft.enable_openai,
            |s| s.draft.enable_openai = !s.draft.enable_openai,
        ))
        .child(toggle_row(
            p,
            "gateway-aliases",
            "Алиасы Claude Desktop",
            Some("Псевдонимы моделей для Claude Desktop и Claude Code"),
            s.draft.gateway_aliases,
            |s| s.draft.gateway_aliases = !s.draft.gateway_aliases,
        ));

    // --- ACP engines and models -------------------------------------------
    let cwd_input = input_base(
        p,
        text_input(&s.cwd_input, type_::BODY)
            .key("cwd-input")
            .label(crate::i18n::tr(p, "Рабочая директория"))
            .placeholder("~/Projects", p.faint),
    )
    .on_edit(|s: &mut State| &mut s.cwd_input);
    let timeout_input = input_base(
        p,
        text_input(&s.request_timeout_min_input, type_::BODY)
            .key("timeout-input")
            .label(crate::i18n::tr(p, "Ожидание модели, мин"))
            .placeholder("15", p.faint),
    )
    .on_edit(|s: &mut State| &mut s.request_timeout_min_input);
    let max_sessions_input = input_base(
        p,
        text_input(&s.max_sessions_input, type_::BODY)
            .key("max-sessions-input")
            .label(crate::i18n::tr(p, "Сессий на агента"))
            .placeholder("12", p.faint),
    )
    .on_edit(|s: &mut State| &mut s.max_sessions_input);
    let idle_input = input_base(
        p,
        text_input(&s.idle_ttl_min_input, type_::BODY)
            .key("idle-ttl-input")
            .label(crate::i18n::tr(p, "Простой сессии, мин"))
            .placeholder("30", p.faint),
    )
    .on_edit(|s: &mut State| &mut s.idle_ttl_min_input);
    // S-4: XAI key is also masked (React `type="password"`).
    let xai_input = input_base(
        p,
        text_input(&s.xai_key_input, type_::BODY)
            .key("xai-key-input")
            .label(crate::i18n::tr(p, "Ключ XAI для Grok"))
            .placeholder(crate::i18n::tr(p, "Или cached_token"), p.faint)
            .secure(),
    )
    .on_edit(|s: &mut State| &mut s.xai_key_input);
    let opencode_providers_input = input_base(
        p,
        text_input(&s.opencode_providers_input, type_::BODY)
            .key("opencode-providers-input")
            .label(crate::i18n::tr(p, "Провайдеры OpenCode"))
            .placeholder("openai, anthropic, google", p.faint),
    )
    .on_edit(|s: &mut State| &mut s.opencode_providers_input);
    let model_map_input = text_input(&s.model_map_input, type_::BODY.mono())
        .key("model-map-input")
        .label(crate::i18n::tr(p, "Подмена id моделей"))
        .placeholder("claude-sonnet-4-5 = opencode/big-pickle", p.faint)
        .color(p.text)
        .w_full()
        .min_h(74.0)
        .max_h(170.0)
        .padding(9.0)
        .radius(radius::MD)
        .fill(p.subtle)
        .on_edit(|s: &mut State| &mut s.model_map_input);
    let (parsed_map, invalid_map) = parse_model_map(&s.model_map_input.text);

    let timeout_hint = int_range_hint(
        p,
        &s.request_timeout_min_input.text,
        1,
        120,
        "Ожидание модели",
    );
    let max_sessions_hint = int_range_hint(p, &s.max_sessions_input.text, 1, 32, "Сессий на агента");
    let idle_hint = int_range_hint(p, &s.idle_ttl_min_input.text, 1, 720, "Простой сессии");

    let acp = panel(p)
        .child(card_title(
            p,
            "Движки ACP и модели",
            Some("Таймаут считается по молчанию процесса: пока модель присылает мысли, текст или вызовы инструментов, запрос живёт."),
        ))
        .child(
            row()
                .w_full()
                .gap(10.0)
                .flex_wrap()
                .child(field(p, "Рабочая директория", cwd_input))
                .child(labelled_select(
                    p,
                    s,
                    "mode-select",
                    "Режим прав",
                    190.0,
                    DEVIN_MODE_OPTIONS,
                    devin_mode_value(s.draft.mode),
                ))
                .child(labelled_select(
                    p,
                    s,
                    "thought-select",
                    "Усилие по умолчанию",
                    190.0,
                    THOUGHT_OPTIONS,
                    thought_value(s.draft.thought_level),
                ))
                .child(labelled_select(
                    p,
                    s,
                    "speed-select",
                    "Скорость",
                    190.0,
                    SPEED_OPTIONS,
                    speed_value(s.draft.speed),
                )),
        )
        .child(
            row()
                .w_full()
                .gap(10.0)
                .flex_wrap()
                .child(field_with_hint(
                    p,
                    "Ожидание модели, мин",
                    timeout_input,
                    timeout_hint,
                ))
                .child(field_with_hint(
                    p,
                    "Сессий на агента",
                    max_sessions_input,
                    max_sessions_hint,
                ))
                .child(field_with_hint(
                    p,
                    "Простой сессии, мин",
                    idle_input,
                    idle_hint,
                )),
        )
        .child(
            row()
                .w_full()
                .gap(10.0)
                .flex_wrap()
                .child(labelled_select(
                    p,
                    s,
                    "show-tools-select",
                    "Показ инструментов",
                    190.0,
                    SHOW_TOOLS_OPTIONS,
                    show_tools_value(s.draft.show_tools),
                ))
                .child(labelled_select(
                    p,
                    s,
                    "opencode-filter-select",
                    "Фильтр OpenCode",
                    220.0,
                    OPENCODE_FILTER_OPTIONS,
                    opencode_filter_value(s.draft.opencode_filter),
                ))
                .child(labelled_select(
                    p,
                    s,
                    "kilo-filter-select",
                    "Фильтр Kilo",
                    190.0,
                    KILO_FILTER_OPTIONS,
                    kilo_filter_value(s.draft.kilo_filter),
                ))
                .child(labelled_select(
                    p,
                    s,
                    "process-model-select",
                    "Модель процесса Devin",
                    170.0,
                    PROCESS_MODEL_OPTIONS,
                    process_model_value(s.draft.process_model),
                )),
        )
        .child(
            row()
                .w_full()
                .gap(10.0)
                .flex_wrap()
                .child(field(p, "Ключ XAI для Grok", xai_input))
                .child(field(p, "Провайдеры OpenCode", opencode_providers_input)),
        )
        .child(
            text(crate::i18n::tr(p, "Провайдеры OpenCode используются, когда фильтр установлен в «Свой список провайдеров»."))
                .font(type_::LABEL)
                .color(p.faint)
                .wrap(),
        )
        .child(el().w_full().h(p.hair).fill(p.border).a11y_hidden())
        .child(toggle_row(
            p,
            "flex-toggle",
            "Показывать модель Flex",
            Some("Виртуальная модель с учётом стоимости в каталоге прокси"),
            s.draft.flex_enabled,
            |s| s.draft.flex_enabled = !s.draft.flex_enabled,
        ))
        .child(toggle_row(
            p,
            "debug-toggle",
            "Подробные debug-логи stderr и RPC",
            None,
            s.draft.debug,
            |s| s.draft.debug = !s.draft.debug,
        ))
        .child(el().w_full().h(p.hair).fill(p.border).a11y_hidden())
        .child(
            col()
                .w_full()
                .gap(4.0)
                .child(text(crate::i18n::tr(p, "Подмена id моделей")).font(type_::LABEL).color(p.muted))
                .child(
                    text(crate::i18n::tr(p, "Формат строки: «запрошенный-id = реальный-id». Например: claude-sonnet-4-5 = opencode/big-pickle — все запросы Sonnet уйдут в выбранную модель."))
                        .font(type_::LABEL)
                        .color(p.faint)
                        .wrap(),
                )
                .child(model_map_input)
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .justify_between()
                        .center_y()
                        .child(
                            text(if p.lang == crate::i18n::Lang::En {
                                format!("Active rules: {}", parsed_map.len())
                            } else {
                                format!("Активных правил: {}", parsed_map.len())
                            })
                            .font(type_::LABEL)
                            .color(p.faint),
                        )
                        .children((invalid_map > 0).then(|| {
                            text(if p.lang == crate::i18n::Lang::En {
                                format!("Lines without «=»: {invalid_map} — ignored")
                            } else {
                                format!("Строк без «=»: {invalid_map} — игнорируются")
                            })
                            .font(type_::LABEL)
                            .color(p.warning)
                        })),
                ),
        );

    // --- Network and proxy --------------------------------------------------
    let proxy_url_input = input_base(
        p,
        text_input(&s.proxy_url_input, type_::BODY)
            .key("proxy-url-input")
            .label(crate::i18n::tr(p, "Внешний upstream-прокси"))
            .placeholder(crate::i18n::tr(p, "http://user:pass@host:8080 или socks5://127.0.0.1:1080"), p.faint),
    )
    .on_edit(|s: &mut State| &mut s.proxy_url_input);
    let router_port_input = input_base(
        p,
        text_input(&s.router_port_input, type_::BODY)
            .key("router-port-input")
            .label(crate::i18n::tr(p, "Порт роутер-прокси"))
            .placeholder("53131", p.faint),
    )
    .on_edit(|s: &mut State| &mut s.router_port_input);
    let router_new_input = input_base(
        p,
        text_input(&s.router_new_rule_input, type_::BODY)
            .key("router-new-rule")
            .label(crate::i18n::tr(p, "Новое правило"))
            .placeholder(crate::i18n::tr(p, "*.example.com — добавить домен"), p.faint),
    )
    .on_edit(|s: &mut State| &mut s.router_new_rule_input);

    let mut router_rules_col = col().w_full().gap(6.0);
    for (i, rule) in s.draft.router_rules.iter().enumerate() {
        let rule_pattern = s
            .router_rule_inputs
            .get(i)
            .map(|e| e.text.clone())
            .unwrap_or_else(|| rule.pattern.clone());
        let pattern_input = if let Some(edit) = s.router_rule_inputs.get(i) {
            input_base(
                p,
                text_input(edit, type_::BODY)
                    .key(format!("router-rule-pattern-{i}"))
                    .label(crate::i18n::tr(p, "Шаблон правила"))
                    .placeholder("*.example.com", p.faint),
            )
            .on_edit(move |s: &mut State| &mut s.router_rule_inputs[i])
        } else {
            el()
        };
        let en = p.lang == crate::i18n::Lang::En;
        let rule_toggle_label = if en {
            format!("Enable rule {rule_pattern}")
        } else {
            format!("Включить правило {rule_pattern}")
        };
        router_rules_col = router_rules_col.child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .flex_wrap()
                .child(
                    el()
                        .key(format!("router-rule-toggle-{i}"))
                        .role("switch")
                        .label(rule_toggle_label)
                        .checked(rule.enabled)
                        .focusable(true)
                        .size(38.0, 22.0)
                        .on_press(move |s: &mut State| router_toggle_rule(s, i))
                        .child(crate::common::toggle(p, rule.enabled).a11y_hidden()),
                )
                .child(pattern_input)
                .child(small_action(
                    p,
                    format!("router-rule-action-{i}"),
                    match rule.action {
                        ai_proxy_desktop_lib::facade::RouteAction::Proxy => "Через прокси",
                        ai_proxy_desktop_lib::facade::RouteAction::Direct => "Напрямую",
                    },
                    Btn::Secondary,
                    move |s| router_cycle_rule_action(s, i),
                ))
                .child(small_action(
                    p,
                    format!("router-rule-remove-{i}"),
                    "Удалить",
                    Btn::Danger,
                    move |s| router_remove_rule(s, i),
                )),
        );
    }

    // S-8: mirrors SystemProxyPanel (ExternalProvidersPanel.tsx:788-889).
    let sysproxy_section = {
        let state = s.system_proxy_state.clone();
        let supported = state.as_ref().is_none_or(|st| st.supported);
        if !supported {
            col().w_full().gap(8.0).child(
                text(crate::i18n::tr(p, "Системный прокси доступен только в Windows."))
                    .font(type_::LABEL)
                    .color(p.muted)
                    .wrap(),
            )
        } else {
            let applied_by_us = state.as_ref().is_some_and(|st| st.applied_by_us);
            let proxy_empty = s.proxy_url_input.text.trim().is_empty();
            let mut actions = row()
                .gap(6.0)
                .center_y()
                .flex_wrap()
                .child(small_action(
                    p,
                    "sysproxy-refresh".to_string(),
                    "Проверить",
                    Btn::Ghost,
                    |s| refresh_system_proxy_state_action(s),
                ));
            if applied_by_us {
                actions = actions.child(small_action(
                    p,
                    "sysproxy-restore".to_string(),
                    "Вернуть как было",
                    Btn::Secondary,
                    |s| restore_system_proxy_action(s),
                ));
            } else {
                actions = actions.child(disabled_small_action(
                    p,
                    "sysproxy-apply".to_string(),
                    "Включить для системы",
                    Btn::Secondary,
                    proxy_empty,
                    |s| apply_system_proxy_action(s),
                ));
            }
            let mut info = col()
                .gap(2.0)
                .grow(1.0)
                .min_w(0.0)
                .child(
                    text(crate::i18n::tr(p, "Системный прокси Windows"))
                        .font(type_::BODY)
                        .color(p.text),
                )
                .child(
                    text(system_proxy_summary(p, state.as_ref()))
                        .font(type_::LABEL)
                        .color(p.muted)
                        .wrap(),
                );
            if !applied_by_us && proxy_empty {
                info = info.child(
                    text(crate::i18n::tr(p, "Сначала укажите глобальный прокси выше"))
                        .font(type_::LABEL)
                        .color(p.warning)
                        .wrap(),
                );
            }
            col()
                .w_full()
                .gap(8.0)
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .justify_between()
                        .flex_wrap()
                        .child(info)
                        .child(actions),
                )
                .child(
                    text(crate::i18n::tr(p, "Два канала сразу: системный прокси Windows для GUI-приложений и переменные окружения пользователя для CLI-инструментов (Node, Python, Go). Переменные подхватываются только новыми процессами — перезапустите терминалы и приложения. При выходе из AI-Proxy исходные настройки возвращаются."))
                        .font(type_::LABEL)
                        .color(p.faint)
                        .wrap(),
                )
        }
    };

    // S-5: app proxying recipes (AppProxyPanel.tsx) — six apps with an API/all-traffic
    // toggle and copy-ready env vars/flags.
    let app_proxy_section = app_proxy_panel(p, s);

    let proxy_test_message = s
        .proxy_test_message
        .as_ref()
        .map(|(ok, msg)| message_line(p, !*ok, msg).key("proxy-test-message"));

    let router_port_hint = port_range_hint(p, &s.router_port_input.text);
    // S-6: address of the local router proxy and its copy button. `Status` (running/error)
    // is not part of State yet — see the handoff list for the `router_proxy_status` field.
    let router_port_shown = s
        .router_port_input
        .text
        .trim()
        .parse::<u16>()
        .unwrap_or(s.draft.router_proxy_port);
    let router_address = format!("127.0.0.1:{router_port_shown}");
    let router_address_row = s.draft.router_proxy_enabled.then(|| {
        let copied = s.copied_link == Some("router-copy-address");
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .flex_wrap()
            .child(
                el()
                    .size(6.0, 6.0)
                    .radius(3.0)
                    .fill(p.border_strong)
                    .a11y_hidden(),
            )
            .child(
                text(router_address.clone())
                    .font(type_::BODY.mono())
                    .color(p.text),
            )
            .child(copy_button(
                p,
                "router-copy-address",
                "Скопировать адрес прокси",
                "Скопировано",
                copied,
                router_address.clone(),
            ))
            .child(
                text(crate::i18n::tr(p, "Этот адрес можно указать вручную в любом приложении вместо системного прокси."))
                    .font(type_::LABEL)
                    .color(p.faint)
                    .wrap(),
            )
    });

    let network_panel = panel(p)
        .child(card_title(
            p,
            "Сеть и прокси",
            Some("Свой прокси для запросов AI-Proxy к провайдерам и обхода блокировок; системный прокси Windows охватывает любые программы."),
        ))
        .child(field(p, "Внешний upstream-прокси", proxy_url_input))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(button(
                    p,
                    "proxy-test",
                    "Проверить прокси",
                    Btn::Secondary,
                    |s| test_proxy_connection_action(s),
                ))
                .children(proxy_test_message),
        )
        .child(el().w_full().h(p.hair).fill(p.border).a11y_hidden())
        .child(toggle_row(
            p,
            "router-proxy-enabled",
            "Включить локальный роутер-прокси",
            Some("Локальный HTTP-форвардер для приложений: правила определяют, что идёт через upstream"),
            s.draft.router_proxy_enabled,
            |s| s.draft.router_proxy_enabled = !s.draft.router_proxy_enabled,
        ))
        .child(
            row()
                .w_full()
                .gap(10.0)
                .flex_wrap()
                .child(field_with_hint(
                    p,
                    "Порт роутер-прокси",
                    router_port_input,
                    router_port_hint,
                ))
                .child(labelled_select(
                    p,
                    s,
                    "router-traffic-select",
                    "Что проксировать",
                    230.0,
                    ROUTER_TRAFFIC_OPTIONS,
                    if s.draft.router_proxy_all_traffic {
                        "all"
                    } else {
                        "rules"
                    },
                )),
        )
        .children(router_address_row)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .justify_between()
                .flex_wrap()
                .child(
                    text(if p.lang == crate::i18n::Lang::En {
                        format!("Router proxy rules · enabled {}", s.draft.router_rules.iter().filter(|r| r.enabled).count())
                    } else {
                        format!(
                            "Правила роутер-прокси · включено {}",
                            s.draft.router_rules.iter().filter(|r| r.enabled).count()
                        )
                    })
                    .font(type_::LABEL)
                    .color(p.muted),
                )
                .child(small_action(
                    p,
                    "router-reset-rules".to_string(),
                    "Сбросить к пресетам",
                    Btn::Ghost,
                    |s| router_reset_rules(s),
                )),
        )
        .child(router_rules_col)
        .child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(router_new_input)
                .child(button(p, "router-add-rule", "Добавить", Btn::Secondary, |s| {
                    router_add_rule(s)
                })),
        )
        .children((s.draft.proxy_url.as_deref().map(str::trim).unwrap_or("").is_empty()
            && s.draft.router_proxy_enabled)
            .then(|| {
                message_line(
                    p,
                    true,
                    "Укажите свой HTTP-прокси выше — без него домены из списка не будут открываться.",
                )
            }))
        .child(
            text(crate::i18n::tr(p, "TLS не расшифровывается и сертификаты не устанавливаются: подменяется только маршрут и внешний IP — именно он проверяется региональной блокировкой. Заголовки и machine-id внутри зашифрованного туннеля нечитаемы в принципе, и для снятия блокировки это не нужно."))
                .font(type_::LABEL)
                .color(p.faint)
                .wrap(),
        )
        .child(el().w_full().h(p.hair).fill(p.border).a11y_hidden())
        .child(sysproxy_section)
        .child(el().w_full().h(p.hair).fill(p.border).a11y_hidden())
        .child(app_proxy_section)
        .child(el().w_full().h(p.hair).fill(p.border).a11y_hidden())
        .child(
            col()
                .w_full()
                .gap(4.0)
                .child(
                    text(crate::i18n::tr(p, "Переопределения по провайдерам и аккаунтам"))
                        .font(type_::LABEL)
                        .color(p.muted),
                )
                .child(
                    text(crate::i18n::tr(p, "Цепочка: аккаунт → провайдер → глобальный прокси → напрямую. Подмена идентификаторов задаёт каждому профилю аккаунта собственный стабильный machine-id и маскирует отпечаток запросов самого AI-Proxy к провайдеру; содержимое зашифрованного трафика самих CLI она изменить не может, но для этого и не нужны патчи — всё работает на сетевом уровне и уровне профилей."))
                        .font(type_::LABEL)
                        .color(p.faint)
                        .wrap(),
                ),
        )
        .child(provider_proxy_rows(p, s));

    // --- External providers -------------------------------------------------
    let external = external_providers_panel(p, s);

    // --- API key ------------------------------------------------------------
    let key_label = if s.busy.regenerating_key {
        "Генерация…"
    } else if s.confirm_regenerate_key {
        "Нажмите ещё раз"
    } else {
        "Перегенерировать"
    };
    let key_hint = if s.confirm_regenerate_key {
        crate::i18n::tr(p, "Старый ключ перестанет работать сразу после следующего нажатия.")
            .into_owned()
    } else {
        crate::i18n::tr(p, "Старый ключ перестанет работать сразу после генерации нового.")
            .into_owned()
    };
    let security = panel(p)
        .child(card_title(
            p,
            "Доступ к API",
            Some("Ключ проверяется локальным прокси при каждом запросе клиентов"),
        ))
        .child(
            row()
                .w_full()
                .gap(12.0)
                .center_y()
                .justify_between()
                .flex_wrap()
                .child(
                    col()
                        .gap(3.0)
                        .grow(1.0)
                        .min_w(0.0)
                        .child(
                            text(mask_key(s.settings.api_key.as_deref()))
                                .font(type_::BODY.mono())
                                .color(p.text),
                        )
                        .child(
                            text(key_hint)
                                .font(type_::LABEL)
                                .color(if s.confirm_regenerate_key {
                                    p.danger
                                } else {
                                    p.faint
                                })
                                .wrap(),
                        ),
                )
                .child(button(
                    p,
                    "regenerate-key",
                    key_label,
                    Btn::Danger,
                    |s| {
                        if s.confirm_regenerate_key {
                            regenerate_api_key_action(s);
                        } else {
                            s.confirm_regenerate_key = true;
                        }
                    },
                )),
        );

    let footer = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text(format!("AI Proxy v{}", crate::state::APP_VERSION))
                .font(type_::LABEL)
                .color(p.faint),
        )
        .child(el().grow(1.0))
        .child(
            text(crate::i18n::tr(p, "Настройки хранятся в общей базе desktop-приложения"))
                .font(type_::LABEL)
                .color(p.faint),
        );

    page_scroll(p)
        .child(header)
        .child(interface)
        .child(update_panel(p, s))
        .child(network)
        .child(network_panel)
        .child(external)
        .child(acp)
        .child(security)
        .child(footer)
}

fn system_proxy_summary(p: Paint, state: Option<&SystemProxyState>) -> String {
    let en = p.lang == crate::i18n::Lang::En;
    let Some(st) = state else {
        return if en {
            "State not loaded — press Check.".to_string()
        } else {
            "Состояние не загружено — нажмите «Проверить».".to_string()
        };
    };
    if !st.supported {
        return if en {
            "Available on Windows only.".to_string()
        } else {
            "Доступно только в Windows.".to_string()
        };
    }
    if st.enabled {
        let server = st
            .server
            .clone()
            .unwrap_or_else(|| "—".to_string());
        if st.applied_by_us {
            if en {
                format!("Enabled by AI Proxy: {server}")
            } else {
                format!("Включён AI Proxy: {server}")
            }
        } else if en {
            format!("Already enabled by another program: {server}")
        } else {
            format!("Уже включён другой программой: {server}")
        }
    } else if en {
        "Disabled".to_string()
    } else {
        "Выключен".to_string()
    }
}

fn provider_proxy_rows(p: Paint, s: &State) -> El {
    let mut rows = col().w_full().gap(8.0);
    for (key, label, brand) in CLI_PROXY_PROVIDERS {
        let current = s.draft.provider_proxies.get(*key);
        let mode = current.map(|c| c.mode).unwrap_or(ProxyMode::Inherit);
        let identity = current.map(|c| c.identity_mode).unwrap_or(IdentityMode::Inherit);
        let mut row_el = row()
            .w_full()
            .gap(8.0)
            .center_y()
            .flex_wrap()
            .child(
                row()
                    .gap(6.0)
                    .center_y()
                    .w(140.0)
                    .child(crate::icons::brand_badge(p, &[brand, key, label], 15.0))
                    .child(
                        text((*label).to_string())
                            .font(type_::LABEL)
                            .color(p.text)
                            .truncate(),
                    ),
            )
            .child(select_trigger(
                p,
                s,
                &format!("provider-proxy-mode-{key}"),
                label,
                option_label(p, PROXY_MODE_GLOBAL_OPTIONS, proxy_mode_value(mode)),
                190.0,
            ));
        if mode == ProxyMode::Custom {
            if let Some(input) = s.provider_proxy_inputs.get(*key) {
                let input_key = (*key).to_string();
                let label_tr = crate::i18n::tr(p, &format!("Прокси для {label}")).into_owned();
                let custom_input = input_base(
                    p,
                    text_input(input, type_::BODY)
                        .key(format!("provider-proxy-url-{key}"))
                        .label(label_tr)
                        .placeholder("http://host:8080", p.faint),
                )
                .on_edit(move |s: &mut State| {
                    s.provider_proxy_inputs.get_mut(&input_key).unwrap()
                });
                row_el = row_el.child(custom_input);
            }
        }
        row_el = row_el.child(select_trigger(
            p,
            s,
            &format!("provider-identity-{key}"),
            &crate::i18n::tr(p, "Подмена личности").into_owned(),
            option_label(p, IDENTITY_PROVIDER_OPTIONS, identity_provider_value(identity)),
            190.0,
        ));
        rows = rows.child(row_el);

        // S-14: read accounts from the draft (not the saved settings) and skip disabled ones,
        // matching React SettingsView.tsx:93-111,769.
        let account_rows: Vec<(String, String)> = {
            let generic = s
                .draft
                .provider_accounts
                .get(*key)
                .map(|list| {
                    list.iter()
                        .filter(|a| a.enabled)
                        .map(|a| {
                            (
                                format!("{key}:{}", a.id),
                                a.email.clone().unwrap_or_else(|| a.label.clone()),
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if *key != "antigravity" {
                generic
            } else {
                let mut all = generic;
                for a in s.draft.antigravity_accounts.iter().filter(|a| a.enabled) {
                    let row_key = format!("antigravity:{}", a.id);
                    if !all.iter().any(|(k, _)| *k == row_key) {
                        all.push((
                            row_key,
                            a.email.clone().unwrap_or_else(|| a.label.clone()),
                        ));
                    }
                }
                all
            }
        };
        for (row_key, row_label) in account_rows {
            let current = s.draft.provider_proxies.get(&row_key);
            let mode = current.map(|c| c.mode).unwrap_or(ProxyMode::Inherit);
            let identity = current.map(|c| c.identity_mode).unwrap_or(IdentityMode::Inherit);
            let mut acc_row = row()
                .w_full()
                .pl(18.0)
                .gap(8.0)
                .center_y()
                .flex_wrap()
                .child(
                    text(crate::theme::truncate_chars(&row_label, 26))
                        .w(140.0)
                        .font(type_::LABEL)
                        .color(p.muted),
                )
                .child(select_trigger(
                    p,
                    s,
                    &format!("account-proxy-mode-{row_key}"),
                    &crate::i18n::tr(p, "Прокси аккаунта").into_owned(),
                    option_label(p, PROXY_MODE_ACCOUNT_OPTIONS, proxy_mode_value(mode)),
                    190.0,
                ));
            if mode == ProxyMode::Custom {
                if let Some(input) = s.provider_proxy_inputs.get(&row_key) {
                    let input_key = row_key.clone();
                    let label_tr =
                        crate::i18n::tr(p, &format!("Прокси для {row_label}")).into_owned();
                    let custom_input = input_base(
                        p,
                        text_input(input, type_::BODY)
                            .key(format!("account-proxy-url-{row_key}"))
                            .label(label_tr)
                            .placeholder("http://host:8080", p.faint),
                    )
                    .on_edit(move |s: &mut State| {
                        s.provider_proxy_inputs.get_mut(&input_key).unwrap()
                    });
                    acc_row = acc_row.child(custom_input);
                }
            }
            acc_row = acc_row.child(select_trigger(
                p,
                s,
                &format!("account-identity-{row_key}"),
                &crate::i18n::tr(p, "Подмена личности").into_owned(),
                option_label(p, IDENTITY_ACCOUNT_OPTIONS, identity_account_value(identity)),
                190.0,
            ));
            rows = rows.child(acc_row);
        }
    }
    rows
}

/// S-5: «Проксирование приложений» — static recipes ported from AppProxyPanel.tsx.
/// Per-app «all traffic» toggles are ephemeral view state kept in a process-wide Mutex
/// (no State field is available yet); see handoff list for moving it into State.
static APP_TRAFFIC_MODE: std::sync::Mutex<[bool; 6]> = std::sync::Mutex::new([false; 6]);

struct AppRecipe {
    id: &'static str,
    name: &'static str,
    brand: &'static str,
    api_lines: bool,
    note: &'static str,
    copy_key: &'static str,
}

const APP_RECIPES: &[AppRecipe] = &[
    AppRecipe {
        id: "claude-code",
        name: "Claude Code",
        brand: "claude",
        api_lines: true,
        note: "Переменные окружения перед запуском CLI",
        copy_key: "app-proxy-copy-claude-code",
    },
    AppRecipe {
        id: "codex",
        name: "Codex CLI",
        brand: "openai",
        api_lines: true,
        note: "Переменные окружения перед запуском CLI",
        copy_key: "app-proxy-copy-codex",
    },
    AppRecipe {
        id: "antigravity",
        name: "Antigravity IDE",
        brand: "antigravity",
        api_lines: false,
        note: "Флаг запуска ярлыка или системный прокси Windows",
        copy_key: "app-proxy-copy-antigravity",
    },
    AppRecipe {
        id: "cursor",
        name: "Cursor",
        brand: "cursor",
        api_lines: false,
        note: "Флаг запуска ярлыка или системный прокси Windows",
        copy_key: "app-proxy-copy-cursor",
    },
    AppRecipe {
        id: "vscode",
        name: "VS Code",
        brand: "vscode",
        api_lines: false,
        note: "Настройка http.proxy в settings.json или системный прокси",
        copy_key: "app-proxy-copy-vscode",
    },
    AppRecipe {
        id: "windsurf",
        name: "Windsurf",
        brand: "windsurf",
        api_lines: false,
        note: "Флаг запуска ярлыка или системный прокси Windows",
        copy_key: "app-proxy-copy-windsurf",
    },
];

fn app_proxy_lines(app: &AppRecipe, host: &str, anthropic_port: u16, openai_port: u16, router_port: u16, via_traffic: bool) -> Vec<String> {
    if !via_traffic && app.api_lines {
        return match app.id {
            "claude-code" => vec![format!("ANTHROPIC_BASE_URL=http://{host}:{anthropic_port}")],
            "codex" => vec![format!("OPENAI_BASE_URL=http://{host}:{openai_port}/v1")],
            _ => Vec::new(),
        };
    }
    match app.id {
        "vscode" => vec![format!("\"http.proxy\": \"http://{host}:{router_port}\"")],
        _ => vec![
            format!("HTTPS_PROXY=http://{host}:{router_port}"),
            format!("HTTP_PROXY=http://{host}:{router_port}"),
        ],
    }
}

fn app_proxy_panel(p: Paint, s: &State) -> El {
    let en = p.lang == crate::i18n::Lang::En;
    let host_owned = s.draft.host.clone();
    let host_raw = s.host_input.text.trim();
    let host = if host_raw.is_empty() {
        host_owned.as_str()
    } else {
        host_raw
    };
    let anthropic_port = s
        .anthropic_port_input
        .text
        .trim()
        .parse::<u16>()
        .unwrap_or(s.draft.anthropic_port);
    let openai_port = s
        .openai_port_input
        .text
        .trim()
        .parse::<u16>()
        .unwrap_or(s.draft.openai_port);
    let router_port = s
        .router_port_input
        .text
        .trim()
        .parse::<u16>()
        .unwrap_or(s.draft.router_proxy_port);
    let router_enabled = s.draft.router_proxy_enabled;
    let traffic_modes = *APP_TRAFFIC_MODE
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    let intro = if en {
        format!(
            "Or pick an app and press Copy to get ready-made environment variables or a launch flag. \
The toggle switches the mode: «API only» — the app talks to models through the AI-Proxy gateway; \
«All traffic» — the whole app goes through the proxy router (port {router_port}). IDEs only support the second mode."
        )
    } else {
        format!(
            "Либо выберите приложение и нажмите «Скопировать» — получите готовые переменные окружения или флаг. \
Тумблер переключает режим: «Только API» — приложение ходит к моделям через шлюз AI-Proxy; \
«Весь трафик» — приложение целиком идёт через прокси-маршрутизатор (порт {router_port}). Для IDE доступен только второй режим."
        )
    };

    let mut list = col()
        .w_full()
        .gap(0.0)
        .radius(radius::MD)
        .fill(p.subtle);
    for (idx, app) in APP_RECIPES.iter().enumerate() {
        let via_traffic = !app.api_lines || traffic_modes[idx];
        let lines = app_proxy_lines(app, host, anthropic_port, openai_port, router_port, via_traffic);
        let text_to_copy = lines.join("\n");
        let copied = s.copied_link == Some(app.copy_key);
        let mode_caption = if via_traffic {
            crate::i18n::tr(p, "Весь трафик").into_owned()
        } else {
            crate::i18n::tr(p, "Только API").into_owned()
        };
        let switch_label = if en {
            format!("All traffic for {}", app.name)
        } else {
            format!("Весь трафик для {}", app.name)
        };
        let mut right = row().gap(6.0).center_y().flex_wrap();
        if app.api_lines {
            right = right.child(
                el()
                    .key(format!("app-proxy-traffic-{}", app.id))
                    .role("switch")
                    .label(switch_label)
                    .checked(via_traffic)
                    .focusable(true)
                    .size(38.0, 22.0)
                    .on_press(move |_s: &mut State, tx: &mut Tx| {
                        {
                            let mut modes = APP_TRAFFIC_MODE
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            modes[idx] = !modes[idx];
                        }
                        tx.instant();
                    })
                    .child(crate::common::toggle(p, via_traffic).a11y_hidden()),
            );
        }
        right = right.child(
            badge(
                p,
                mode_caption,
                if via_traffic { p.muted } else { p.accent },
                if via_traffic { p.hover } else { p.accent_soft },
            ),
        );
        right = right.child(copy_button(
            p,
            app.copy_key,
            "Скопировать",
            "Готово",
            copied,
            text_to_copy,
        ));
        let mut row_el = row()
            .key(format!("app-proxy-row-{}", app.id))
            .w_full()
            .gap(8.0)
            .center_y()
            .justify_between()
            .flex_wrap()
            .px(10.0)
            .py(7.0)
            .child(
                row()
                    .gap(6.0)
                    .center_y()
                    .w(160.0)
                    .child(crate::icons::brand_badge(p, &[app.brand, app.id, app.name], 15.0))
                    .child(
                        text(app.name.to_string())
                            .font(type_::LABEL)
                            .color(p.text)
                            .truncate(),
                    ),
            )
            .child(
                text(crate::i18n::tr(p, app.note))
                    .font(type_::LABEL)
                    .color(p.faint)
                    .grow(1.0)
                    .min_w(0.0)
                    .wrap(),
            )
            .child(right);
        if via_traffic && !router_enabled {
            row_el = row_el.child(
                text(crate::i18n::tr(p, "Сначала включите прокси для обхода блокировок выше"))
                    .font(type_::LABEL)
                    .color(p.warning)
                    .wrap(),
            );
        }
        if idx > 0 {
            list = list.child(el().w_full().h(p.hair).fill(p.border).a11y_hidden());
        }
        list = list.child(row_el);
    }

    col()
        .key("app-proxy-panel")
        .w_full()
        .gap(8.0)
        .child(
            text(crate::i18n::tr(p, "Проксирование приложений"))
                .font(type_::LABEL)
                .color(p.muted),
        )
        .child(
            text(crate::i18n::tr(p, "Проще всего: укажите «Свой HTTP-прокси» и включите «Системный прокси Windows» выше — тогда обход заработает во всех приложениях сразу, без ручной настройки."))
                .font(type_::LABEL)
                .color(p.faint)
                .wrap(),
        )
        .child(
            text(intro)
                .font(type_::LABEL)
                .color(p.faint)
                .wrap(),
        )
        .child(list)
}

fn external_providers_panel(p: Paint, s: &State) -> El {
    let mut list = col().w_full().gap(6.0);
    if s.draft.external_providers.is_empty() {
        list = list.child(
            text(crate::i18n::tr(p, "Провайдеры не подключены. Добавьте первый — например, OpenRouter или локальный LM Studio."))
                .font(type_::LABEL)
                .color(p.faint)
                .wrap(),
        );
    } else {
        for cfg in &s.draft.external_providers {
            let toggle_id = cfg.id.clone();
            let edit_id = cfg.id.clone();
            let remove_id = cfg.id.clone();
            let switch_label = if p.lang == crate::i18n::Lang::En {
                format!("Enable provider {}", cfg.display_name)
            } else {
                format!("Включить провайдера {}", cfg.display_name)
            };
            let switch = el()
                .key(format!("ext-toggle-{}", cfg.id))
                .role("switch")
                .label(switch_label)
                .checked(cfg.enabled)
                .focusable(true)
                .size(38.0, 22.0)
                .on_press(move |s: &mut State| toggle_external_provider_draft(s, toggle_id.clone()))
                .child(crate::common::toggle(p, cfg.enabled).a11y_hidden());
            list = list.child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .justify_between()
                    .flex_wrap()
                    .px(10.0)
                    .py(8.0)
                    .radius(radius::MD)
                    .fill(p.subtle)
                    .child(
                        col()
                            .gap(2.0)
                            .grow(1.0)
                            .min_w(0.0)
                            .child(
                                row()
                                    .gap(6.0)
                                    .center_y()
                                    .flex_wrap()
                                    .child(
                                        text(cfg.display_name.clone())
                                            .font(type_::LABEL)
                                            .color(p.text),
                                    )
                                    .child(badge(
                                        p,
                                        ext_format_label(cfg.api_format).to_string(),
                                        p.muted,
                                        p.hover,
                                    )),
                            )
                            .child(
                                text(crate::theme::truncate_chars(&cfg.base_url, 70))
                                    .font(type_::MONO_CAPTION)
                                    .color(p.faint)
                                    .wrap(),
                            ),
                    )
                    .child(
                        row()
                            .gap(4.0)
                            .center_y()
                            .flex_wrap()
                            .child(switch)
                            .child(small_action(
                                p,
                                format!("ext-edit-{}", cfg.id),
                                "Изменить",
                                Btn::Secondary,
                                move |s| edit_external_provider_action(s, edit_id.clone()),
                            ))
                            .child(small_action(
                                p,
                                format!("ext-remove-{}", cfg.id),
                                "Удалить",
                                Btn::Danger,
                                move |s| remove_external_provider_draft(s, remove_id.clone()),
                            )),
                    ),
            );
        }
    }

    let ext_name = input_base(
        p,
        text_input(&s.ext_name_input, type_::BODY)
            .key("ext-name-input")
            .label(crate::i18n::tr(p, "Название провайдера"))
            .placeholder("OpenRouter", p.faint),
    )
    .on_edit(|s: &mut State| &mut s.ext_name_input);
    let ext_base = input_base(
        p,
        text_input(&s.ext_base_url_input, type_::BODY)
            .key("ext-base-input")
            .label(crate::i18n::tr(p, "Base URL провайдера"))
            .placeholder("https://openrouter.ai/api/v1", p.faint),
    )
    .on_edit(|s: &mut State| &mut s.ext_base_url_input);
    // S-4: third-party provider key is masked (React `type="password"`).
    let ext_key = input_base(
        p,
        text_input(&s.ext_api_key_input, type_::BODY)
            .key("ext-key-input")
            .label(crate::i18n::tr(p, "API ключ провайдера"))
            .placeholder("sk-or-…", p.faint)
            .secure(),
    )
    .on_edit(|s: &mut State| &mut s.ext_api_key_input);
    let ext_models = text_input(&s.ext_models_input, type_::BODY.mono())
        .key("ext-models-input")
        .label(crate::i18n::tr(p, "Ручные модели провайдера"))
        .placeholder(crate::i18n::tr(p, "model-id = Название (по одному на строку)"), p.faint)
        .color(p.text)
        .w_full()
        .min_h(54.0)
        .padding(8.0)
        .radius(radius::MD)
        .fill(p.subtle)
        .on_edit(|s: &mut State| &mut s.ext_models_input);
    let ext_proxy = input_base(
        p,
        text_input(&s.ext_proxy_url_input, type_::BODY)
            .key("ext-proxy-input")
            .label(crate::i18n::tr(p, "Прокси провайдера"))
            .placeholder("http://host:8080", p.faint),
    )
    .on_edit(|s: &mut State| &mut s.ext_proxy_url_input);
    let ext_max = input_base(
        p,
        text_input(&s.ext_max_tokens_input, type_::BODY)
            .key("ext-max-tokens-input")
            .label(crate::i18n::tr(p, "Лимит токенов ответа"))
            .placeholder(crate::i18n::tr(p, "0 — без лимита"), p.faint),
    )
    .on_edit(|s: &mut State| &mut s.ext_max_tokens_input);
    let ext_headers = text_input(&s.ext_headers_input, type_::BODY.mono())
        .key("ext-headers-input")
        .label(crate::i18n::tr(p, "Доп. заголовки провайдера"))
        .placeholder(crate::i18n::tr(p, "HTTP-Referer: https://… (Key: Value построчно)"), p.faint)
        .color(p.text)
        .w_full()
        .min_h(50.0)
        .padding(8.0)
        .radius(radius::MD)
        .fill(p.subtle)
        .on_edit(|s: &mut State| &mut s.ext_headers_input);

    let form = col()
        .w_full()
        .gap(10.0)
        .padding(12.0)
        .radius(radius::MD)
        .fill(p.bg)
        .child(
            row()
                .w_full()
                .gap(10.0)
                .flex_wrap()
                .child(field(p, "Название", ext_name))
                .child(field(p, "Base URL", ext_base)),
        )
        .child(
            row()
                .w_full()
                .gap(10.0)
                .flex_wrap()
                .child(field(p, "API ключ", ext_key))
                .child(field(p, "Лимит токенов ответа", ext_max)),
        )
        .child(field(p, "Ручные модели", ext_models))
        .child(field(p, "Доп. заголовки", ext_headers))
        .child(
            row()
                .w_full()
                .gap(10.0)
                .flex_wrap()
                .child(labelled_select(
                    p,
                    s,
                    "ext-format-select",
                    "Формат API",
                    210.0,
                    EXT_FORMAT_OPTIONS,
                    ext_format_value(s.ext_format),
                ))
                .child(labelled_select(
                    p,
                    s,
                    "ext-proxy-mode-select",
                    "Прокси провайдера",
                    190.0,
                    PROXY_MODE_GLOBAL_OPTIONS,
                    proxy_mode_value(s.ext_proxy_mode),
                ))
                .child(field(p, "Адрес прокси", ext_proxy)),
        )
        .child(
            row()
                .w_full()
                .gap(12.0)
                .center_y()
                .flex_wrap()
                .child(
                    el()
                        .key("ext-memory-toggle")
                        .role("switch")
                        .label(crate::i18n::tr(p, "Память диалога (append-only)"))
                        .checked(s.ext_conversation_memory)
                        .focusable(true)
                        .h(30.0)
                        .px(8.0)
                        .gap(8.0)
                        .center_y()
                        .radius(radius::SM)
                        .hover(p.hover)
                        .on_press(|s: &mut State| {
                            s.ext_conversation_memory = !s.ext_conversation_memory
                        })
                        .child(
                            text(crate::i18n::tr(p, "Память диалога"))
                                .font(type_::LABEL)
                                .color(p.text)
                                .a11y_hidden(),
                        )
                        .child(crate::common::toggle(p, s.ext_conversation_memory).a11y_hidden()),
                )
                .child(
                    el()
                        .key("ext-free-toggle")
                        .role("switch")
                        .label(crate::i18n::tr(p, "Только бесплатные модели"))
                        .checked(s.ext_free_only)
                        .focusable(true)
                        .h(30.0)
                        .px(8.0)
                        .gap(8.0)
                        .center_y()
                        .radius(radius::SM)
                        .hover(p.hover)
                        .on_press(|s: &mut State| s.ext_free_only = !s.ext_free_only)
                        .child(
                            text(crate::i18n::tr(p, "Только бесплатные"))
                                .font(type_::LABEL)
                                .color(p.text)
                                .a11y_hidden(),
                        )
                        .child(crate::common::toggle(p, s.ext_free_only).a11y_hidden()),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .flex_wrap()
                .child(button(p, "ext-test", "Проверить подключение", Btn::Secondary, |s| {
                    test_external_form_action(s)
                }))
                .child(button(p, "ext-save", "Сохранить провайдера в черновик", Btn::Primary, |s| {
                    save_external_form_action(s)
                }))
                .child(button(p, "ext-reset", "Очистить форму", Btn::Ghost, |s| {
                    reset_external_form(s)
                })),
        )
        .children(
            s.external_test_message
                .as_ref()
                .map(|(ok, msg)| message_line(p, !*ok, msg).key("ext-test-message")),
        );

    panel(p)
        .child(card_title(
            p,
            "Сторонние API",
            Some("OpenAI- и Anthropic-совместимые провайдеры с собственным ключом, моделями и прокси."),
        ))
        .child(list)
        .child(
            text(crate::i18n::tr(p, if s.ext_edit_id.is_some() {
                "Редактирование провайдера"
            } else {
                "Добавить провайдера"
            }))
            .font(type_::LABEL)
            .color(p.muted),
        )
        .child(form)
}
