//! Request history, application log and usage summary page.

use rune::tok::{radius, type_};
use rune::{Align, Color, El, TextStyle, col, el, row, text, text_input};

use crate::common::{
    Btn, badge, button, card_title, error_line, page_scroll, panel, segmented, stat_card,
};
use crate::state::{
    LogsTab, State, clear_current_logs, refresh_logs_page, select_logs_tab, set_logs_search,
};
use crate::theme::{Paint, fmt_count, fmt_usd, short_time, truncate_chars};

const LOG_TABS: &[(&str, &str)] = &[("requests", "Запросы"), ("app", "Приложение")];

fn pick_logs_tab(s: &mut State, value: &'static str) {
    select_logs_tab(
        s,
        if value == "app" {
            LogsTab::App
        } else {
            LogsTab::Requests
        },
    );
}

fn fmt_latency(ms: u64) -> String {
    if ms >= 1000 {
        format!("{:.2} s", ms as f64 / 1000.0)
    } else {
        format!("{ms} ms")
    }
}

fn level_color(p: Paint, level: &str) -> Color {
    match level.to_lowercase().as_str() {
        "error" => p.danger,
        "warn" | "warning" => p.warning,
        "debug" | "trace" => p.faint,
        _ => p.success,
    }
}

pub(crate) fn page(p: Paint, s: &State) -> El {
    let scroll = page_scroll(p);

    // --- Usage summary ------------------------------------------------------
    let u = s.usage.as_ref();
    let stats = row()
        .key("usage-stats")
        .w_full()
        .gap(12.0)
        .child(stat_card(
            p,
            "usage-requests",
            "Запросов за 30 дней",
            fmt_count(u.map(|u| u.total_requests).unwrap_or(0)),
            Some(format!(
                "Успешно {} · ошибок {}",
                u.map(|u| u.success_requests).unwrap_or(0),
                u.map(|u| u.error_requests).unwrap_or(0)
            )),
        ))
        .child(stat_card(
            p,
            "usage-input",
            "Токенов на вход",
            fmt_count(u.map(|u| u.total_input_tokens).unwrap_or(0)),
            Some(format!(
                "Вывод: {} · кэш: {}",
                fmt_count(u.map(|u| u.total_output_tokens).unwrap_or(0)),
                fmt_count(u.map(|u| u.total_cache_read_tokens).unwrap_or(0))
            )),
        ))
        .child(stat_card(
            p,
            "usage-cost",
            "API-эквивалент",
            fmt_usd(u.map(|u| u.total_api_equivalent_usd).unwrap_or(0.0)),
            Some(format!(
                "Фактически потрачено: {}",
                fmt_usd(u.map(|u| u.total_cost_usd).unwrap_or(0.0))
            )),
        ))
        .child(stat_card(
            p,
            "usage-latency",
            "Средний ответ",
            format!(
                "{:.2} s",
                u.map(|u| u.avg_latency_ms).unwrap_or(0.0) / 1000.0
            ),
            Some(format!(
                "Измерено: {} · оценено: {}",
                u.map(|u| u.measured_count).unwrap_or(0),
                u.map(|u| u.estimated_count).unwrap_or(0)
            )),
        ));

    // --- Toolbar ------------------------------------------------------------
    let current = if s.logs_tab == LogsTab::Requests {
        "requests"
    } else {
        "app"
    };
    let search = text_input(&s.log_search, type_::BODY)
        .key("logs-search")
        .label("Поиск по журналу")
        .placeholder("Поиск по модели, пути или тексту…", p.faint)
        .color(p.text)
        .grow(1.0)
        .h(34.0)
        .padding(9.0)
        .radius(radius::MD)
        .fill(p.subtle)
        .border(p.hair, p.border)
        .on_submit(|s: &mut State, tx: &mut rune::Tx| {
            set_logs_search(s);
            tx.instant();
        });

    let clear_btn = button(p, "logs-clear", "Очистить", Btn::Danger, |s| {
        clear_current_logs(s)
    });
    let refresh_btn = button(p, "logs-refresh", "Обновить", Btn::Secondary, |s| {
        refresh_logs_page(s)
    });

    let toolbar = panel(p)
        .child(
            row()
                .w_full()
                .gap(12.0)
                .center_y()
                .justify_between()
                .child(card_title(
                    p,
                    "Журнал",
                    Some(match s.logs_tab {
                        LogsTab::Requests => "История запросов к локальному прокси",
                        LogsTab::App => "События приложения: HTTP-сервер, роутер, квоты и обновления",
                    }),
                ))
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(segmented(
                            p,
                            "logs-tabs",
                            92.0,
                            LOG_TABS,
                            current,
                            pick_logs_tab,
                        ))
                        .child(refresh_btn)
                        .child(clear_btn),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(search)
                .child(
                    text(if s.busy.logs {
                        "Загрузка…"
                    } else {
                        "Enter — обновить выборку"
                    })
                    .font(type_::LABEL)
                    .color(p.faint),
                ),
        );

    let mut page = scroll.child(stats).child(toolbar);
    if let Some(err) = &s.logs_error {
        page = page.child(error_line(p, &format!("Не удалось загрузить журнал: {err}")));
    }

    let mut list = panel(p);
    match s.logs_tab {
        LogsTab::Requests => list = request_log_rows(p, s, list),
        LogsTab::App => list = app_log_rows(p, s, list),
    }
    page.child(list)
}

fn request_log_rows(p: Paint, s: &State, mut list: El) -> El {
    let query = s.log_search.text.trim().to_lowercase();
    let rows: Vec<_> = s
        .request_logs
        .iter()
        .filter(|r| {
            query.is_empty()
                || r.model.to_lowercase().contains(&query)
                || r.path.to_lowercase().contains(&query)
                || r.backend_key
                    .as_deref()
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(&query)
                || r.error
                    .as_deref()
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(&query)
        })
        .collect();

    if rows.is_empty() {
        return list.child(
            text(if s.busy.logs {
                "Загружаем историю запросов…"
            } else if query.is_empty() {
                "Запросов пока нет. Запустите прокси и отправьте первый запрос из клиента."
            } else {
                "По этому запросу записей нет."
            })
            .font(type_::BODY)
            .color(p.muted)
            .wrap()
            .w_full(),
        );
    }

    let mono = TextStyle::new(12.0, 400.0).mono();
    for (i, r) in rows.iter().enumerate() {
        if i > 0 {
            list = list.child(el().w_full().h(p.hair).fill(p.border).a11y_hidden());
        }
        let ok = r.status < 400;
        let (status_fg, status_bg) = if ok {
            (p.success, p.success_soft)
        } else {
            (p.danger, p.danger_soft)
        };
        let mut top = row()
            .gap(8.0)
            .center_y()
            .child(badge(p, r.status.to_string(), status_fg, status_bg))
            .child(
                text(truncate_chars(
                    &r.resolved_model.clone().unwrap_or_else(|| r.model.clone()),
                    44,
                ))
                .font(type_::TITLE)
                .color(p.text),
            );
        if let Some(backend) = &r.backend_key {
            top = top.child(badge(p, truncate_chars(backend, 18), p.muted, p.subtle));
        }
        let mut left = col()
            .gap(3.0)
            .grow(1.0)
            .min_w(0.0)
            .child(top)
            .child(
                text(format!(
                    "{} {} · {}",
                    r.method,
                    truncate_chars(&r.path, 50),
                    short_time(&r.created_at)
                ))
                .font(mono)
                .color(p.faint)
                .wrap(),
            );
        if let Some(err) = &r.error {
            left = left.child(
                text(truncate_chars(err, 120))
                    .font(type_::LABEL)
                    .color(p.danger)
                    .wrap(),
            );
        }

        let mut right = col().gap(2.0).child(
            text(fmt_latency(r.latency_ms))
                .font(type_::LABEL)
                .color(p.muted)
                .align(Align::End),
        );
        if r.input_tokens > 0 || r.output_tokens > 0 {
            right = right.child(
                text(format!(
                    "{} → {} ток.",
                    fmt_count(r.input_tokens),
                    fmt_count(r.output_tokens)
                ))
                .font(mono)
                .color(p.faint)
                .align(Align::End),
            );
        }
        if r.api_equivalent_usd > 0.0 {
            right = right.child(
                text(fmt_usd(r.api_equivalent_usd))
                    .font(type_::LABEL)
                    .color(p.faint)
                    .align(Align::End),
            );
        }

        list = list.child(
            row()
                .key(format!("request-{}", r.id))
                .w_full()
                .min_h(54.0)
                .px(8.0)
                .py(8.0)
                .gap(12.0)
                .center_y()
                .justify_between()
                .radius(radius::MD)
                .hover(p.hover)
                .child(left)
                .child(right),
        );
    }
    list
}

fn app_log_rows(p: Paint, s: &State, mut list: El) -> El {
    let query = s.log_search.text.trim().to_lowercase();
    let rows: Vec<_> = s
        .app_logs
        .iter()
        .filter(|l| {
            query.is_empty()
                || l.message.to_lowercase().contains(&query)
                || l.source.to_lowercase().contains(&query)
                || l.level.to_lowercase().contains(&query)
        })
        .collect();
    if rows.is_empty() {
        return list.child(
            text(if s.busy.logs {
                "Загружаем журнал приложения…"
            } else if query.is_empty() {
                "Событий пока нет."
            } else {
                "По этому запросу записей нет."
            })
            .font(type_::BODY)
            .color(p.muted)
            .wrap()
            .w_full(),
        );
    }
    let mono = TextStyle::new(12.0, 400.0).mono();
    for (i, l) in rows.iter().enumerate() {
        if i > 0 {
            list = list.child(el().w_full().h(p.hair).fill(p.border).a11y_hidden());
        }
        let color = level_color(p, &l.level);
        let top = row()
            .gap(8.0)
            .center_y()
            .child(
                el()
                    .size(7.0, 7.0)
                    .radius(3.5)
                    .fill(color)
                    .a11y_hidden(),
            )
            .child(
                text(l.source.clone())
                    .font(type_::LABEL)
                    .color(color),
            )
            .child(badge(p, l.level.to_uppercase(), color, p.subtle))
            .child(
                text(short_time(&l.created_at))
                    .font(mono)
                    .color(p.faint),
            );
        list = list.child(
            row()
                .key(format!("app-log-{}", l.id))
                .w_full()
                .px(8.0)
                .py(8.0)
                .gap(10.0)
                .radius(radius::MD)
                .hover(p.hover)
                .child(
                    el()
                        .w(2.0)
                        .h(30.0)
                        .radius(1.0)
                        .fill(color)
                        .a11y_hidden(),
                )
                .child(
                    col()
                        .gap(3.0)
                        .grow(1.0)
                        .min_w(0.0)
                        .child(top)
                        .child(
                            text(truncate_chars(&l.message, 260))
                                .font(type_::BODY)
                                .color(p.text)
                                .wrap(),
                        ),
                ),
        );
    }
    list
}
