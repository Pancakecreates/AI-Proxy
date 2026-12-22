//! Settings page: network, startup, appearance, beta channel, API key.

use rune::tok::{radius, type_};
use rune::{Color, El, col, el, row, text, text_input};

use crate::common::{
    Btn, button, card_title, message_line, page_header, page_scroll, panel, segmented,
    setting_row, toggle_row, update_panel,
};
use crate::state::{
    State, regenerate_api_key_action, reset_settings_draft, save_settings_action,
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

fn pick_theme(s: &mut State, value: &'static str) {
    s.draft.theme = value.to_string();
}

fn pick_language(s: &mut State, value: &'static str) {
    s.draft.language = value.to_string();
}

fn field(p: Paint, label: &str, control: El) -> El {
    col()
        .gap(5.0)
        .grow(1.0)
        .min_w(0.0)
        .child(text(label.to_string()).font(type_::LABEL).color(p.muted))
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

fn swatches(p: Paint, s: &State) -> El {
    let mut controls = row().key("accent-swatches").role("radiogroup").label("Акцентный цвет").gap(10.0).center_y();
    for (key, label) in ACCENTS.iter().copied() {
        let selected = s.draft.accent == key;
        controls = controls.child(
            el()
                .key(format!("accent-{key}"))
                .role("radio")
                .label(label)
                .checked(selected)
                .focusable(true)
                .size(24.0, 24.0)
                .radius(12.0)
                .fill(accent_color(key, p.dark))
                .border(
                    if selected { 2.0 } else { p.hair },
                    if selected { p.text } else { Color::BLACK.alpha(if p.dark { 0.0 } else { 0.08 }) },
                )
                .hover(p.hover)
                .on_press(move |s: &mut State| s.draft.accent = key.to_string()),
        );
    }
    let active = ACCENTS
        .iter()
        .find(|(key, _)| *key == s.draft.accent)
        .map(|(_, label)| *label)
        .unwrap_or("Оранжевый");
    row()
        .gap(10.0)
        .center_y()
        .child(controls)
        .child(text(active.to_string()).font(type_::LABEL).color(p.muted))
}

pub(crate) fn page(p: Paint, s: &State) -> El {
    let save_label = if s.busy.saving { "Сохранение…" } else { "Сохранить" };
    let header = col()
        .w_full()
        .gap(6.0)
        .child(page_header(
            p,
            "Настройки",
            "Общие параметры прокси, запуска, оформления и обновлений.",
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

    // --- Network ------------------------------------------------------------
    let host_input = input_base(
        p,
        text_input(&s.host_input, type_::BODY)
            .key("host-input")
            .label("Хост")
            .placeholder("127.0.0.1", p.faint),
    )
    .on_edit(|s: &mut State| &mut s.host_input);
    let anthropic_input = input_base(
        p,
        text_input(&s.anthropic_port_input, type_::BODY)
            .key("anthropic-port-input")
            .label("Порт Anthropic")
            .placeholder("8787", p.faint),
    )
    .on_edit(|s: &mut State| &mut s.anthropic_port_input);
    let openai_input = input_base(
        p,
        text_input(&s.openai_port_input, type_::BODY)
            .key("openai-port-input")
            .label("Порт OpenAI")
            .placeholder("8788", p.faint),
    )
    .on_edit(|s: &mut State| &mut s.openai_port_input);

    let network = panel(p)
        .child(card_title(
            p,
            "Сеть и протоколы",
            Some("Локальные адреса, которые слушает прокси после запуска"),
        ))
        .child(
            row()
                .w_full()
                .gap(10.0)
                .child(field(p, "Хост", host_input))
                .child(field(p, "Порт Anthropic", anthropic_input))
                .child(field(p, "Порт OpenAI", openai_input)),
        )
        .child(
            text("Изменения портов применяются после сохранения: запущенный прокси перезапустится автоматически.")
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
        ));

    // --- Startup, appearance and updates channel ---------------------------
    let interface = panel(p)
        .child(card_title(
            p,
            "Запуск и оформление",
            Some("Поведение при старте, тема и канал обновлений"),
        ))
        .child(toggle_row(
            p,
            "autostart-os",
            "Запускать AI Proxy вместе с Windows",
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
            Some("Предлагать предрелизы, например 1.0.0-beta.1, вместе со стабильными версиями"),
            s.draft.receive_beta_updates,
            |s| s.draft.receive_beta_updates = !s.draft.receive_beta_updates,
        ))
        .child(el().w_full().h(p.hair).fill(p.border).a11y_hidden())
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
            segmented(
                p,
                "language-seg",
                86.0,
                LANGUAGES,
                &s.draft.language,
                pick_language,
            ),
        ));

    // --- API key ------------------------------------------------------------
    let key_label = if s.busy.regenerating_key {
        "Генерация…"
    } else if s.confirm_regenerate_key {
        "Нажмите ещё раз"
    } else {
        "Перегенерировать"
    };
    let key_hint = if s.confirm_regenerate_key {
        "Старый ключ перестанет работать сразу после следующего нажатия."
    } else {
        "Старый ключ перестанет работать сразу после генерации нового."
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

    let routing = panel(p)
        .child(card_title(
            p,
            "Прокси и маршрутизация",
            Some("Локальный HTTP-форвардер и внешний прокси для провайдеров"),
        ))
        .child(toggle_row(
            p,
            "router-proxy-enabled",
            "Включить локальный роутер-прокси",
            Some(&format!(
                "Адрес: 127.0.0.1:{}",
                s.draft.router_proxy_port
            )),
            s.draft.router_proxy_enabled,
            |s| s.draft.router_proxy_enabled = !s.draft.router_proxy_enabled,
        ))
        .child(setting_row(
            p,
            "upstream-proxy-row",
            "Внешний upstream-прокси",
            text(
                s.draft
                    .proxy_url
                    .as_deref()
                    .filter(|u| !u.trim().is_empty())
                    .unwrap_or("Не задан (прямое подключение)")
                    .to_string(),
            )
            .font(type_::MONO_CAPTION)
            .color(p.muted),
        ));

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
            text("Настройки хранятся в общей базе desktop-приложения")
                .font(type_::LABEL)
                .color(p.faint),
        );

    page_scroll(p)
        .child(header)
        .child(network)
        .child(routing)
        .child(interface)
        .child(security)
        .child(update_panel(p, s))
        .child(footer)
}
