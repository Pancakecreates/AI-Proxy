//! Request history, application log and usage summary page.

use std::borrow::Cow;

use ai_proxy_desktop_lib::facade::{AppLogEntry, RequestLogEntry};
use rune::tok::{radius, type_};
use rune::{Align, Color, El, GrowthSpec, GridTrack, TextStyle, col, el, row, text, text_input};

use crate::common::{
    Btn, badge, button_with_icon, error_line, message_line, page_header, page_scroll, panel,
    segmented, stat_card,
};
use crate::state::{
    LogsTab, State, clear_current_logs, refresh_logs_page, request_logs, select_logs_tab,
    set_logs_search,
};
use crate::theme::{Paint, fmt_count, fmt_usd, short_time, truncate_chars};

const LOG_TABS: &[(&str, &str)] = &[("requests", "Запросы"), ("app", "Приложение")];
const LOG_LEVELS: &[(&str, &str)] = &[
    ("all", "Все уровни"),
    ("info", "Info"),
    ("warn", "Warn"),
    ("error", "Error"),
    ("debug", "Debug"),
];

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
    let en = p.lang == crate::i18n::Lang::En;
    let stats = el()
        .key("usage-stats")
        .w_full()
        .gap(12.0)
        .grid_columns(&[
            GridTrack::fr(1.0),
            GridTrack::fr(1.0),
            GridTrack::fr(1.0),
            GridTrack::fr(1.0),
        ])
        .child(stat_card(
            p,
            "usage-requests",
            "Запросов за 30 дней",
            fmt_count(u.map(|u| u.total_requests).unwrap_or(0)),
            Some(if en {
                format!(
                    "Success {} · errors {}",
                    u.map(|u| u.success_requests).unwrap_or(0),
                    u.map(|u| u.error_requests).unwrap_or(0)
                )
            } else {
                format!(
                    "Успешно {} · ошибок {}",
                    u.map(|u| u.success_requests).unwrap_or(0),
                    u.map(|u| u.error_requests).unwrap_or(0)
                )
            }),
        ))
        .child(stat_card(
            p,
            "usage-input",
            "Токенов на вход",
            fmt_count(u.map(|u| u.total_input_tokens).unwrap_or(0)),
            Some(if en {
                format!(
                    "Output: {} · cache: {}",
                    fmt_count(u.map(|u| u.total_output_tokens).unwrap_or(0)),
                    fmt_count(u.map(|u| u.total_cache_read_tokens).unwrap_or(0))
                )
            } else {
                format!(
                    "Вывод: {} · кэш: {}",
                    fmt_count(u.map(|u| u.total_output_tokens).unwrap_or(0)),
                    fmt_count(u.map(|u| u.total_cache_read_tokens).unwrap_or(0))
                )
            }),
        ))
        .child(stat_card(
            p,
            "usage-cost",
            "API-эквивалент",
            fmt_usd(u.map(|u| u.total_api_equivalent_usd).unwrap_or(0.0)),
            Some(if en {
                format!(
                    "Actual: {}",
                    fmt_usd(u.map(|u| u.total_cost_usd).unwrap_or(0.0))
                )
            } else {
                format!(
                    "Фактически потрачено: {}",
                    fmt_usd(u.map(|u| u.total_cost_usd).unwrap_or(0.0))
                )
            }),
        ))
        .child(stat_card(
            p,
            "usage-latency",
            "Средний ответ",
            format!(
                "{:.2} {}",
                u.map(|u| u.avg_latency_ms).unwrap_or(0.0) / 1000.0,
                if en { "s" } else { "с" }
            ),
            Some(if en {
                format!(
                    "Measured: {} · estimated: {}",
                    u.map(|u| u.measured_count).unwrap_or(0),
                    u.map(|u| u.estimated_count).unwrap_or(0)
                )
            } else {
                format!(
                    "Измерено: {} · оценено: {}",
                    u.map(|u| u.measured_count).unwrap_or(0),
                    u.map(|u| u.estimated_count).unwrap_or(0)
                )
            }),
        ));

    // --- Toolbar ------------------------------------------------------------
    let current = if s.logs_tab == LogsTab::Requests {
        "requests"
    } else {
        "app"
    };
    let search = text_input(&s.log_search, type_::BODY)
        .key("logs-search")
        .label(crate::i18n::tr(p, "Поиск по журналу"))
        .placeholder(crate::i18n::tr(p, "Поиск по модели, пути или тексту…"), p.faint)
        .single_line()
        .color(p.text)
        .grow(1.0)
        .h(34.0)
        .padding(9.0)
        .radius(radius::MD)
        .fill(p.subtle)
        .border(p.hair, p.border)
        .on_edit(|s: &mut State| &mut s.log_search)
        .on_submit(|s: &mut State, tx: &mut rune::Tx| {
            set_logs_search(s);
            tx.instant();
        });

    let clear_label = if s.confirm_clear_logs {
        "Нажмите ещё раз"
    } else {
        "Очистить"
    };
    let clear_btn = button_with_icon(p, "logs-clear", clear_label, Btn::Danger, Some(&crate::icons::TRASH), |s| {
        if s.confirm_clear_logs {
            clear_current_logs(s);
        } else {
            s.confirm_clear_logs = true;
        }
    });
    let refresh_btn = button_with_icon(p, "logs-refresh", "Обновить", Btn::Secondary, Some(&crate::icons::REFRESH), |s| {
        refresh_logs_page(s)
    });
    let header = page_header(
        p,
        "Логи",
        "История запросов к локальному прокси, события приложения и расходы за 30 дней.",
        vec![refresh_btn, clear_btn],
    );

    let mut toolbar_row = row()
        .w_full()
        .gap(10.0)
        .center_y()
        .flex_wrap()
        .child(segmented(
            p,
            "logs-tabs",
            92.0,
            LOG_TABS,
            current,
            pick_logs_tab,
        ))
        .child(search);
    if s.logs_tab == LogsTab::App {
        let mut levels = row().gap(4.0).center_y();
        for (value, label) in LOG_LEVELS.iter().copied() {
            let selected = s.log_level_filter == value;
            let value_string = value.to_string();
            levels = levels.child(
                el()
                    .key(format!("logs-level-{value}"))
                    .role("button")
                    .label(format!("Уровень {label}"))
                    .checked(selected)
                    .focusable(true)
                    .h(26.0)
                    .px(8.0)
                    .center_y()
                    .radius(radius::SM)
                    .fill(if selected { p.accent_soft } else { p.subtle })
                    .border(
                        p.hair,
                        if selected {
                            p.accent.alpha(0.45)
                        } else {
                            p.border
                        },
                    )
                    .hover(p.hover)
                    .on_press(move |s: &mut State| {
                        s.log_level_filter = value_string.clone();
                        request_logs(s);
                    })
                    .child(
                        text(label)
                            .font(type_::LABEL)
                            .color(if selected { p.accent } else { p.muted }),
                    ),
            );
        }
        toolbar_row = toolbar_row.child(levels);
    }
    let toolbar_hint = if s.busy.logs {
        "Загрузка…"
    } else if s.logs_tab == LogsTab::Requests {
        "Enter — обновить выборку"
    } else {
        "Автообновление каждые 5 с"
    };
    toolbar_row = toolbar_row.child(
        text(crate::i18n::tr(p, toolbar_hint))
        .font(type_::LABEL)
        .color(p.faint),
    );
    let toolbar = panel(p).child(toolbar_row);

    let mut page = scroll.child(header).child(stats).child(toolbar);
    if let Some(err) = &s.logs_error {
        let msg = if p.lang == crate::i18n::Lang::En {
            format!("Failed to load logs: {err}")
        } else {
            format!("Не удалось загрузить журнал: {err}")
        };
        page = page.child(error_line(p, &msg));
    }

    let mut list = panel(p);
    match s.logs_tab {
        LogsTab::Requests => list = request_log_rows(p, s, list),
        LogsTab::App => list = app_log_rows(p, s, list),
    }
    page.child(list)
}

fn request_log_rows(p: Paint, s: &State, list: El) -> El {
    let query = s.log_search.text.trim().to_lowercase();
    let indexes: Vec<usize> = s
        .request_logs
        .iter()
        .enumerate()
        .filter_map(|(index, r)| {
            (query.is_empty()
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
                    .contains(&query))
            .then_some(index)
        })
        .collect();

    if indexes.is_empty() {
        let msg = if s.busy.logs {
            "Загружаем историю запросов…"
        } else if query.is_empty() {
            "Запросов пока нет. Запустите прокси и отправьте первый запрос из клиента."
        } else {
            "По этому запросу записей нет."
        };
        return list.child(
            text(crate::i18n::tr(p, msg))
            .key("request-logs-empty")
            .font(type_::BODY)
            .color(p.muted)
            .wrap()
            .w_full(),
        );
    }

    let count = indexes.len();
    let key_indexes = indexes.clone();
    let row_indexes = indexes;
    list.child(
        col()
            .key("request-log-rows")
            .w_full()
            .growth(GrowthSpec::default())
            .virtual_rows(
                count,
                76.0,
                move |s: &State, i| {
                    let key = key_indexes
                        .get(i)
                        .and_then(|index| s.request_logs.get(*index))
                        .map(|r| format!("request-{}", r.id))
                        .unwrap_or_else(|| format!("request-missing-{i}"));
                    Cow::Owned(key)
                },
                move |s: &State, i| {
                    let Some(index) = row_indexes.get(i).copied() else {
                        return el();
                    };
                    let Some(r) = s.request_logs.get(index) else {
                        return el();
                    };
                    request_log_row(p, s, r, i > 0)
                },
            ),
    )
}

fn detail_item(p: Paint, label: &str, value: &str) -> El {
    let label = crate::i18n::tr(p, label).into_owned();
    let value = crate::i18n::tr(p, value).into_owned();
    col()
        .gap(1.0)
        .min_w(120.0)
        .max_w(300.0)
        .child(
            text(label)
                .font(type_::LABEL)
                .color(p.faint),
        )
        .child(
            text(value)
                .font(type_::MONO_CAPTION)
                .color(p.text)
                .wrap(),
        )
}

fn preview_block(p: Paint, label: &str, body: &str) -> El {
    let label = crate::i18n::tr(p, label).into_owned();
    col()
        .w_full()
        .gap(3.0)
        .child(
            text(label)
                .font(type_::LABEL)
                .color(p.faint),
        )
        .child(
            col()
                .w_full()
                .px(9.0)
                .py(7.0)
                .radius(radius::SM)
                .fill(p.subtle)
                .border(p.hair, p.border)
                .child(
                    text(body.to_string())
                        .font(TextStyle::new(11.0, 400.0))
                        .color(p.muted)
                        .wrap(),
                ),
        )
}

fn request_log_row(p: Paint, s: &State, r: &RequestLogEntry, with_separator: bool) -> El {
    let mono = TextStyle::new(12.0, 400.0).mono();
    let ok = r.status < 400;
    let cancelled = r.status == 499;
    let expanded = s.expanded_request_id == Some(r.id);
    let (status_fg, status_bg) = if cancelled {
        (p.muted, p.hover)
    } else if ok {
        (p.success, p.success_soft)
    } else {
        (p.danger, p.danger_soft)
    };
    let mut top = row()
        .gap(8.0)
        .center_y()
        .child(badge(
            p,
            if cancelled {
                "499".to_string()
            } else {
                r.status.to_string()
            },
            status_fg,
            status_bg,
        ))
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
    if let Some(effort) = &r.effort {
        top = top.child(badge(p, effort.clone(), p.muted, p.hover));
    }
    let mut left = col()
        .gap(3.0)
        .grow(1.0)
        .min_w(0.0)
        .child(top)
        .child(
            text(format!(
                "{} {} · {} · {}",
                r.method,
                truncate_chars(&r.path, 50),
                r.protocol,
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
                .color(if cancelled { p.muted } else { p.danger })
                .wrap(),
        );
    }
    if r.resolved_model.is_some() && r.resolved_model.as_deref() != Some(r.model.as_str()) {
        let requested = if p.lang == crate::i18n::Lang::En {
            format!("Requested: {}", r.model)
        } else {
            format!("Запрошено: {}", r.model)
        };
        left = left.child(
            text(requested)
                .font(type_::MONO_CAPTION)
                .color(p.faint),
        );
    }

    let mut right = col().gap(2.0).child(
        text(fmt_latency(r.latency_ms))
            .font(type_::LABEL)
            .color(p.muted)
            .align(Align::End),
    );
    if r.input_tokens > 0 || r.output_tokens > 0 {
        let tok = if p.lang == crate::i18n::Lang::En { "tok." } else { "ток." };
        right = right.child(
            text(format!(
                "{} → {} {tok}",
                fmt_count(r.input_tokens),
                fmt_count(r.output_tokens)
            ))
            .font(mono)
            .color(p.faint)
            .align(Align::End),
        );
    }
    if r.cost_usd > 0.0 {
        right = right.child(
            text(format!("${:.4}", r.cost_usd))
                .font(type_::LABEL)
                .color(p.text)
                .align(Align::End),
        );
    } else if r.api_equivalent_usd > 0.0 {
        right = right.child(
            text(format!("~{}", fmt_usd(r.api_equivalent_usd)))
                .font(type_::LABEL)
                .color(p.faint)
                .align(Align::End),
        );
    }

    let content = row()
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
        .child(right);

    let request_id = r.id;
    let row_label = if p.lang == crate::i18n::Lang::En {
        format!(
            "Request {} {} {}",
            r.status,
            r.resolved_model.as_deref().unwrap_or(&r.model),
            if expanded { "collapse" } else { "details" }
        )
    } else {
        format!(
            "Запрос {} {} {}",
            r.status,
            r.resolved_model.as_deref().unwrap_or(&r.model),
            if expanded { "свернуть" } else { "подробнее" }
        )
    };
    let mut block = col()
        .key(format!("request-{}", r.id))
        .w_full()
        .role("button")
        .label(row_label)
        .checked(expanded)
        .focusable(true)
        .on_press(move |s: &mut State| {
            s.expanded_request_id = if s.expanded_request_id == Some(request_id) {
                None
            } else {
                Some(request_id)
            };
        });
    if with_separator {
        block = block.child(el().w_full().h(p.hair).fill(p.border).a11y_hidden());
    }
    block = block.child(content);
    if expanded {
        let mut details = col()
            .key(format!("request-details-{}", r.id))
            .w_full()
            .gap(8.0)
            .px(10.0)
            .py(9.0)
            .radius(radius::MD)
            .fill(p.bg)
            .border(p.hair, p.border)
            .child(
                row()
                    .w_full()
                    .gap(10.0)
                    .flex_wrap()
                    .child(detail_item(
                        p,
                        "Запрошено",
                        &r.model,
                    ))
                    .child(detail_item(
                        p,
                        "Исполнено",
                        r.resolved_model.as_deref().unwrap_or("—"),
                    ))
                    .child(detail_item(
                        p,
                        "Бэкенд",
                        r.backend_key.as_deref().unwrap_or("—"),
                    ))
                    .child(detail_item(
                        p,
                        "Аккаунт",
                        r.account_label.as_deref().unwrap_or("—"),
                    ))
                    .child(detail_item(
                        p,
                        "Усилие",
                        r.effort.as_deref().unwrap_or("—"),
                    ))
                    .child(detail_item(p, "Протокол", &r.protocol))
                    .child(detail_item(p, "ID запроса", &r.request_id))
                    .child(detail_item(
                        p,
                        "Токены",
                        if r.usage_source == "measured" {
                            "измерены"
                        } else {
                            "оценка"
                        },
                    ))
                    .child(detail_item(
                        p,
                        "Кеш прочитан",
                        &r.cache_read_tokens.to_string(),
                    ))
                    .child(detail_item(
                        p,
                        "Рассуждения",
                        &r.thinking_tokens.to_string(),
                    ))
                    .child(detail_item(
                        p,
                        "Списано",
                        &if r.cost_usd > 0.0 {
                            format!("${:.5}", r.cost_usd)
                        } else {
                            "неизвестно".to_string()
                        },
                    ))
                    .child(detail_item(
                        p,
                        "Эквивалент API",
                        &format!("~{}", fmt_usd(r.api_equivalent_usd)),
                    )),
            );
        if let Some(err) = &r.error {
            details = details.child(message_line(
                p,
                !cancelled,
                err,
            ));
        }
        if let Some(prompt) = &r.prompt_preview {
            details = details.child(preview_block(p, "Запрос", prompt));
        }
        if let Some(resp) = &r.response_preview {
            details = details.child(preview_block(p, "Ответ", resp));
        }
        block = block.child(details);
    }
    block
}

fn app_log_rows(p: Paint, s: &State, list: El) -> El {
    let query = s.log_search.text.trim().to_lowercase();
    let level_filter = s.log_level_filter.as_str();
    let indexes: Vec<usize> = s
        .app_logs
        .iter()
        .enumerate()
        .filter_map(|(index, l)| {
            ((level_filter == "all" || l.level.eq_ignore_ascii_case(level_filter))
                && (query.is_empty()
                    || l.message.to_lowercase().contains(&query)
                    || l.source.to_lowercase().contains(&query)
                    || l.level.to_lowercase().contains(&query)))
            .then_some(index)
        })
        .collect();
    if indexes.is_empty() {
        let msg = if s.busy.logs {
            "Загружаем журнал приложения…"
        } else if query.is_empty() {
            "Событий пока нет."
        } else {
            "По этому запросу записей нет."
        };
        return list.child(
            text(crate::i18n::tr(p, msg))
            .key("app-logs-empty")
            .font(type_::BODY)
            .color(p.muted)
            .wrap()
            .w_full(),
        );
    }

    let count = indexes.len();
    let key_indexes = indexes.clone();
    let row_indexes = indexes;
    list.child(
        col()
            .key("app-log-rows")
            .w_full()
            .growth(GrowthSpec::default())
            .virtual_rows(
                count,
                58.0,
                move |s: &State, i| {
                    let key = key_indexes
                        .get(i)
                        .and_then(|index| s.app_logs.get(*index))
                        .map(|l| format!("app-log-{}", l.id))
                        .unwrap_or_else(|| format!("app-log-missing-{i}"));
                    Cow::Owned(key)
                },
                move |s: &State, i| {
                    let Some(index) = row_indexes.get(i).copied() else {
                        return el();
                    };
                    let Some(l) = s.app_logs.get(index) else {
                        return el();
                    };
                    app_log_row(p, l, i > 0)
                },
            ),
    )
}

fn app_log_row(p: Paint, l: &AppLogEntry, with_separator: bool) -> El {
    let mono = TextStyle::new(12.0, 400.0).mono();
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
    let content = row()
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
        );
    if with_separator {
        col()
            .w_full()
            .child(el().w_full().h(p.hair).fill(p.border).a11y_hidden())
            .child(content)
    } else {
        col().w_full().child(content)
    }
}
