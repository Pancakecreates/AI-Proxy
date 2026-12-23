//! Usage & spend page ("Траты"): 7/30/90-day KPIs and breakdowns by account,
//! model, and day.

use ai_proxy_desktop_lib::facade::UsageBucket;
use rune::tok::{radius, type_};
use rune::{Align, Color, El, GridTrack, col, el, row, text};

use crate::common::{
    Btn, button_with_icon, card_title, empty_state, page_header, page_scroll, panel, segmented,
    stat_card,
};
use crate::icons::brand_badge;
use crate::state::{State, request_usage};
use crate::theme::{Paint, fmt_count, fmt_usd, truncate_chars};

const RANGES: &[(&str, &str)] = &[("7", "7 дн."), ("30", "30 дн."), ("90", "90 дн.")];

fn pick_range(s: &mut State, value: &'static str) {
    if let Ok(days) = value.parse::<i64>() {
        s.usage_days = days;
        request_usage(s);
    }
}

fn usd4(v: f64) -> String {
    format!("${v:.4}")
}

fn usd4_tilde(v: f64) -> String {
    format!("~${v:.4}")
}

/// Group digits the way React's `toLocaleString` does (space in RU, comma in EN).
fn group_thousands(n: u64, en: bool) -> String {
    let raw = n.to_string();
    let sep = if en { ',' } else { ' ' };
    let mut out = String::with_capacity(raw.len() + raw.len() / 3);
    for (i, ch) in raw.chars().enumerate() {
        if i > 0 && (raw.len() - i) % 3 == 0 {
            out.push(sep);
        }
        out.push(ch);
    }
    out
}

fn duration_label(ms: f64, en: bool) -> String {
    if ms >= 1000.0 {
        format!("{:.2} {}", ms / 1000.0, if en { "s" } else { "с" })
    } else if en {
        format!("{:.0} ms", ms)
    } else {
        format!("{:.0} мс", ms)
    }
}

/// Human-readable label for a backend bucket: "unknown" becomes
/// «Не маршрутизирован», `provider:account` resolves to the account's e-mail or
/// label from settings/runtimes, everything else keeps the backend label.
fn resolve_backend_label(p: Paint, s: &State, r: &UsageBucket) -> String {
    if r.key == "unknown" {
        return crate::i18n::tr(p, "Не маршрутизирован").into_owned();
    }
    if let Some((provider, id)) = r.key.split_once(':') {
        if let Some(accs) = s.settings.provider_accounts.get(provider) {
            if let Some(acc) = accs.iter().find(|a| a.id == id) {
                if let Some(email) = acc.email.as_ref().filter(|e| !e.trim().is_empty()) {
                    return email.clone();
                }
                if !acc.label.trim().is_empty() {
                    return acc.label.clone();
                }
            }
        }
        if provider == "antigravity" {
            let saved = s
                .settings
                .antigravity_accounts
                .iter()
                .find(|a| a.id == id);
            let live = s
                .runtimes
                .as_ref()
                .and_then(|rt| rt.antigravity_accounts.iter().find(|a| a.id == id));
            for acc in [saved, live].into_iter().flatten() {
                if let Some(email) = acc.email.as_ref().filter(|e| !e.trim().is_empty()) {
                    return email.clone();
                }
                if !acc.label.trim().is_empty() {
                    return acc.label.clone();
                }
            }
        }
        if matches!(provider, "ext" | "external") {
            if let Some(ext) = s.settings.external_providers.iter().find(|e| {
                e.id == id || e.display_name.eq_ignore_ascii_case(id) || e.display_name.eq_ignore_ascii_case(&r.label)
            }) {
                return ext.display_name.clone();
            }
        }
        if provider == "custom" {
            if let Some(ag) = s.acp_registry.iter().find(|a| a.id == id) {
                return ag.name.clone();
            }
            if let Some(ag) = s.settings.custom_acp_agents.iter().find(|a| a.id == id) {
                return ag.name.clone();
            }
        }
        if let Some((_, name)) = crate::logs::provider_meta(provider) {
            return name.to_string();
        }
        return format!("{provider} · {id}");
    }
    if r.label.trim().is_empty() {
        r.key.clone()
    } else {
        r.label.clone()
    }
}

fn bucket_table(
    p: Paint,
    s: &State,
    title: &str,
    subtitle: &str,
    rows: &[UsageBucket],
    empty: &str,
    show_account: bool,
) -> El {
    let empty = crate::i18n::tr(p, empty).into_owned();
    let mut body = col().w_full().gap(6.0);
    if rows.is_empty() {
        body = body.child(empty_state(p, &empty));
    } else {
        let en = p.lang == crate::i18n::Lang::En;
        let max_req = rows.iter().map(|r| r.requests).max().unwrap_or(1).max(1) as f32;
        // React renders every bucket; no 16-row cap.
        for r in rows {
            let pct = (r.requests as f32 / max_req).clamp(0.03, 1.0) * 100.0;
            let label = if show_account {
                resolve_backend_label(p, s, r)
            } else {
                r.label.clone()
            };
            let mut head = row().w_full().gap(10.0).center_y().flex_wrap();
            if show_account && r.key != "unknown" {
                head = head.child(brand_badge(
                    p,
                    &[r.key.as_str(), r.label.as_str()],
                    14.0,
                ));
            }
            head = head
                .child(
                    text(truncate_chars(&label, 60))
                        .grow(1.0)
                        .min_w(0.0)
                        .font(type_::LABEL)
                        .color(p.text),
                )
                .child(
                    text(if en {
                        format!("{} req.", fmt_count(r.requests))
                    } else {
                        format!("{} запр.", fmt_count(r.requests))
                    })
                    .font(type_::MONO_CAPTION)
                    .color(p.muted),
                )
                .child(
                    text(if en {
                        format!(
                            "{} → {} tok.",
                            fmt_count(r.input_tokens),
                            fmt_count(r.output_tokens)
                        )
                    } else {
                        format!(
                            "{} → {} ток.",
                            fmt_count(r.input_tokens),
                            fmt_count(r.output_tokens)
                        )
                    })
                    .font(type_::MONO_CAPTION)
                    .color(p.faint),
                )
                .child(
                    text(format!("~{}", fmt_usd(r.api_equivalent_usd)))
                        .font(type_::MONO_CAPTION)
                        .color(p.text),
                )
                .children((r.acu > 0.0).then(|| {
                    text(format!("{:.2} ACU", r.acu))
                        .font(type_::MONO_CAPTION)
                        .color(p.faint)
                }));
            body = body.child(
                col()
                    .w_full()
                    .px(12.0)
                    .py(8.0)
                    .gap(5.0)
                    .radius(radius::MD)
                    .fill(p.subtle)
                    .child(head)
                    .child(
                        row()
                            .w_full()
                            .h(4.0)
                            .radius(2.0)
                            .fill(p.hover)
                            .child(el().grow(pct.max(1.0)).h_full().radius(2.0).fill(p.accent))
                            .child(el().grow((100.0 - pct).max(0.0)).h_full()),
                    ),
            );
        }
    }

    panel(p)
        .child(card_title(p, title, Some(subtitle)))
        .child(body)
}

fn daily_chart(p: Paint, days: &[UsageBucket], range: i64) -> El {
    let en = p.lang == crate::i18n::Lang::En;
    let max_day_tokens = days
        .iter()
        .map(|d| d.input_tokens + d.output_tokens)
        .max()
        .unwrap_or(1)
        .max(1);
    let daily_peak_label = if en {
        format!("peak {} per day", fmt_count(max_day_tokens))
    } else {
        format!("пик {} за день", fmt_count(max_day_tokens))
    };
    let mut panel_body = panel(p).child(
        row()
            .w_full()
            .center_y()
            .justify_between()
            .child(card_title(
                p,
                "Токены по дням",
                Some("Вход и выход по датам"),
            ))
            .child(
                text(daily_peak_label)
                    .font(type_::LABEL)
                    .color(p.faint),
            ),
    );
    if days.is_empty() {
        return panel_body.child(empty_state(
            p,
            "За выбранный период запросов пока нет.",
        ));
    }
    let max_tokens = max_day_tokens as f32;
    let mut bars = row()
        .key("usage-daily-chart")
        .w_full()
        .h(128.0)
        .gap(3.0)
        .align(Align::End);
    for (i, d) in days.iter().enumerate() {
        let total = d.input_tokens + d.output_tokens;
        let pct = (total as f32 / max_tokens).clamp(0.03, 1.0);
        let bar_h = (pct * 96.0).max(3.0);
        // React shows every day's label as `label.slice(5)` (MM-DD); keep all
        // labels up to 31 columns and thin them out by 3 for 90-day charts so
        // the text stays readable instead of collapsing to single digits.
        let show_label = range <= 31 || i % 3 == 0 || i + 1 == days.len();
        let short_label: String = if d.label.len() >= 10 && d.label.chars().nth(4) == Some('-') {
            d.label.chars().skip(5).take(5).collect()
        } else if d.label.trim().is_empty() {
            d.key.clone()
        } else {
            d.label.clone()
        };
        let tooltip = if en {
            format!(
                "{}: {} tokens (${:.4} API equiv.)",
                d.label,
                group_thousands(total, en),
                d.api_equivalent_usd
            )
        } else {
            format!(
                "{}: {} токенов (${:.4} API экв.)",
                d.label,
                group_thousands(total, en),
                d.api_equivalent_usd
            )
        };
        bars = bars.child(
            col()
                .key(format!("usage-day-{}", d.key))
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .gap(4.0)
                .justify_end()
                .align(Align::Center)
                .child(
                    el()
                        .w_full()
                        .max_w(26.0)
                        .h(bar_h)
                        .radius(2.0)
                        .fill(p.accent.alpha(0.55))
                        .hover(p.accent)
                        .help(tooltip)
                        .a11y_hidden(),
                )
                .children(show_label.then(|| {
                    text(short_label)
                        .font(TextStyleMini::label())
                        .color(p.faint)
                })),
        );
    }
    panel_body = panel_body.child(bars);
    panel_body
}

struct TextStyleMini;
impl TextStyleMini {
    fn label() -> rune::TextStyle {
        rune::TextStyle::new(9.5, 400.0)
    }
}

pub(crate) fn page(p: Paint, s: &State) -> El {
    let en = p.lang == crate::i18n::Lang::En;
    let refresh_label = if s.busy.usage {
        "Обновление…"
    } else {
        "Обновить"
    };
    let range_key = s.usage_days.to_string();

    let (
        cost_value,
        cost_hint,
        eq_value,
        eq_hint,
        acu_value,
        tokens_value,
        tokens_hint,
        accuracy_value,
        accuracy_hint,
        req_hint,
        total_acu,
    ) = match &s.usage {
        Some(u) => {
            let total_tokens = u.total_input_tokens + u.total_output_tokens;
            let inp = fmt_count(u.total_input_tokens);
            let out = fmt_count(u.total_output_tokens);
            let cache = if u.total_cache_read_tokens > 0 {
                fmt_count(u.total_cache_read_tokens)
            } else {
                "—".to_string()
            };
            let think = fmt_count(u.total_thinking_tokens);
            let tokens_hint = if en {
                format!("input {inp} · output {out} · cache {cache} · reasoning {think}")
            } else {
                format!("вход {inp} · выход {out} · кеш {cache} · рассуждения {think}")
            };
            let avg = duration_label(u.avg_latency_ms, en);
            let accuracy_hint = if en {
                format!("Average response time {avg}")
            } else {
                format!("Среднее время ответа {avg}")
            };
            let req_hint = if en {
                format!("Success {} · errors {}", u.success_requests, u.error_requests)
            } else {
                format!("Успешно {} · ошибок {}", u.success_requests, u.error_requests)
            };
            (
                usd4(u.total_cost_usd),
                Some(
                    (if en {
                        "Per-token providers; subscriptions and free CLIs incur no charges"
                    } else {
                        "Провайдеры с оплатой за токен; подписки и бесплатные CLI без списаний"
                    })
                    .to_string(),
                ),
                usd4_tilde(u.total_api_equivalent_usd),
                Some(
                    (if en {
                        "Estimated equivalent at public API rates"
                    } else {
                        "Расчётный эквивалент по публичным тарифам"
                    })
                    .to_string(),
                ),
                format!("{:.2}", u.total_acu),
                fmt_count(total_tokens),
                Some(tokens_hint),
                format!("{} / {}", u.measured_count, u.total_requests),
                Some(accuracy_hint),
                Some(req_hint),
                u.total_acu,
            )
        }
        None => (
            "—".to_string(),
            Some(
                (if en {
                    "Per-token providers; subscriptions and free CLIs incur no charges"
                } else {
                    "Провайдеры с оплатой за токен; подписки и бесплатные CLI без списаний"
                })
                .to_string(),
            ),
            "—".to_string(),
            Some(
                (if en {
                    "Estimated equivalent at public API rates"
                } else {
                    "Расчётный эквивалент по публичным тарифам"
                })
                .to_string(),
            ),
            "—".to_string(),
            "—".to_string(),
            Some("—".to_string()),
            "—".to_string(),
            Some(
                if en {
                    "Average response time —".to_string()
                } else {
                    "Среднее время ответа —".to_string()
                },
            ),
            Some(
                if en {
                    "Across all proxied requests".to_string()
                } else {
                    "По всем проксированным запросам".to_string()
                },
            ),
            0.0,
        ),
    };

    let header = page_header(
        p,
        "Траты и токены",
        "Точный подсчёт из ответов CLI и оценка по символам там, где CLI не отдаёт usage.",
        vec![
            segmented(p, "usage-range", 60.0, RANGES, &range_key, pick_range),
            button_with_icon(
                p,
                "usage-refresh",
                refresh_label,
                Btn::Secondary,
                Some(&crate::icons::REFRESH),
                |s| request_usage(s),
            ),
        ],
    );

    let mut stats = el()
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
            "usage-stat-req",
            "Запросов",
            match &s.usage {
                Some(u) => fmt_count(u.total_requests),
                None => "—".to_string(),
            },
            req_hint,
        ))
        .child(stat_card(
            p,
            "usage-stat-cost",
            "Списано за токены",
            cost_value,
            cost_hint,
        ))
        .child(stat_card(
            p,
            "usage-stat-eq",
            "Оценка в ценах API",
            eq_value,
            eq_hint,
        ));
    if total_acu > 0.0 {
        stats = stats.child(stat_card(
            p,
            "usage-stat-acu",
            "ACU (Devin)",
            acu_value,
            Some(
                if en {
                    "Credits the agent reported itself"
                } else {
                    "Кредиты, о которых отчитался сам агент"
                }
                .to_string(),
            ),
        ));
    }
    stats = stats
        .child(stat_card(
            p,
            "usage-stat-tok",
            "Токены",
            tokens_value,
            tokens_hint,
        ))
        .child(stat_card(
            p,
            "usage-stat-lat",
            "Точность измерений",
            accuracy_value,
            accuracy_hint,
        ));

    let (by_backend, by_model, by_day) = match &s.usage {
        Some(u) => (
            u.by_backend.as_slice(),
            u.by_model.as_slice(),
            u.by_day.as_slice(),
        ),
        None => (&[][..], &[][..], &[][..]),
    };
    let empty_days = if en {
        format!("No data for the last {} days.", s.usage_days)
    } else {
        format!("Данных за последние {} дней пока нет.", s.usage_days)
    };
    let mut page = page_scroll(p)
        .child(header)
        .child(stats)
        .child(daily_chart(p, by_day, s.usage_days))
        .child(bucket_table(
            p,
            s,
            if en { "By account" } else { "По аккаунтам" },
            if en {
                "Load across accounts, local CLIs and external providers"
            } else {
                "Распределение нагрузки между аккаунтами, локальными CLI и внешними провайдерами"
            },
            by_backend,
            &empty_days,
            true,
        ))
        .child(bucket_table(
            p,
            s,
            if en { "Top models" } else { "Топ моделей" },
            &if en {
                format!("Most used models over {} days", s.usage_days)
            } else {
                format!("Самые используемые модели за {} дней", s.usage_days)
            },
            by_model,
            &empty_days,
            false,
        ));
    page = page.child(el().h(1.0).fill(Color::TRANSPARENT));
    page
}
