//! Settings page: appearance, gateways, ACP engines, model overrides and network.

use ai_proxy_desktop_lib::facade::{
    ExternalApiFormat, IdentityMode, ProxyMode, SystemProxyState,
};
use rune::tok::{radius, type_};
use rune::{Color, El, col, el, row, text, text_input};

use crate::common::{
    Btn, badge, button, card_title, message_line, page_header, page_scroll, panel, segmented,
    setting_row, toggle_row, update_panel,
};
use crate::state::{
    CLI_PROXY_PROVIDERS, State, apply_system_proxy_action, cycle_auto_title_model,
    cycle_devin_mode, cycle_ext_format, cycle_ext_proxy_mode, cycle_kilo_filter,
    cycle_opencode_filter, cycle_process_model, cycle_provider_identity_mode,
    cycle_provider_proxy_mode, cycle_show_tools, cycle_speed, cycle_thought_level,
    edit_external_provider_action, parse_model_map, refresh_system_proxy_state_action,
    regenerate_api_key_action, remove_external_provider_draft, reset_external_form,
    reset_settings_draft, restore_system_proxy_action, router_add_rule, router_cycle_rule_action,
    router_remove_rule, router_reset_rules, router_toggle_rule,
    save_external_form_action, save_settings_action, test_external_form_action,
    test_proxy_connection_action, toggle_external_provider_draft,
};
use crate::theme::{Paint, accent_color, mask_key};

const THEMES: &[(&str, &str)] = &[("auto", "Авто"), ("light", "Светлая"), ("dark", "Тёмная")];
const LANGUAGES: &[(&str, &str)] = &[("auto", "Авто"), ("ru", "Русский"), ("en", "English")];
const ACCENTS: &[(&str, &str)] = &[
    ("copper", "Оранжевый"),
    ("emerald", "Зелёный"),
    ("cobalt", "Синий"),
    ("zinc", "Нейтральный"),
];
const DENSITIES: &[(&str, &str)] = &[("comfortable", "Обычная"), ("compact", "Компактная")];

fn pick_theme(s: &mut State, value: &'static str) {
    s.draft.theme = value.to_string();
}

fn pick_language(s: &mut State, value: &'static str) {
    s.draft.language = value.to_string();
}

fn pick_density(s: &mut State, value: &'static str) {
    s.draft.density = value.to_string();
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
        .h(34.0)
        .padding(9.0)
        .radius(radius::MD)
        .fill(p.subtle)
        .border(p.hair, p.border)
}

fn cycle_button(
    p: Paint,
    key: &'static str,
    label: &str,
    value: String,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    let value = crate::i18n::tr(p, &value).into_owned();
    let label = crate::i18n::tr(p, label).into_owned();
    col()
        .gap(3.0)
        .child(text(label.clone()).font(type_::LABEL).color(p.muted))
        .child(
            el()
                .key(key)
                .role("button")
                .label(format!("{label}: {value}"))
                .focusable(true)
                .h(32.0)
                .px(10.0)
                .center_y()
                .radius(radius::MD)
                .fill(p.subtle)
                .border(p.hair, p.border)
                .hover(p.hover)
                .on_press(on_press)
                .child(
                    text(value)
                        .font(type_::LABEL)
                        .color(p.text)
                        .a11y_hidden(),
                ),
        )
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
        Btn::Danger => (Color::TRANSPARENT, p.danger_soft, p.danger),
        Btn::Ghost => (Color::TRANSPARENT, p.subtle, p.muted),
    };
    el()
        .key(key)
        .role("button")
        .label(label.clone())
        .focusable(true)
        .h(26.0)
        .px(8.0)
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

fn swatches(p: Paint, s: &State) -> El {
    let mut controls = row()
        .key("accent-swatches")
        .role("radiogroup")
        .label(crate::i18n::tr(p, "Акцентный цвет"))
        .gap(10.0)
        .center_y();
    for (key, label) in ACCENTS.iter().copied() {
        let selected = s.draft.accent == key;
        controls = controls.child(
            el()
                .key(format!("accent-{key}"))
                .role("radio")
                .label(crate::i18n::tr(p, label))
                .checked(selected)
                .focusable(true)
                .size(24.0, 24.0)
                .radius(12.0)
                .fill(accent_color(key, p.dark))
                .border(
                    if selected { 2.0 } else { p.hair },
                    if selected {
                        p.text
                    } else {
                        Color::BLACK.alpha(if p.dark { 0.0 } else { 0.08 })
                    },
                )
                .hover(p.hover)
                .on_press(move |s: &mut State| s.draft.accent = key.to_string()),
        );
    }
    let active_raw = ACCENTS
        .iter()
        .find(|(key, _)| *key == s.draft.accent)
        .map(|(_, label)| *label)
        .unwrap_or("Оранжевый");
    let active = crate::i18n::tr(p, active_raw).into_owned();
    row()
        .gap(10.0)
        .center_y()
        .child(controls)
        .child(text(active).font(type_::LABEL).color(p.muted))
}

fn mode_label(mode: ProxyMode) -> &'static str {
    match mode {
        ProxyMode::Inherit => "Как глобально",
        ProxyMode::Disabled => "Напрямую",
        ProxyMode::Custom => "Свой прокси",
    }
}

fn identity_label(mode: IdentityMode) -> &'static str {
    match mode {
        IdentityMode::Inherit => "Наследовать",
        IdentityMode::Enabled => "Вкл",
        IdentityMode::Disabled => "Выкл",
    }
}

fn devin_mode_label(mode: ai_proxy_desktop_lib::facade::DevinMode) -> &'static str {
    use ai_proxy_desktop_lib::facade::DevinMode;
    match mode {
        DevinMode::Bypass => "Без подтверждений",
        DevinMode::AcceptEdits => "Принимать правки",
        DevinMode::Smart => "Умный",
        DevinMode::Ask => "Спрашивать",
        DevinMode::Plan => "План",
    }
}

fn thought_label(level: Option<ai_proxy_desktop_lib::facade::ThoughtLevel>) -> String {
    use ai_proxy_desktop_lib::facade::ThoughtLevel;
    match level {
        None => "По выбору клиента".to_string(),
        Some(ThoughtLevel::None) => "Выкл".to_string(),
        Some(ThoughtLevel::Minimal) => "Минимальное".to_string(),
        Some(ThoughtLevel::Low) => "Низкое".to_string(),
        Some(ThoughtLevel::Medium) => "Среднее".to_string(),
        Some(ThoughtLevel::High) => "Высокое".to_string(),
        Some(ThoughtLevel::Xhigh) => "Очень высокое".to_string(),
        Some(ThoughtLevel::Max) => "Максимум".to_string(),
    }
}

fn speed_label(speed: Option<ai_proxy_desktop_lib::facade::SpeedMode>) -> String {
    use ai_proxy_desktop_lib::facade::SpeedMode;
    match speed {
        None => "По умолчанию".to_string(),
        Some(SpeedMode::Standard) => "Стандартная".to_string(),
        Some(SpeedMode::Fast) => "Быстрая".to_string(),
        Some(SpeedMode::Ultrafast) => "Максимальная".to_string(),
    }
}

fn show_tools_label(mode: ai_proxy_desktop_lib::facade::ShowToolsMode) -> &'static str {
    use ai_proxy_desktop_lib::facade::ShowToolsMode;
    match mode {
        ShowToolsMode::Thinking => "В блоке мыслей",
        ShowToolsMode::Text => "В тексте ответа",
        ShowToolsMode::None => "Скрывать",
    }
}

fn opencode_filter_label(mode: ai_proxy_desktop_lib::facade::OpenCodeFilterMode) -> &'static str {
    use ai_proxy_desktop_lib::facade::OpenCodeFilterMode;
    match mode {
        OpenCodeFilterMode::GoFree => "Go и бесплатные",
        OpenCodeFilterMode::All => "Все модели",
        OpenCodeFilterMode::Custom => "Свой список провайдеров",
    }
}

fn kilo_filter_label(mode: ai_proxy_desktop_lib::facade::KiloFilterMode) -> &'static str {
    use ai_proxy_desktop_lib::facade::KiloFilterMode;
    match mode {
        KiloFilterMode::FreeOnly => "Только бесплатные",
        KiloFilterMode::All => "Все модели",
    }
}

fn process_model_label(mode: ai_proxy_desktop_lib::facade::ProcessModel) -> &'static str {
    use ai_proxy_desktop_lib::facade::ProcessModel;
    match mode {
        ProcessModel::InProcess => "in-process",
        ProcessModel::Daemon => "daemon",
    }
}

fn ext_format_label(format: ExternalApiFormat) -> &'static str {
    match format {
        ExternalApiFormat::Openai => "OpenAI-compatible",
        ExternalApiFormat::Anthropic => "Anthropic-compatible",
    }
}

fn auto_title_label(s: &State) -> String {
    match s.draft.auto_title_model.as_deref() {
        None => "Как в чате (выкл.)".to_string(),
        Some("free") => "Любая бесплатная".to_string(),
        Some(id) => id.to_string(),
    }
}

pub(crate) fn page(p: Paint, s: &State) -> El {
    let save_label = if s.busy.saving { "Сохранение…" } else { "Сохранить" };
    let header = col()
        .w_full()
        .gap(6.0)
        .child(page_header(
            p,
            "Настройки",
            "Параметры HTTP-шлюзов, ACP-выполнения, внешнего вида, сети и автозапуска.",
            vec![
                button(p, "settings-reset", "Сбросить", Btn::Ghost, |s| {
                    reset_settings_draft(s)
                }),
                button(p, "settings-save", save_label, Btn::Primary, |s| {
                    save_settings_action(s)
                }),
            ],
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
            Some("Тема, язык, плотность, автозапуск и канал обновлений"),
        ))
        .child(setting_row(
            p,
            "theme-row",
            "Тема",
            segmented(p, "theme-seg", 86.0, THEMES, &s.draft.theme, pick_theme),
        ))
        .child(setting_row(p, "accent-row", "Акцентный цвет", swatches(p, s)))
        .child(setting_row(
            p,
            "language-row",
            "Язык приложения",
            segmented(p, "language-seg", 86.0, LANGUAGES, &s.draft.language, pick_language),
        ))
        .child(setting_row(
            p,
            "density-row",
            "Плотность интерфейса",
            segmented(p, "density-seg", 90.0, DENSITIES, &s.draft.density, pick_density),
        ))
        .child(setting_row(
            p,
            "auto-title-row",
            "Модель для названий чатов",
            small_action(
                p,
                "auto-title-cycle".to_string(),
                auto_title_label(s),
                Btn::Secondary,
                |s| cycle_auto_title_model(s),
            ),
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
            Some("Предлагать предрелизы вместе со стабильными версиями"),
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
    let api_key_input = input_base(
        p,
        text_input(&s.api_key_input, type_::BODY)
            .key("api-key-input")
            .label(crate::i18n::tr(p, "API ключ"))
            .placeholder(crate::i18n::tr(p, "Без ключа"), p.faint),
    )
    .on_edit(|s: &mut State| &mut s.api_key_input);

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
                .child(field(p, "Порт Anthropic", anthropic_input))
                .child(field(p, "Порт OpenAI", openai_input))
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
    let xai_input = input_base(
        p,
        text_input(&s.xai_key_input, type_::BODY)
            .key("xai-key-input")
            .label(crate::i18n::tr(p, "Ключ XAI для Grok"))
            .placeholder(crate::i18n::tr(p, "Или cached_token"), p.faint),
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
        .border(p.hair, p.border)
        .on_edit(|s: &mut State| &mut s.model_map_input);
    let (parsed_map, invalid_map) = parse_model_map(&s.model_map_input.text);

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
                .child(cycle_button(
                    p,
                    "mode-cycle",
                    "Режим прав",
                    devin_mode_label(s.draft.mode).to_string(),
                    |s| cycle_devin_mode(s),
                ))
                .child(cycle_button(
                    p,
                    "thought-cycle",
                    "Усилие по умолчанию",
                    thought_label(s.draft.thought_level),
                    |s| cycle_thought_level(s),
                ))
                .child(cycle_button(
                    p,
                    "speed-cycle",
                    "Скорость",
                    speed_label(s.draft.speed),
                    |s| cycle_speed(s),
                )),
        )
        .child(
            row()
                .w_full()
                .gap(10.0)
                .flex_wrap()
                .child(field(p, "Ожидание модели, мин", timeout_input))
                .child(field(p, "Сессий на агента", max_sessions_input))
                .child(field(p, "Простой сессии, мин", idle_input)),
        )
        .child(
            row()
                .w_full()
                .gap(10.0)
                .flex_wrap()
                .child(cycle_button(
                    p,
                    "show-tools-cycle",
                    "Показ инструментов",
                    show_tools_label(s.draft.show_tools).to_string(),
                    |s| cycle_show_tools(s),
                ))
                .child(cycle_button(
                    p,
                    "opencode-filter-cycle",
                    "Фильтр OpenCode",
                    opencode_filter_label(s.draft.opencode_filter).to_string(),
                    |s| cycle_opencode_filter(s),
                ))
                .child(cycle_button(
                    p,
                    "kilo-filter-cycle",
                    "Фильтр Kilo",
                    kilo_filter_label(s.draft.kilo_filter).to_string(),
                    |s| cycle_kilo_filter(s),
                ))
                .child(cycle_button(
                    p,
                    "process-model-cycle",
                    "Модель процесса Devin",
                    process_model_label(s.draft.process_model).to_string(),
                    |s| cycle_process_model(s),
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

    let sysproxy_section = {
        let state = s.system_proxy_state.clone();
        let mut block = col().w_full().gap(8.0);
        block = block.child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .justify_between()
                .flex_wrap()
                .child(
                    col()
                        .gap(2.0)
                        .grow(1.0)
                        .min_w(0.0)
                        .child(text(crate::i18n::tr(p, "Системный прокси Windows")).font(type_::BODY).color(p.text))
                        .child(
                            text(system_proxy_summary(p, state.as_ref()))
                                .font(type_::LABEL)
                                .color(p.muted)
                                .wrap(),
                        ),
                )
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .child(small_action(
                            p,
                            "sysproxy-refresh".to_string(),
                            "Проверить",
                            Btn::Ghost,
                            |s| refresh_system_proxy_state_action(s),
                        ))
                        .child(small_action(
                            p,
                            "sysproxy-apply".to_string(),
                            "Включить",
                            Btn::Secondary,
                            |s| apply_system_proxy_action(s),
                        ))
                        .child(small_action(
                            p,
                            "sysproxy-restore".to_string(),
                            "Восстановить",
                            Btn::Secondary,
                            |s| restore_system_proxy_action(s),
                        )),
                ),
        );
        block
    };

    let proxy_test_message = s
        .proxy_test_message
        .as_ref()
        .map(|(ok, msg)| message_line(p, !*ok, msg).key("proxy-test-message"));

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
                .child(field(p, "Порт роутер-прокси", router_port_input))
                .child(cycle_button(
                    p,
                    "router-all-traffic-cycle",
                    "Что проксировать",
                    if s.draft.router_proxy_all_traffic {
                        "Весь трафик через прокси".to_string()
                    } else {
                        "Только домены из правил".to_string()
                    },
                    |s| s.draft.router_proxy_all_traffic = !s.draft.router_proxy_all_traffic,
                )),
        )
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
        .child(el().w_full().h(p.hair).fill(p.border).a11y_hidden())
        .child(sysproxy_section)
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
                    text(crate::i18n::tr(p, "Цепочка: аккаунт → провайдер → глобальный прокси → напрямую. Подмена идентификаторов задаёт профилю собственный стабильный machine-id."))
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
    let mut text = if st.enabled {
        let server = st
            .server
            .as_deref()
            .map(|s| format!(": {s}"))
            .unwrap_or_default();
        if en {
            format!("Enabled{server}")
        } else {
            format!("Включён{server}")
        }
    } else if en {
        "Disabled".to_string()
    } else {
        "Выключен".to_string()
    };
    if st.applied_by_us {
        text.push_str(if en {
            " · applied by AI Proxy"
        } else {
            " · применён AI Proxy"
        });
    }
    text
}

fn provider_proxy_rows(p: Paint, s: &State) -> El {
    let mut rows = col().w_full().gap(8.0);
    for (key, label, brand) in CLI_PROXY_PROVIDERS {
        let current = s.draft.provider_proxies.get(*key);
        let mode = current.map(|c| c.mode).unwrap_or(ProxyMode::Inherit);
        let identity = current.map(|c| c.identity_mode).unwrap_or(IdentityMode::Inherit);
        let mode_key = (*key).to_string();
        let identity_key = (*key).to_string();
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
            .child(small_action(
                p,
                format!("provider-proxy-mode-{key}"),
                mode_label(mode),
                Btn::Secondary,
                move |s| cycle_provider_proxy_mode(s, mode_key.clone()),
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
        let identity_text = if p.lang == crate::i18n::Lang::En {
            format!("Spoof: {}", crate::i18n::tr(p, identity_label(identity)))
        } else {
            format!("Подмена: {}", identity_label(identity))
        };
        row_el = row_el.child(small_action(
            p,
            format!("provider-identity-cycle-{key}"),
            identity_text,
            Btn::Ghost,
            move |s| cycle_provider_identity_mode(s, identity_key.clone(), false),
        ));
        rows = rows.child(row_el);

        let account_rows: Vec<(String, String)> = {
            let generic = s
                .settings
                .provider_accounts
                .get(*key)
                .map(|list| {
                    list.iter()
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
                for a in &s.settings.antigravity_accounts {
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
            let mode_key = row_key.clone();
            let identity_key = row_key.clone();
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
                .child(small_action(
                    p,
                    format!("account-proxy-mode-{row_key}"),
                    mode_label(mode),
                    Btn::Secondary,
                    move |s| cycle_provider_proxy_mode(s, mode_key.clone()),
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
            let identity_text = if p.lang == crate::i18n::Lang::En {
                format!("Spoof: {}", crate::i18n::tr(p, identity_label(identity)))
            } else {
                format!("Подмена: {}", identity_label(identity))
            };
            acc_row = acc_row.child(small_action(
                p,
                format!("account-identity-cycle-{row_key}"),
                identity_text,
                Btn::Ghost,
                move |s| cycle_provider_identity_mode(s, identity_key.clone(), true),
            ));
            rows = rows.child(acc_row);
        }
    }
    rows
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
                    .border(p.hair, p.border)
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
    let ext_key = input_base(
        p,
        text_input(&s.ext_api_key_input, type_::BODY)
            .key("ext-key-input")
            .label(crate::i18n::tr(p, "API ключ провайдера"))
            .placeholder("sk-or-…", p.faint),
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
        .border(p.hair, p.border)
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
        .border(p.hair, p.border)
        .on_edit(|s: &mut State| &mut s.ext_headers_input);

    let form = col()
        .w_full()
        .gap(10.0)
        .padding(12.0)
        .radius(radius::MD)
        .fill(p.bg)
        .border(p.hair, p.border)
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
                .child(cycle_button(
                    p,
                    "ext-format-cycle",
                    "Формат API",
                    ext_format_label(s.ext_format).to_string(),
                    |s| cycle_ext_format(s),
                ))
                .child(cycle_button(
                    p,
                    "ext-proxy-mode-cycle",
                    "Прокси провайдера",
                    mode_label(s.ext_proxy_mode).to_string(),
                    |s| cycle_ext_proxy_mode(s),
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
                        .h(34.0)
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
                        .h(34.0)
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
