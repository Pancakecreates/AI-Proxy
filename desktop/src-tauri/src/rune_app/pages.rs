//! Root layout: titlebar, sidebar and the Overview page.

use rune::tok::type_;
use rune::{Color, Cursor, Cx, El, GridTrack, TextStyle, col, el, icon, row, text, Tx};

use crate::common::{
    Btn, button_with_icon, card_title, message_line, page_header, page_scroll, panel,
    stat_cell,
};
use crate::gateways::gateway_panel;
use crate::icons::brand_badge;
use crate::state::{
    APP_VERSION, State, Tab, check_updates, install_update, refresh_accounts_page, refresh_chats,
    refresh_gateway_configs, refresh_system_proxy_state_action, request_usage,
    warm_up_backend_action,
};
use crate::theme::{Paint, fmt_count, fmt_usd, paint, plural_ru, truncate_chars};

pub(crate) fn view(s: &State, cx: &mut Cx<State>) -> El {
    cx.press_cursor(Cursor::Pointer);
    let (theme_key, accent_key) = if s.tab == Tab::Settings {
        (s.draft.theme.as_str(), s.draft.accent.as_str())
    } else {
        (s.settings.theme.as_str(), s.settings.accent.as_str())
    };
    let dark = match theme_key {
        "dark" => true,
        "light" => false,
        _ => cx.system_dark(),
    };
    let language_setting = if s.tab == Tab::Settings {
        s.draft.language.as_str()
    } else {
        s.settings.language.as_str()
    };
    let lang = crate::i18n::resolve(language_setting);
    let mut p = paint(dark, accent_key, cx.env().scale, lang);
    p.compact = if s.tab == Tab::Settings {
        s.draft.density == "compact"
    } else {
        s.settings.density == "compact"
    };
    cx.focus_ring(2.0, 2.0, p.accent);
    let [top, right, bottom, left] = cx.safe_area();

    let (content, content_key) = match s.tab {
        Tab::Overview => (overview_full(p, s), "page-overview"),
        Tab::Chat => (crate::chat::page(p, s, cx.window_width()), "page-chat"),
        Tab::Models => (crate::models::page(p, s), "page-models"),
        Tab::Accounts => (crate::accounts::page(p, s), "page-accounts"),
        Tab::Usage => (crate::usage::page(p, s), "page-usage"),
        Tab::Logs => (crate::logs::page(p, s), "page-logs"),
        Tab::Settings => (crate::settings::page(p, s), "page-settings"),
    };

    col()
        .key("app")
        .role("window")
        .w_full()
        .h_full()
        .fill(p.bg)
        .pt(top)
        .pr(right)
        .pb(bottom)
        .pl(left)
        .child(titlebar(p, s, theme_key, cx.is_maximized()))
        .child(el().w_full().h(p.hair).fill(p.border).a11y_hidden())
        .child(
            row()
                .key("app-body")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(sidebar(p, s))
                .child(el().w(p.hair).h_full().fill(p.border).a11y_hidden())
                .child(
                    col()
                        .key("main")
                        .grow(1.0)
                        .min_w(0.0)
                        .min_h(0.0)
                        .fill(p.bg)
                        .children(s.fatal_error.as_ref().map(|err| {
                            let msg = if p.lang == crate::i18n::Lang::En {
                                format!("Backend unavailable: {err}")
                            } else {
                                format!("Бэкенд недоступен: {err}")
                            };
                            row().key("fatal-error").w_full().px(24.0).pt(12.0).child(message_line(
                                p,
                                true,
                                &msg,
                            ))
                        }))
                        .child(content.key(content_key)),
                ),
        )
        .children(crate::settings::select_overlay(p, s))
        .children(crate::chat::select_overlay(p, s))
        .children(crate::logs::select_overlay(p, s))
        .children(crate::models::select_overlay(p, s))
}

fn titlebar(p: Paint, s: &State, theme_key: &str, maximized: bool) -> El {
    let running = s.status.as_ref().is_some_and(|st| st.running);
    let starting = s.status.as_ref().is_some_and(|st| st.starting);
    let theme_icon = match theme_key {
        "dark" => &crate::icons::MOON,
        "light" => &crate::icons::SUN,
        _ => &crate::icons::MONITOR,
    };

    let en = p.lang == crate::i18n::Lang::En;
    let update_text = if en { "Update" } else { "Обновить" };

    let mut right = row().h_full().gap(4.0).center_y().no_window_drag();
    if let Some(dl) = &s.update_download {
        if dl.ready {
            right = right.child(
                row()
                    .key("titlebar-update-ready")
                    .role("button")
                    .label(update_text)
                    .focusable(true)
                    .h(30.0)
                    .min_w(96.0)
                    .px(10.0)
                    .gap(5.0)
                    .center_y()
                    .justify_center()
                    .radius(5.0)
                    .fill(p.accent)
                    .hover(p.accent.alpha(0.90))
                    .on_press(|s: &mut State| install_update(s))
                    .child(icon(&crate::icons::ROTATE_CCW, 12.0).color(p.accent_fg).a11y_hidden())
                    .child(text(update_text).font(type_::LABEL).color(p.accent_fg).a11y_hidden()),
            );
        } else if dl.downloading {
            right = right.child(
                row()
                    .h(30.0)
                    .min_w(96.0)
                    .px(10.0)
                    .center_y()
                    .justify_center()
                    .radius(5.0)
                    .fill(p.accent_soft)
                    .child(
                        text(format!("{:.0}%", dl.percent))
                            .font(type_::MONO_CAPTION)
                            .color(p.accent),
                    ),
            );
        }
    }

    let toggle_fill = if running { p.subtle } else { p.accent };
    let toggle_fg = if running { p.text } else { p.accent_fg };
    let toggle_text = if starting {
        "…"
    } else if running {
        if en {
            "Stop"
        } else {
            "Стоп"
        }
    } else if en {
        "Start"
    } else {
        "Старт"
    };
    right = right
        .child(
            row()
                .key("titlebar-toggle-proxy")
                .role("button")
                .label(if running {
                    if en {
                        "Stop proxy"
                    } else {
                        "Остановить прокси"
                    }
                } else if en {
                    "Start proxy"
                } else {
                    "Запустить прокси"
                })
                .checked(running)
                .focusable(true)
                .h(30.0)
                .min_w(96.0)
                .px(10.0)
                .gap(6.0)
                .center_y()
                .justify_center()
                .radius(5.0)
                .fill(toggle_fill)
                .hover(if running { p.hover } else { p.accent.alpha(0.90) })
                .on_press(|s: &mut State| crate::state::toggle_proxy(s))
                .child(
                    icon(
                        if running { &crate::icons::STOP } else { &crate::icons::PLAY },
                        10.0,
                    )
                    .color(toggle_fg)
                    .a11y_hidden(),
                )
                .child(
                    text(toggle_text)
                    .font(type_::LABEL)
                    .color(toggle_fg)
                    .a11y_hidden(),
                ),
        )
        .child(
            row()
                .key("titlebar-restart-proxy")
                .role("button")
                .label(crate::i18n::tr(p, "Перезапустить прокси"))
                .focusable(true)
                .h(30.0)
                .px(10.0)
                .gap(6.0)
                .center_y()
                .radius(5.0)
                .fill(p.subtle)
                .hover(p.hover)
                .on_press(|s: &mut State| crate::state::restart_proxy(s))
                .child(icon(&crate::icons::ROTATE_CW, 12.0).color(p.muted).a11y_hidden())
                .child(
                    text(crate::i18n::tr(p, "Перезапустить"))
                        .font(type_::LABEL)
                        .color(p.text)
                        .a11y_hidden(),
                ),
        )
        .child(
            el()
                .key("titlebar-theme")
                .role("button")
                .label(crate::i18n::tr(p, "Переключить тему"))
                .focusable(true)
                .size(30.0, 30.0)
                .center()
                .radius(6.0)
                .fill(p.subtle)
                .hover(p.hover)
                .on_press(|s: &mut State| crate::state::cycle_theme(s))
                .child(icon(theme_icon, 15.0).color(p.muted).a11y_hidden()),
        )
        .child(el().w(p.hair).h(18.0).ml(4.0).fill(p.border).a11y_hidden())
        .child(
            el()
                .key("win-minimize")
                .role("button")
                .label(crate::i18n::tr(p, "Свернуть"))
                .focusable(true)
                .w(46.0)
                .h_full()
                .center()
                .hover(p.subtle)
                .on_press(|_s: &mut State, tx: &mut Tx| tx.minimize())
                .child(icon(&crate::icons::MINUS, 20.0).color(p.muted).a11y_hidden()),
        )
        .child(
            el()
                .key("win-maximize")
                .role("button")
                .label(crate::i18n::tr(
                    p,
                    if maximized { "Восстановить" } else { "Развернуть" },
                ))
                .focusable(true)
                .w(46.0)
                .h_full()
                .center()
                .hover(p.subtle)
                .on_press(|_s: &mut State, tx: &mut Tx| tx.toggle_maximized())
                .child(
                    icon(
                        if maximized { &crate::icons::RESTORE } else { &crate::icons::SQUARE },
                        18.0,
                    )
                    .color(p.muted)
                    .a11y_hidden(),
                ),
        )
        .child(
            el()
                .key("win-close")
                .role("button")
                .label(crate::i18n::tr(p, "Закрыть"))
                .focusable(true)
                .w(46.0)
                .h_full()
                .center()
                .hover(p.subtle)
                .on_press(|s: &mut State, tx: &mut Tx| crate::state::close_main_window(s, tx))
                .child(icon(&crate::icons::CLOSE, 18.0).color(p.muted).a11y_hidden()),
        );

    row()
        .key("titlebar")
        .w_full()
        .h(44.0)
        .pl(14.0)
        .fill(p.sidebar)
        .center_y()
        .justify_between()
        .window_drag_thresholded()
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(
                    el()
                        .size(17.0, 17.0)
                        .a11y_hidden()
                        .child(
                            icon(&crate::icons::LOGO_NODES, 17.0)
                                .color(p.text)
                                .absolute(0.0, 0.0)
                                .a11y_hidden(),
                        )
                        .child(
                            icon(&crate::icons::LOGO_MARK, 17.0)
                                .color(p.accent)
                                .absolute(0.0, 0.0)
                                .a11y_hidden(),
                        ),
                )
                .child(
                    text("AI Proxy")
                        .font(TextStyle::new(12.5, 600.0))
                        .color(p.text),
                ),
        )
        .child(right)
}

fn sidebar(p: Paint, s: &State) -> El {
    let running = s.status.as_ref().is_some_and(|st| st.running);
    let starting = s.status.as_ref().is_some_and(|st| st.starting);
    let state_label = if starting {
        "Запуск…"
    } else if running {
        "Работает"
    } else {
        "Остановлен"
    };
    let state_label = crate::i18n::tr(p, state_label);

    col()
        .key("sidebar")
        .w(208.0)
        .h_full()
        .fill(p.sidebar)
        .px(8.0)
        .pt(10.0)
        .pb(10.0)
        .gap(1.0)
        .child(nav_item(p, s, Tab::Overview, "overview-nav", &crate::icons::OVERVIEW))
        .child(nav_item(p, s, Tab::Chat, "chat-nav", &crate::icons::CHAT))
        .child(nav_item(p, s, Tab::Models, "models-nav", &crate::icons::MODELS))
        .child(nav_item(p, s, Tab::Accounts, "accounts-nav", &crate::icons::ACCOUNTS))
        .child(nav_item(p, s, Tab::Usage, "usage-nav", &crate::icons::USAGE))
        .child(nav_item(p, s, Tab::Logs, "logs-nav", &crate::icons::LOGS))
        .child(nav_item(p, s, Tab::Settings, "settings-nav", &crate::icons::SETTINGS))
        .child(el().grow(1.0))
        .child(el().w_full().h(p.hair).fill(p.border).a11y_hidden())
        .child(
            col()
                .w_full()
                .pt(8.0)
                .px(4.0)
                .gap(4.0)
                .child(
                    row()
                        .w_full()
                        .h(20.0)
                        .px(2.0)
                        .center_y()
                        .justify_between()
                        .child(
                            row()
                                .gap(6.0)
                                .center_y()
                                .child(
                                    el()
                                        .size(6.0, 6.0)
                                        .radius(3.0)
                                        .fill(if starting {
                                            p.warning
                                        } else if running {
                                            p.success
                                        } else {
                                            p.border_strong
                                        })
                                        .a11y_hidden(),
                                )
                                .child(text(crate::i18n::tr(p, "Прокси")).font(type_::LABEL).color(p.faint))
                        )
                        .child(text(state_label.to_string()).font(type_::LABEL).color(p.muted)),
                )
                .child(sidebar_port_row(
                    p,
                    s,
                    "Anthropic",
                    &s.settings.host,
                    s.settings.anthropic_port,
                    "",
                    running && s.settings.enable_anthropic,
                    "sidebar-copy-anthropic",
                ))
                .child(sidebar_port_row(
                    p,
                    s,
                    "OpenAI",
                    &s.settings.host,
                    s.settings.openai_port,
                    "/v1",
                    running && s.settings.enable_openai,
                    "sidebar-copy-openai",
                ))
                .child(
                    row()
                        .w_full()
                        .h(20.0)
                        .px(2.0)
                        .pt(2.0)
                        .center_y()
                        .justify_between()
                        .child(text(crate::i18n::tr(p, "Версия")).font(type_::LABEL).color(p.faint))
                        .child(
                            text(format!("v{APP_VERSION}"))
                                .font(type_::LABEL)
                                .color(p.faint),
                        ),
                ),
        )
}

#[allow(clippy::too_many_arguments)]
fn sidebar_port_row(
    p: Paint,
    s: &State,
    name: &'static str,
    host: &str,
    port: u16,
    suffix: &'static str,
    active: bool,
    key: &'static str,
) -> El {
    let url = format!("http://{host}:{port}{suffix}");
    let copied = s.copied_link == Some(key);
    let copy_for_press = url.clone();
    let label = crate::i18n::tr(p, &format!("Скопировать адрес {name}")).into_owned();
    row()
        .key(key)
        .role("button")
        .label(label)
        .checked(copied)
        .focusable(true)
        .w_full()
        .h(22.0)
        .px(2.0)
        .gap(6.0)
        .center_y()
        .justify_between()
        .radius(5.0)
        .hover(p.subtle)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            tx.copy(copy_for_press.clone());
            s.copied_link = Some(key);
        })
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(
                    el()
                        .size(6.0, 6.0)
                        .radius(3.0)
                        .fill(if active { p.success } else { p.border_strong })
                        .a11y_hidden(),
                )
                .child(text(name).font(type_::LABEL).color(p.faint)),
        )
        .child(
            row()
                .gap(4.0)
                .center_y()
                .child(
                    icon(if copied { &crate::icons::CHECK } else { &crate::icons::COPY }, 11.0)
                        .color(if copied { p.success } else { p.faint })
                        .a11y_hidden(),
                )
                .child(text(format!(":{port}{suffix}")).font(type_::LABEL).color(p.muted)),
        )
}

fn nav_item(p: Paint, s: &State, tab: Tab, key: &'static str, ic: &'static rune::Icon) -> El {
    let active = s.tab == tab;
    let title = crate::i18n::tr(p, tab.title()).into_owned();
    let mut item = row()
        .key(key)
        .role("button")
        .label(title.clone())
        .checked(active)
        .focusable(true)
        .w_full()
        .h(32.0)
        .px(8.0)
        .gap(10.0)
        .center_y()
        .radius(6.0)
        .fill(if active { p.nav_active } else { Color::TRANSPARENT })
        .hover(if active { p.nav_active } else { p.subtle })
        .on_press(move |s: &mut State| {
            s.settings_message = None;
            s.tab = tab;
            if tab == Tab::Overview {
                refresh_gateway_configs(s);
            } else if tab == Tab::Accounts && s.runtimes.is_none() {
                refresh_accounts_page(s);
            } else if tab == Tab::Chat && s.chats.is_empty() {
                refresh_chats(s);
            } else if tab == Tab::Usage && s.usage.is_none() {
                request_usage(s);
            } else if tab == Tab::Settings {
                refresh_system_proxy_state_action(s);
                if s.settings.check_updates_on_start && s.update_info.is_none() && !s.busy.update_check {
                    check_updates(s);
                }
            }
        })
        .child(
            icon(ic, 15.0)
                .color(if active { p.accent } else { p.faint })
                .a11y_hidden(),
        )
        .child(
            text(title)
                .key("label")
                .font(TextStyle::new(12.5, if active { 600.0 } else { 400.0 }))
                .color(if active { p.text } else { p.muted })
                .a11y_hidden(),
        );
    if tab == Tab::Models && !s.models.is_empty() {
        item = item.child(el().grow(1.0)).child(
            text(s.models.len().to_string())
                .font(type_::LABEL)
                .color(p.faint)
                .a11y_hidden(),
        );
    }
    item
}

fn overview_full(p: Paint, s: &State) -> El {
    let header = page_header(
        p,
        "Обзор",
        "Локальный прокси-шлюз для OpenAI и Anthropic API поверх локальных CLI.",
        Vec::new(),
    );

    let mut page = page_scroll(p).child(header);
    if let Some(err) = s.status.as_ref().and_then(|st| st.last_error.clone()) {
        page = page.child(
            message_line(p, true, &format!("Ошибка запуска: {err}")).key("overview-status-error"),
        );
    } else if let Some(err) = &s.status_error {
        page = page.child(
            message_line(p, true, &format!("Не удалось получить статус: {err}"))
                .key("overview-status-error"),
        );
    }
    page.child(overview_stats(p, s))
        .child(gateway_panel(p, s))
        .child(backends_panel(p, s))
}

fn overview_stats(p: Paint, s: &State) -> El {
    let models_count = s
        .status
        .as_ref()
        .map(|st| st.models_count as u64)
        .unwrap_or(s.models.len() as u64);
    let active_sessions = s
        .status
        .as_ref()
        .map(|st| st.active_sessions as u64)
        .unwrap_or(0);
    let u = s.usage.as_ref();
    let requests = u.map(|u| u.total_requests).unwrap_or(0);
    let measured = u.map(|u| u.measured_count).unwrap_or(0);
    let estimated = u.map(|u| u.estimated_count).unwrap_or(0);
    let avg_ms = u.map(|u| u.avg_latency_ms).unwrap_or(0.0);
    let avg_label = if avg_ms >= 1000.0 {
        format!("{:.2} s", avg_ms / 1000.0)
    } else {
        format!("{avg_ms:.0} ms")
    };
    let cost = u.map(|u| u.total_cost_usd).unwrap_or(0.0);
    let eq = u.map(|u| u.total_api_equivalent_usd).unwrap_or(0.0);
    let input = u.map(|u| u.total_input_tokens).unwrap_or(0);
    let output = u.map(|u| u.total_output_tokens).unwrap_or(0);
    let cache = u.map(|u| u.total_cache_read_tokens).unwrap_or(0);
    let en = p.lang == crate::i18n::Lang::En;
    let size_label = if en {
        format!(
            "{} {}",
            active_sessions,
            if active_sessions == 1 {
                "session"
            } else {
                "sessions"
            }
        )
    } else {
        format!(
            "{} {}",
            active_sessions,
            plural_ru(active_sessions, "сессия", "сессии", "сессий")
        )
    };
    let requests_hint = if en {
        format!("Measured {measured} · estimated {estimated} · {avg_label}")
    } else {
        format!("Измерено {measured} · оценено {estimated} · {avg_label}")
    };
    let cost_hint = if en {
        format!("API equivalent ~{}", fmt_usd(eq))
    } else {
        format!("API-эквивалент ~{}", fmt_usd(eq))
    };
    let tokens_hint = if en {
        format!(
            "Input {} · output {} · cache {}",
            fmt_count(input),
            fmt_count(output),
            fmt_count(cache)
        )
    } else {
        format!(
            "Вход {} · выход {} · кэш {}",
            fmt_count(input),
            fmt_count(output),
            fmt_count(cache)
        )
    };

    el()
        .key("overview-stats")
        .w_full()
        .gap(p.hair)
        .grid_columns(&[
            GridTrack::fr(1.0),
            GridTrack::fr(1.0),
            GridTrack::fr(1.0),
            GridTrack::fr(1.0),
        ])
        .fill(p.border)
        .radius(8.0)
        .clip_rounded(8.0)
        .child(stat_cell(
            p,
            "stat-models",
            "Моделей доступно",
            fmt_count(models_count),
            Some(size_label),
        ))
        .child(stat_cell(
            p,
            "stat-requests",
            "Запросов за 30 дней",
            fmt_count(requests),
            Some(requests_hint),
        ))
        .child(stat_cell(
            p,
            "stat-cost",
            "Расходы за 30 дней",
            fmt_usd(cost),
            Some(cost_hint),
        ))
        .child(stat_cell(
            p,
            "stat-tokens",
            "Токены",
            fmt_count(input.saturating_add(output)),
            Some(tokens_hint),
        ))
}

pub(crate) fn backends_panel(p: Paint, s: &State) -> El {
    let head = row()
        .w_full()
        .gap(12.0)
        .center_y()
        .justify_between()
        .child(card_title(p, "Бэкенды", None))
        .child(button_with_icon(
            p,
            "backends-accounts",
            "Аккаунты и CLI",
            Btn::Ghost,
            Some(&crate::icons::ACCOUNTS),
            |s| {
                s.tab = Tab::Accounts;
                refresh_accounts_page(s);
            },
        ));
    let mut body = panel(p).key("backends-panel").child(head);

    let backends = s
        .status
        .as_ref()
        .map(|st| st.backends.as_slice())
        .unwrap_or(&[]);
    if backends.is_empty() {
        let en = p.lang == crate::i18n::Lang::En;
        let hint = if let Some(err) = &s.models_error {
            if en {
                format!("Failed to load backends: {err}")
            } else {
                format!("Не удалось загрузить бэкенды: {err}")
            }
        } else if en {
            "No backends found. Start the proxy and refresh — agents start on demand."
                .to_string()
        } else {
            "Бэкенды не найдены. Запустите прокси и обновите список — агенты стартуют по запросу."
                .to_string()
        };
        body = body.child(
            text(crate::i18n::tr(p, &hint))
                .key("backends-empty")
                .font(type_::LABEL)
                .color(p.muted)
                .wrap()
                .w_full(),
        );
    } else {
        let count_style = TextStyle::new(11.0, 400.0).mono();
        for b in backends {
            let has_error = b.error.is_some();
            let (dot, state_text, state_color) = if has_error {
                (p.danger, "Ошибка", p.danger)
            } else if b.ready {
                (p.success, "Готов", p.success)
            } else if b.available {
                (p.success, "Доступен", p.muted)
            } else if b.models_count > 0 {
                (p.warning, "Ожидает", p.warning)
            } else {
                (p.faint, "Не найден", p.faint)
            };
            let kind_str = b.kind.as_str();
            let label_str = b.label.as_str();
            let key_str = b.key.as_str();
            let exe_str = b.executable.as_deref().unwrap_or("");
            let hints = [kind_str, label_str, key_str, exe_str];
            let subtitle = if has_error {
                b.error.clone().unwrap_or_default()
            } else {
                b.executable
                    .clone()
                    .filter(|e| !e.is_empty())
                    .unwrap_or_else(|| b.key.clone())
            };
            let subtitle = crate::i18n::tr(p, &subtitle).into_owned();
            let refresh_key = format!("backend-refresh-{}", b.key);
            let refresh_label = if p.lang == crate::i18n::Lang::En {
                format!("Warm up {}", b.label)
            } else {
                format!("Обновить {}", b.label)
            };
            let refresh_backend = b.key.clone();
            body = body.child(
                row()
                    .key(format!("backend-{}", b.key))
                    .w_full()
                    .min_h(42.0)
                    .px(10.0)
                    .py(6.0)
                    .gap(10.0)
                    .center_y()
                    .justify_between()
                    .radius(6.0)
                    .hover(p.subtle)
                    .child(
                        row()
                            .gap(10.0)
                            .center_y()
                            .grow(1.0)
                            .min_w(0.0)
                            .child(brand_badge(p, &hints, 18.0))
                            .child(
                                col()
                                    .gap(1.0)
                                    .grow(1.0)
                                    .min_w(0.0)
                                    .child(
                                        text(b.label.clone())
                                            .font(TextStyle::new(12.0, 500.0))
                                            .color(p.text),
                                    )
                                    .child(
                                        text(truncate_chars(&subtitle, 64))
                                            .font(type_::LABEL)
                                            .color(if has_error { p.danger } else { p.faint })
                                            .wrap(),
                                    ),
                            ),
                    )
                    .child(
                        row()
                            .gap(14.0)
                            .center_y()
                            .child(
                                text(if p.lang == crate::i18n::Lang::En {
                                    format!(
                                        "{} {}",
                                        b.models_count,
                                        if b.models_count == 1 {
                                            "model"
                                        } else {
                                            "models"
                                        }
                                    )
                                } else {
                                    format!(
                                        "{} {}",
                                        b.models_count,
                                        plural_ru(
                                            b.models_count as u64,
                                            "модель",
                                            "модели",
                                            "моделей"
                                        )
                                    )
                                })
                                .font(count_style)
                                .color(p.muted),
                            )
                            .child(
                                text(if p.lang == crate::i18n::Lang::En {
                                    format!(
                                        "{} {}",
                                        b.active_sessions,
                                        if b.active_sessions == 1 {
                                            "session"
                                        } else {
                                            "sessions"
                                        }
                                    )
                                } else {
                                    format!(
                                        "{} {}",
                                        b.active_sessions,
                                        plural_ru(
                                            b.active_sessions as u64,
                                            "сессия",
                                            "сессии",
                                            "сессий"
                                        )
                                    )
                                })
                                .font(count_style)
                                .color(p.faint),
                            )
                            .child(
                                row()
                                    .gap(5.0)
                                    .center_y()
                                    .child(el().size(6.0, 6.0).radius(3.0).fill(dot).a11y_hidden())
                                    .child(
                                        text(crate::i18n::tr(p, state_text))
                                            .font(type_::LABEL)
                                            .color(state_color),
                                    ),
                            )
                            .child(
                                el()
                                    .key(refresh_key)
                                    .role("button")
                                    .label(refresh_label)
                                    .focusable(true)
                                    .size(26.0, 26.0)
                                    .center()
                                    .radius(5.0)
                                    .hover(p.subtle)
                                    .on_press(move |s: &mut State| {
                                        warm_up_backend_action(s, refresh_backend.clone());
                                    })
                                    .child(icon(&crate::icons::REFRESH, 12.0).color(p.faint).a11y_hidden()),
                            ),
                    ),
            );
        }
    }
    body
}
