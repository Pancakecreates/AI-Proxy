//! Request history, application log and usage summary page.

use std::borrow::Cow;

use ai_proxy_desktop_lib::facade::{AppLogEntry, RequestLogEntry};
use chrono::{DateTime, Local, NaiveDateTime};
use rune::tok::{radius, type_};
use rune::{Align, Color, El, GrowthSpec, GridTrack, TextStyle, col, el, icon, row, text, text_input};

use crate::common::{
    Btn, badge, button_with_icon, error_line, message_line, page_header, page_scroll, panel,
    segmented, stat_card,
};
use crate::icons::brand_badge;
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

/// Local wall-clock time (`HH:MM:SS`) from an RFC 3339 / naive timestamp, like
/// the React view's `toLocaleTimeString`. Falls back to the raw timestamp when
/// it cannot be parsed (for example, already formatted demo strings).
fn local_time(raw: &str) -> String {
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return dt.with_timezone(&Local).format("%H:%M:%S").to_string();
    }
    for fmt in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f"] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(raw, fmt) {
            if let Some(local) = dt.and_local_timezone(Local).single() {
                return local.format("%H:%M:%S").to_string();
            }
            return dt.format("%H:%M:%S").to_string();
        }
    }
    short_time(raw)
}

/// Duration matches `formatDuration` in the React build: one decimal for
/// seconds, whole milliseconds under a second, localized units.
fn fmt_latency(p: Paint, ms: u64) -> String {
    let en = p.lang == crate::i18n::Lang::En;
    if ms >= 1000 {
        let seconds = ms as f64 / 1000.0;
        if en {
            format!("{seconds:.1}s")
        } else {
            format!("{seconds:.1} с").replace('.', ",")
        }
    } else if en {
        format!("{ms}ms")
    } else {
        format!("{ms} мс")
    }
}

/// Provider key → (brand hint, display name), mirroring `PROVIDER_META` in
/// `desktop/src/backendDisplay.ts`.
pub(crate) fn provider_meta(key: &str) -> Option<(&'static str, &'static str)> {
    Some(match key {
        "devin" => ("devin", "Devin"),
        "antigravity" => ("gemini", "Antigravity"),
        "opencode" => ("opencode", "OpenCode"),
        "grok" => ("grok", "Grok"),
        "codex" => ("openai", "Codex"),
        "copilot" => ("copilot", "GitHub Copilot"),
        "cursor" => ("cursor", "Cursor"),
        "cline" => ("cline", "Cline"),
        "mistral" => ("mistral", "Mistral Vibe"),
        "kimi" => ("kimi", "Kimi"),
        "hermes" => ("hermes", "Hermes"),
        "claude" => ("claude", "Claude Code"),
        _ => return None,
    })
}

/// Last-resort backend inference from the requested model name for rows where
/// the proxy did not record a backend key.
fn infer_backend_key_from_model(model: &str) -> Option<String> {
    let low = model.to_lowercase();
    if let Some(idx) = low.find("-acp-agy-") {
        let rest = &low[idx + "-acp-agy-".len()..];
        let id = rest.split('.').next().unwrap_or(rest);
        if !id.is_empty() {
            return Some(format!("antigravity:{id}"));
        }
    }
    if let Some(rest) = low.strip_prefix("agy-") {
        let id = rest.split('.').next().unwrap_or(rest);
        if !id.is_empty() {
            return Some(format!("antigravity:{id}"));
        }
    }
    let prefixes = [
        ("oc.", "opencode"),
        ("oc-", "opencode"),
        ("grok.", "grok"),
        ("codex.", "codex"),
        ("copilot.", "copilot"),
        ("cursor.", "cursor"),
        ("cline.", "cline"),
        ("mistral.", "mistral"),
        ("kimi.", "kimi"),
        ("hermes.", "hermes"),
    ];
    for (prefix, key) in prefixes {
        if low.starts_with(prefix) || low.contains(&format!("-acp-{prefix}")) {
            return Some(key.to_string());
        }
    }
    None
}

/// Resolved account presentation for a request row: brand hint for the icon,
/// title, optional subtitle, and whether the account was inferred from the model.
fn account_info(s: &State, r: &RequestLogEntry) -> (String, String, Option<String>, bool) {
    let inferred_key = if r.backend_key.is_none() {
        infer_backend_key_from_model(&r.model)
    } else {
        None
    };
    let inferred = r.backend_key.is_none() && inferred_key.is_some();
    let key = r
        .backend_key
        .clone()
        .or_else(|| inferred_key.clone())
        .unwrap_or_default();

    if key.is_empty() {
        if let Some(label) = r.account_label.clone().filter(|v| !v.is_empty()) {
            return ("custom".to_string(), label, None, false);
        }
        return ("custom".to_string(), "—".to_string(), None, false);
    }

    if let Some(id) = key.strip_prefix("antigravity:") {
        let title = r
            .account_label
            .clone()
            .filter(|v| !v.is_empty())
            .or_else(|| {
                s.accounts
                    .iter()
                    .find(|a| a.account_key == key)
                    .and_then(|a| a.email.clone().or_else(|| Some(a.label.clone())))
            })
            .or_else(|| {
                s.settings
                    .antigravity_accounts
                    .iter()
                    .find(|a| a.id == id)
                    .and_then(|a| a.email.clone().or_else(|| Some(a.label.clone())))
            })
            .unwrap_or_else(|| format!("Antigravity ({id})"));
        let subtitle = if title.contains("Antigravity") {
            Some(id.to_string())
        } else {
            Some(format!("Antigravity · {id}"))
        };
        return ("gemini".to_string(), title, subtitle, inferred);
    }

    if let Some(id) = key.strip_prefix("custom:") {
        let title = r
            .account_label
            .clone()
            .filter(|v| !v.is_empty())
            .or_else(|| {
                s.acp_registry
                    .iter()
                    .find(|a| a.id == id)
                    .map(|a| a.name.clone())
            })
            .unwrap_or_else(|| id.to_string());
        return ("agent".to_string(), title, Some("Custom ACP".to_string()), inferred);
    }

    if let Some((brand, name)) = provider_meta(&key) {
        let title = r
            .account_label
            .clone()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| name.to_string());
        return (brand.to_string(), title, None, inferred);
    }

    let live = s
        .status
        .as_ref()
        .and_then(|st| st.backends.iter().find(|b| b.key == key));
    let brand = live
        .map(|b| b.key.clone())
        .unwrap_or_else(|| "custom".to_string());
    let title = r
        .account_label
        .clone()
        .filter(|v| !v.is_empty())
        .or_else(|| live.map(|b| b.label.clone()))
        .unwrap_or_else(|| key.clone());
    (brand, title, None, inferred)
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
        .h(30.0)
        .padding(8.0)
        .radius(radius::MD)
        .fill(p.subtle)
        .on_edit(|s: &mut State| &mut s.log_search)
        .on_input_change(|s: &mut State, _tx: &mut rune::Tx| {
            set_logs_search(s);
        })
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
            104.0,
            LOG_TABS,
            current,
            pick_logs_tab,
        ))
        .child(search);
    if s.logs_tab == LogsTab::App {
        let level_label = LOG_LEVELS
            .iter()
            .find(|(v, _)| *v == s.log_level_filter)
            .map(|(_, l)| crate::i18n::tr(p, l).into_owned())
            .unwrap_or_else(|| "Все уровни".to_string());
        toolbar_row = toolbar_row.child(crate::common::select_trigger(
            p,
            s,
            "logs-level-select",
            "Уровень",
            level_label,
            150.0,
        ));
    }
    let copy_label = if s.copied_link == Some("logs-copy-all") {
        "Скопировано"
    } else {
        "Скопировать всё"
    };
    let copy_text = visible_logs_text(p, s);
    toolbar_row = toolbar_row.child(
        el()
            .key("logs-copy-all")
            .role("button")
            .label(copy_label)
            .focusable(true)
            .h(30.0)
            .px(10.0)
            .gap(6.0)
            .center_y()
            .radius(6.0)
            .fill(p.subtle)
            .hover(p.hover)
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                tx.copy(copy_text.clone());
                s.copied_link = Some("logs-copy-all");
            })
            .child(icon(&crate::icons::COPY, 12.0).color(p.text).a11y_hidden())
            .child(text(copy_label).font(type_::LABEL).color(p.text).a11y_hidden()),
    );
    let toolbar_hint = if s.busy.logs { Some("Загрузка…") } else { None };
    if let Some(hint) = toolbar_hint {
        toolbar_row = toolbar_row.child(
            text(crate::i18n::tr(p, hint))
                .font(type_::LABEL)
                .color(p.faint),
        );
    }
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
                || r.resolved_model
                    .as_deref()
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(&query)
                || r.path.to_lowercase().contains(&query)
                || r.backend_key
                    .as_deref()
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(&query)
                || r.account_label
                    .as_deref()
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(&query)
                || r.effort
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
    let ok = (200..400).contains(&r.status);
    let cancelled = r.status == 499;
    let expanded = s.expanded_request_id == Some(r.id);
    let (status_fg, status_bg) = if cancelled {
        (p.muted, p.hover)
    } else if ok {
        (p.success, p.success_soft)
    } else {
        (p.danger, p.danger_soft)
    };
    let en = p.lang == crate::i18n::Lang::En;
    let status_badge = badge(
        p,
        if cancelled {
            "Отменён".to_string()
        } else {
            r.status.to_string()
        },
        status_fg,
        status_bg,
    );
    let status_cell = el().w(52.0).child(status_badge);
    let model_text = truncate_chars(
        &r.resolved_model.clone().unwrap_or_else(|| r.model.clone()),
        42,
    );
    let mut model_col = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(model_text)
                .font(type_::TITLE)
                .color(p.text)
                .wrap(),
        )
        .child(
            text(format!(
                "{} {} · {} · {}",
                r.method,
                truncate_chars(&r.path, 34),
                r.protocol,
                local_time(&r.created_at)
            ))
            .font(mono)
            .color(p.faint)
            .wrap(),
        );
    if let Some(backend) = &r.backend_key {
        model_col = model_col.child(
            text(truncate_chars(backend, 28))
                .font(type_::MONO_CAPTION)
                .color(p.faint)
                .wrap(),
        );
    }
    if let Some(err) = &r.error {
        model_col = model_col.child(
            text(truncate_chars(err, 90))
                .font(type_::LABEL)
                .color(if cancelled { p.muted } else { p.danger })
                .wrap(),
        );
    }
    if r.resolved_model.is_some() && r.resolved_model.as_deref() != Some(r.model.as_str()) {
        let requested = if en {
            format!("Requested: {}", r.model)
        } else {
            format!("Запрошено: {}", r.model)
        };
        model_col = model_col.child(
            text(requested)
                .font(type_::MONO_CAPTION)
                .color(p.faint),
        );
    }

    let (acc_brand, acc_title, acc_subtitle, acc_inferred) = account_info(s, r);
    let mut account_cell = col().w(190.0).gap(1.0);
    if acc_title == "—" {
        account_cell = account_cell.child(text("—").font(type_::LABEL).color(p.faint));
    } else {
        let hints = [
            acc_brand.as_str(),
            acc_title.as_str(),
            r.backend_key.as_deref().unwrap_or(""),
            r.model.as_str(),
        ];
        let display_title = if acc_inferred {
            format!("~ {acc_title}")
        } else {
            acc_title.clone()
        };
        account_cell = account_cell.child(
            row()
                .w_full()
                .gap(5.0)
                .center_y()
                .child(brand_badge(p, &hints, 14.0))
                .child(
                    text(truncate_chars(&display_title, 24))
                        .grow(1.0)
                        .min_w(0.0)
                        .font(type_::LABEL)
                        .color(if acc_inferred { p.muted } else { p.text })
                        .truncate(),
                ),
        );
        if let Some(sub) = acc_subtitle.as_deref().filter(|v| !v.is_empty()) {
            account_cell = account_cell.child(
                text(truncate_chars(sub, 26))
                    .font(type_::MONO_CAPTION)
                    .color(p.faint)
                    .truncate(),
            );
        }
    }

    let tok = if en { "tok." } else { "ток." };
    let tokens_text = if r.input_tokens > 0 || r.output_tokens > 0 {
        format!(
            "{} → {} {tok}",
            fmt_count(r.input_tokens),
            fmt_count(r.output_tokens)
        )
    } else {
        "—".to_string()
    };
    let tokens_cell = col().w(170.0).align(Align::End).child(
        text(tokens_text)
            .font(mono)
            .color(if r.input_tokens > 0 || r.output_tokens > 0 { p.muted } else { p.faint })
            .align(Align::End),
    );
    let latency_cell = col().w(64.0).align(Align::End).child(
        text(fmt_latency(p, r.latency_ms))
            .font(type_::LABEL)
            .color(p.muted)
            .align(Align::End),
    );
    let (cost_text, cost_color) = if r.cost_usd > 0.0 {
        (format!("${:.4}", r.cost_usd), p.text)
    } else if r.api_equivalent_usd > 0.0 {
        (format!("~{}", fmt_usd(r.api_equivalent_usd)), p.faint)
    } else {
        ("—".to_string(), p.faint)
    };
    let cost_cell = col().w(72.0).align(Align::End).child(
        text(cost_text)
            .font(type_::LABEL)
            .color(cost_color)
            .align(Align::End),
    );

    let content = row()
        .w_full()
        .min_h(54.0)
        .px(8.0)
        .py(8.0)
        .gap(12.0)
        .center_y()
        .radius(radius::MD)
        .hover(p.hover)
        .child(status_cell)
        .child(model_col)
        .child(account_cell)
        .child(tokens_cell)
        .child(latency_cell)
        .child(cost_cell)
        .child(copy_row_button(
            p,
            format!("request-copy-{}", r.id),
            "Скопировать запрос",
            request_copy_text(r),
        ));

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
        let account_detail = if acc_title == "—" {
            "—".to_string()
        } else {
            let mut parts = vec![acc_title.clone()];
            if let Some(sub) = acc_subtitle.as_deref().filter(|v| !v.is_empty()) {
                parts.push(sub.to_string());
            }
            if let Some(bk) = r.backend_key.as_deref().filter(|v| !v.is_empty()) {
                if acc_brand != bk && !acc_title.contains(bk) {
                    parts.push(bk.to_string());
                }
            }
            parts.join(" · ")
        };
        let mut details = col()
            .key(format!("request-details-{}", r.id))
            .w_full()
            .gap(8.0)
            .px(10.0)
            .py(9.0)
            .radius(radius::MD)
            .fill(p.bg)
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
                    .child(detail_item(p, "Аккаунт", &account_detail))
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
            text(local_time(&l.created_at))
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
                    text(l.message.clone())
                        .font(type_::BODY)
                        .color(p.text)
                        .wrap(),
                ),
        )
        .child(copy_row_button(
            p,
            format!("app-log-copy-{}", l.id),
            "Скопировать строку",
            format!(
                "{} {} {} {}",
                local_time(&l.created_at),
                l.level.to_uppercase(),
                l.source,
                l.message
            ),
        ));
    if with_separator {
        col()
            .w_full()
            .child(el().w_full().h(p.hair).fill(p.border).a11y_hidden())
            .child(content)
    } else {
        col().w_full().child(content)
    }
}


fn visible_logs_text(p: Paint, s: &State) -> String {
    let query = s.log_search.text.trim().to_lowercase();
    let mut out = String::new();
    match s.logs_tab {
        LogsTab::Requests => {
            for r in &s.request_logs {
                let text = format!(
                    "{} {}",
                    r.model,
                    r.resolved_model.as_deref().unwrap_or("")
                )
                .to_lowercase();
                if !query.is_empty() && !text.contains(&query) {
                    continue;
                }
                out.push_str(&format!(
                    "{} {} {} {} {}ms {} -> {} tok {}\n",
                    local_time(&r.created_at),
                    r.status,
                    r.method,
                    r.path,
                    r.latency_ms,
                    fmt_count(r.input_tokens),
                    fmt_count(r.output_tokens),
                    r.resolved_model.clone().unwrap_or_else(|| r.model.clone())
                ));
            }
        }
        LogsTab::App => {
            for l in &s.app_logs {
                let text = format!("{} {}", l.source, l.message).to_lowercase();
                if !query.is_empty() && !text.contains(&query) {
                    continue;
                }
                out.push_str(&format!(
                    "{} {} {} {}\n",
                    local_time(&l.created_at),
                    l.level.to_uppercase(),
                    l.source,
                    l.message
                ));
            }
        }
    }
    let _ = p;
    out
}

/// Root-level dropdown list for the open Logs select.
pub(crate) fn select_overlay(p: Paint, s: &State) -> Vec<El> {
    if s.open_select.as_deref() != Some("logs-level-select") {
        return Vec::new();
    }
    let current_label = LOG_LEVELS
        .iter()
        .find(|(v, _)| *v == s.log_level_filter)
        .map(|(_, l)| crate::i18n::tr(p, l).into_owned())
        .unwrap_or_else(|| "Все уровни".to_string());
    let current_value = s.log_level_filter.clone();
    let options = LOG_LEVELS
        .iter()
        .map(|(v, l)| ((*v).to_string(), crate::i18n::tr(p, l).into_owned()))
        .collect();
    let _ = current_label;
    let menu = crate::common::select_menu(
        p,
        "logs-level-select",
        "logs-level-select-menu",
        150.0,
        options,
        &current_value,
        std::rc::Rc::new(|s: &mut State, value: &str| {
            s.log_level_filter = value.to_string();
            request_logs(s);
        }),
    );
    let scrim = el()
        .key("logs-select-scrim")
        .w_full()
        .h_full()
        .anchored_backdrop("logs-level-select")
        .on_press(|s: &mut State| s.open_select = None);
    vec![scrim, menu]
}

fn copy_row_button(p: Paint, key: String, label: &str, text: String) -> El {
    el()
        .key(key)
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .size(24.0, 24.0)
        .center()
        .radius(radius::SM)
        .hover(p.hover)
        .on_press(move |_s: &mut State, tx: &mut rune::Tx| {
            tx.copy(text.clone());
        })
        .child(icon(&crate::icons::COPY, 11.0).color(p.faint).a11y_hidden())
}

fn request_copy_text(r: &RequestLogEntry) -> String {
    format!(
        "{} {} {} {} {}ms {} -> {} tok {}",
        local_time(&r.created_at),
        r.status,
        r.method,
        r.path,
        r.latency_ms,
        r.input_tokens,
        r.output_tokens,
        r.resolved_model.clone().unwrap_or_else(|| r.model.clone())
    )
}
