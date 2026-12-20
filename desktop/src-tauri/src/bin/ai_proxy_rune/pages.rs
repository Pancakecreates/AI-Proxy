//! Root layout: sidebar, top bar and the Overview page.

use rune::tok::{radius, type_};
use rune::{Align, Color, Cx, El, TextStyle, col, el, row, text};

use crate::common::{
    Btn, badge, button, card_title, kv_row, message_line, page_scroll, panel, stat_card,
    update_panel,
};
use crate::state::{
    APP_VERSION, State, Tab, refresh_logs_page, request_models, request_status, request_usage,
    restart_proxy, start_proxy, stop_proxy,
};
use crate::theme::{Paint, fmt_count, mask_key, paint};

pub(crate) fn view(s: &State, cx: &mut Cx<State>) -> El {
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
    let p = paint(dark, accent_key, cx.env().scale);
    let [top, right, bottom, left] = cx.safe_area();

    let content = match s.tab {
        Tab::Overview => overview_full(p, s),
        Tab::Models => crate::models::page(p, s),
        Tab::Logs => crate::logs::page(p, s),
        Tab::Settings => crate::settings::page(p, s),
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
                        .min_h(0.0)
                        .fill(p.bg)
                        .child(topbar(p, s))
                        .children(s.fatal_error.as_ref().map(|err| {
                            row().w_full().px(24.0).pt(4.0).pb(8.0).child(message_line(
                                p,
                                true,
                                &format!("Бэкенд недоступен: {err}"),
                            ))
                        }))
                        .child(content),
                ),
        )
}

fn sidebar(p: Paint, s: &State) -> El {
    col()
        .key("sidebar")
        .w(208.0)
        .h_full()
        .fill(p.sidebar)
        .px(12.0)
        .pt(10.0)
        .pb(14.0)
        .gap(4.0)
        .child(
            row()
                .key("brand")
                .h(38.0)
                .px(6.0)
                .center_y()
                .gap(10.0)
                .child(
                    el()
                        .size(30.0, 30.0)
                        .radius(radius::MD)
                        .fill(p.accent)
                        .center()
                        .shadow(1.0, 4.0, p.accent_soft)
                        .child(
                            text("AI")
                                .font(type_::LABEL)
                                .color(p.accent_fg)
                                .a11y_hidden(),
                        ),
                )
                .child(
                    col()
                        .gap(1.0)
                        .child(text("AI Proxy").font(type_::TITLE).color(p.text))
                        .child(text("Rune UI · preview").font(type_::LABEL).color(p.faint)),
                ),
        )
        .child(el().h(8.0))
        .child(nav_item(p, s, Tab::Overview, "overview-nav"))
        .child(nav_item(p, s, Tab::Models, "models-nav"))
        .child(nav_item(p, s, Tab::Logs, "logs-nav"))
        .child(nav_item(p, s, Tab::Settings, "settings-nav"))
        .child(el().grow(1.0))
        .child(
            col()
                .w_full()
                .padding(10.0)
                .gap(6.0)
                .radius(radius::MD)
                .fill(p.subtle)
                .border(p.hair, p.border)
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .center_y()
                        .child(text("AI Proxy").font(type_::LABEL).color(p.muted))
                        .child(badge(p, "Rune", p.accent, p.accent_soft)),
                )
                .child(
                    text(format!("Версия {APP_VERSION}"))
                        .font(type_::MONO_CAPTION)
                        .color(p.faint),
                )
                .child(
                    text("Предрелиз интерфейса")
                        .font(type_::LABEL)
                        .color(p.faint),
                ),
        )
}

fn nav_item(p: Paint, s: &State, tab: Tab, key: &'static str) -> El {
    let active = s.tab == tab;
    let title = tab.title();
    row()
        .key(key)
        .role("button")
        .label(title)
        .checked(active)
        .focusable(true)
        .w_full()
        .h(36.0)
        .px(10.0)
        .gap(10.0)
        .center_y()
        .radius(radius::MD)
        .fill(if active { p.accent_soft } else { Color::TRANSPARENT })
        .hover(if active { p.accent_soft } else { p.hover })
        .press(p.hover)
        .on_press(move |s: &mut State| s.tab = tab)
        .child(
            el()
                .size(6.0, 6.0)
                .radius(3.0)
                .fill(if active { p.accent } else { p.faint })
                .a11y_hidden(),
        )
        .child(
            text(title)
                .key("label")
                .font(type_::BODY)
                .color(if active { p.text } else { p.muted })
                .a11y_hidden(),
        )
}

fn topbar(p: Paint, s: &State) -> El {
    let title_style = TextStyle::new(18.0, 600.0);
    let (dot, label, label_color) = match &s.status {
        Some(st) if st.starting => (p.warning, "Запуск…".to_string(), p.warning),
        Some(st) if st.running => (p.success, "Прокси работает".to_string(), p.muted),
        Some(_) => (p.faint, "Прокси остановлен".to_string(), p.muted),
        None => (p.faint, "Подключение…".to_string(), p.muted),
    };
    row()
        .key("topbar")
        .h(56.0)
        .w_full()
        .px(24.0)
        .center_y()
        .justify_between()
        .window_drag()
        .child(
            col()
                .gap(1.0)
                .child(text(s.tab.title()).font(title_style).color(p.text))
                .child(
                    text("Локальный шлюз к AI CLI · Anthropic и OpenAI API")
                        .font(type_::LABEL)
                        .color(p.faint),
                ),
        )
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(
                    row()
                        .h(26.0)
                        .px(10.0)
                        .gap(6.0)
                        .center_y()
                        .radius(13.0)
                        .fill(p.subtle)
                        .border(p.hair, p.border)
                        .child(el().size(6.0, 6.0).radius(3.0).fill(dot).a11y_hidden())
                        .child(
                            text(label)
                                .font(type_::LABEL)
                                .color(label_color)
                                .a11y_hidden(),
                        ),
                )
                .child(button(p, "topbar-refresh", "Обновить", Btn::Ghost, refresh_current)),
        )
}

pub(crate) fn refresh_current(s: &mut State) {
    match s.tab {
        Tab::Overview => {
            request_status(s);
            request_models(s);
        }
        Tab::Models => request_models(s),
        Tab::Logs => refresh_logs_page(s),
        Tab::Settings => {
            request_status(s);
            request_usage(s);
        }
    }
}

fn overview_page(p: Paint, s: &State) -> El {
    let scroll = page_scroll(p);

    // --- Proxy control card -------------------------------------------------
    let status = s.status.as_ref();
    let running = status.is_some_and(|st| st.running);
    let starting = status.is_some_and(|st| st.starting);
    let state_title = if starting {
        "Запуск прокси…"
    } else if running {
        "Прокси работает"
    } else if status.is_some() {
        "Прокси остановлен"
    } else {
        "Подключение к ядру…"
    };
    let state_sub = if running {
        "Локальные слушатели принимают запросы от Anthropic- и OpenAI-совместимых клиентов."
    } else {
        "Запустите прокси, чтобы подключить Claude Code, Codex, OpenCode и другие клиенты."
    };

    let mut hero = panel(p).child(
        row()
            .w_full()
            .gap(14.0)
            .center_y()
            .justify_between()
            .child(
                row()
                    .gap(12.0)
                    .center_y()
                    .grow(1.0)
                    .min_w(0.0)
                    .child(
                        el()
                            .size(38.0, 38.0)
                            .radius(19.0)
                            .fill(if running { p.success_soft } else { p.subtle })
                            .center()
                            .a11y_hidden()
                            .child(
                                el()
                                    .size(10.0, 10.0)
                                    .radius(5.0)
                                    .fill(if starting {
                                        p.warning
                                    } else if running {
                                        p.success
                                    } else {
                                        p.faint
                                    })
                                    .a11y_hidden(),
                            ),
                    )
                    .child(card_title(p, state_title, Some(state_sub))),
            )
            .child(
                row()
                    .gap(8.0)
                    .center_y()
                    .children((!running).then(|| {
                        let label = if s.busy.action { "Запуск…" } else { "Запустить" };
                        button(p, "proxy-start", label, Btn::Primary, |s| start_proxy(s))
                    }))
                    .children(running.then(|| {
                        let stop_label = if s.busy.action { "Остановка…" } else { "Остановить" };
                        button(p, "proxy-stop", stop_label, Btn::Secondary, |s| stop_proxy(s))
                    }))
                    .children(running.then(|| {
                        button(p, "proxy-restart", "Перезапустить", Btn::Secondary, |s| {
                            restart_proxy(s)
                        })
                    })),
            ),
    );

    if let Some(err) = &s.action_error {
        hero = hero.child(message_line(p, true, err));
    }
    if let Some(err) = &s.status_error {
        hero = hero.child(message_line(
            p,
            true,
            &format!("Не удалось получить состояние прокси: {err}"),
        ));
    }
    if let Some(st) = status {
        if let Some(err) = &st.last_error {
            hero = hero.child(message_line(p, true, &format!("Последняя ошибка: {err}")));
        }
        let mut endpoints = col()
            .w_full()
            .gap(2.0)
            .padding(10.0)
            .radius(radius::MD)
            .fill(p.subtle)
            .border(p.hair, p.border);
        endpoints = endpoints
            .child(kv_row(
                p,
                "anthropic-url",
                "Anthropic",
                st.anthropic_url.as_deref().unwrap_or("—"),
                true,
            ))
            .child(kv_row(
                p,
                "openai-url",
                "OpenAI",
                st.openai_url.as_deref().unwrap_or("—"),
                true,
            ))
            .child(kv_row(
                p,
                "api-key",
                "API-ключ",
                &mask_key(s.settings.api_key.as_deref()),
                true,
            ));
        hero = hero.child(endpoints);
    } else {
        hero = hero.child(
            row()
                .gap(8.0)
                .center_y()
                .child(text("Ядро ещё не ответило.").font(type_::LABEL).color(p.muted))
                .child(button(p, "overview-status", "Проверить", Btn::Secondary, |s| {
                    request_status(s)
                })),
        );
    }

    scroll.child(hero).child(overview_stats(p, s))
}

fn overview_stats(p: Paint, s: &State) -> El {
    let models_count = if s.models.is_empty() {
        s.status.as_ref().map(|st| st.models_count as u64).unwrap_or(0)
    } else {
        s.models.len() as u64
    };
    let active_sessions = s
        .status
        .as_ref()
        .map(|st| st.active_sessions as u64)
        .unwrap_or(0);
    let requests = s.usage.as_ref().map(|u| u.total_requests).unwrap_or(0);
    let errors = s.usage.as_ref().map(|u| u.error_requests).unwrap_or(0);
    let backends_available = s
        .status
        .as_ref()
        .map(|st| st.backends.iter().filter(|b| b.available).count())
        .unwrap_or(0);
    let backends_total = s.status.as_ref().map(|st| st.backends.len()).unwrap_or(0);

    row()
        .key("overview-stats")
        .w_full()
        .gap(12.0)
        .child(stat_card(
            p,
            "stat-models",
            "Моделей в каталоге",
            fmt_count(models_count),
            Some(format!("Бэкендов доступно: {backends_available}/{backends_total}")),
        ))
        .child(stat_card(
            p,
            "stat-sessions",
            "Активные сессии",
            active_sessions.to_string(),
            Some("Запущенные CLI-процессы".to_string()),
        ))
        .child(stat_card(
            p,
            "stat-requests",
            "Запросов за 30 дней",
            fmt_count(requests),
            Some(format!("Успешных: {}", fmt_count(requests.saturating_sub(errors)))),
        ))
        .child(stat_card(
            p,
            "stat-errors",
            "Ошибок за 30 дней",
            fmt_count(errors),
            Some("4xx/5xx ответы API".to_string()),
        ))
}

pub(crate) fn backends_panel(p: Paint, s: &State) -> El {
    let head = row()
        .w_full()
        .gap(12.0)
        .center_y()
        .justify_between()
        .child(card_title(
            p,
            "Бэкенды",
            Some("Готовность локальных CLI и внешних провайдеров"),
        ))
        .child(button(p, "backends-refresh", "Обновить", Btn::Ghost, |s| {
            request_models(s);
            request_status(s);
        }));
    let mut body = panel(p).child(head);

    let backends = s
        .status
        .as_ref()
        .map(|st| st.backends.as_slice())
        .unwrap_or(&[]);
    if backends.is_empty() {
        let hint = if let Some(err) = &s.models_error {
            format!("Не удалось загрузить бэкенды: {err}")
        } else if let Some(err) = &s.status_error {
            format!("Не удалось получить статус: {err}")
        } else {
            "Каталог ещё не прогрет. Запустите прокси — агенты стартуют по мере запросов.".to_string()
        };
        body = body.child(text(hint).font(type_::BODY).color(p.muted).wrap());
    } else {
        for b in backends {
            let (dot, state_text, state_color) = if b.ready {
                (p.success, "Готов", p.success)
            } else if b.available {
                (p.warning, "Доступен · старт по запросу", p.warning)
            } else if b.error.is_some() {
                (p.danger, "Ошибка", p.danger)
            } else {
                (p.faint, "Недоступен", p.muted)
            };
            let mut left = col().gap(1.0).grow(1.0).min_w(0.0);
            left = left.child(
                row()
                    .gap(8.0)
                    .center_y()
                    .child(el().size(7.0, 7.0).radius(3.5).fill(dot).a11y_hidden())
                    .child(text(b.label.clone()).font(type_::BODY).color(p.text))
                    .child(text(state_text).font(type_::LABEL).color(state_color)),
            );
            if let Some(err) = &b.error {
                left = left.child(
                    text(err.clone())
                        .font(type_::LABEL)
                        .color(p.danger)
                        .wrap(),
                );
            }
            let right_style = TextStyle::new(12.0, 400.0).mono();
            body = body.child(
                row()
                    .key(format!("backend-{}", b.key))
                    .w_full()
                    .min_h(42.0)
                    .px(12.0)
                    .py(6.0)
                    .gap(12.0)
                    .center_y()
                    .justify_between()
                    .radius(radius::MD)
                    .hover(p.hover)
                    .child(left)
                    .child(
                        text(format!(
                            "{} моделей · {} сессий",
                            b.models_count, b.active_sessions
                        ))
                        .font(right_style)
                        .color(p.muted)
                        .align(Align::End),
                    ),
            );
        }
    }
    body
}

// Keep the overview page assembling update panel and backends below the stats.
pub(crate) fn overview_full(p: Paint, s: &State) -> El {
    overview_page(p, s)
        .child(backends_panel(p, s))
        .child(update_panel(p, s))
        .child(
            row()
                .gap(10.0)
                .center_y()
                .child(badge(p, "Rune UI", p.accent, p.accent_soft))
                .child(
                    text("Экспериментальный интерфейс на Rune. Прокси, настройки, логи и обновления общие с настольным приложением.")
                        .font(type_::LABEL)
                        .color(p.faint)
                        .wrap()
                        .grow(1.0),
                ),
        )
}
