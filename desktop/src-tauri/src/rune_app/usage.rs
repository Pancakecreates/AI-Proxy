//! Usage & spend page ("Траты"): 7/30/90-day KPIs and breakdowns by account,
//! model, and day.

use ai_proxy_desktop_lib::facade::UsageBucket;
use rune::tok::{radius, type_};
use rune::{Align, Color, El, GridTrack, col, el, row, text};

use crate::common::{
    Btn, badge, button_with_icon, card_title, empty_state, page_header, page_scroll, panel,
    segmented, stat_card,
};
use crate::state::{State, request_usage};
use crate::theme::{Paint, fmt_count, fmt_usd, truncate_chars};

const RANGES: &[(&str, &str)] = &[("7", "7 дн."), ("30", "30 дн."), ("90", "90 дн.")];

fn pick_range(s: &mut State, value: &'static str) {
    if let Ok(days) = value.parse::<i64>() {
        s.usage_days = days;
        request_usage(s);
    }
}

fn bucket_table(p: Paint, title: &str, subtitle: &str, rows: &[UsageBucket], empty: &str) -> El {
    let empty = crate::i18n::tr(p, empty).into_owned();
    let mut body = col().w_full().gap(6.0);
    if rows.is_empty() {
        body = body.child(empty_state(p, &empty));
    } else {
        let en = p.lang == crate::i18n::Lang::En;
        let max_req = rows.iter().map(|r| r.requests).max().unwrap_or(1).max(1) as f32;
        for r in rows.iter().take(16) {
            let pct = (r.requests as f32 / max_req).clamp(0.03, 1.0) * 100.0;
            body = body.child(
                col()
                    .w_full()
                    .px(12.0)
                    .py(8.0)
                    .gap(5.0)
                    .radius(radius::MD)
                    .fill(p.subtle)
                    .border(p.hair, p.border)
                    .child(
                        row()
                            .w_full()
                            .gap(10.0)
                            .center_y()
                            .flex_wrap()
                            .child(
                                text(truncate_chars(&r.label, 38))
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
                            })),
                    )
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
    let daily_peak_label = if en {
        days.iter()
            .map(|d| d.input_tokens + d.output_tokens)
            .max()
            .map(|peak| format!("peak {} per day", fmt_count(peak)))
    } else {
        days.iter()
            .map(|d| d.input_tokens + d.output_tokens)
            .max()
            .map(|peak| format!("пик {} за день", fmt_count(peak)))
    };
    let mut panel_body = panel(p).child(
        row()
            .w_full()
            .center_y()
            .justify_between()
            .child(card_title(
                p,
                if en { "Tokens by day" } else { "Токены по дням" },
                Some(if en {
                    "Input and output by date"
                } else {
                    "Вход и выход по датам"
                }),
            ))
            .children(daily_peak_label.map(|label| {
                text(label).font(type_::LABEL).color(p.faint)
            })),
    );
    if days.is_empty() {
        return panel_body.child(empty_state(
            p,
            if en {
                "No requests in the selected period."
            } else {
                "За выбранный период запросов пока нет."
            },
        ));
    }
    let max_tokens = days
        .iter()
        .map(|d| d.input_tokens + d.output_tokens)
        .max()
        .unwrap_or(1)
        .max(1) as f32;
    let mut bars = row()
        .key("usage-daily-chart")
        .w_full()
        .h(128.0)
        .gap(3.0)
        .align(Align::End);
    for (i, d) in days.iter().enumerate() {
        let total = (d.input_tokens + d.output_tokens) as f32;
        let pct = (total / max_tokens).clamp(0.03, 1.0);
        let bar_h = (pct * 96.0).max(3.0);
        let show_label = range <= 30 || i % 7 == 0 || i + 1 == days.len();
        let date = d.key.rsplit('-').next().unwrap_or(&d.key).to_string();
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
                        .fill(p.accent.alpha(0.65))
                        .hover(p.accent)
                        .a11y_hidden(),
                )
                .children(show_label.then(|| {
                    text(date)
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

    let (reqs, ok, err, inp, out, cache, eq_usd, real_usd, avg_ms) = match &s.usage {
        Some(u) => (
            fmt_count(u.total_requests),
            u.success_requests,
            u.error_requests,
            fmt_count(u.total_input_tokens),
            fmt_count(u.total_output_tokens),
            fmt_count(u.total_cache_read_tokens),
            fmt_usd(u.total_api_equivalent_usd),
            fmt_usd(u.total_cost_usd),
            if u.avg_latency_ms >= 1000.0 {
                format!(
                    "{:.2} {}",
                    u.avg_latency_ms / 1000.0,
                    if en { "s" } else { "с" }
                )
            } else if en {
                format!("{:.0} ms", u.avg_latency_ms)
            } else {
                format!("{:.0} мс", u.avg_latency_ms)
            },
        ),
        None => (
            "—".into(),
            0,
            0,
            "—".into(),
            "—".into(),
            "—".into(),
            "—".into(),
            "—".into(),
            "—".into(),
        ),
    };

    let range_desc = if en {
        format!(
            "Requests, tokens and API equivalent over the last {} days.",
            s.usage_days
        )
    } else {
        format!(
            "Сводка запросов, токенов и API-эквивалента за последние {} дней.",
            s.usage_days
        )
    };
    let header = page_header(
        p,
        "Траты и использование",
        &range_desc,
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

    let stats = el()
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
            &reqs,
            Some(if en {
                format!("Success {ok} · errors {err}")
            } else {
                format!("Успешно {ok} · ошибок {err}")
            }),
        ))
        .child(stat_card(
            p,
            "usage-stat-tok",
            "Токены",
            &inp,
            Some(if en {
                format!("Output: {out} · cache: {cache}")
            } else {
                format!("Вывод: {out} · кэш: {cache}")
            }),
        ))
        .child(stat_card(
            p,
            "usage-stat-eq",
            "API-эквивалент",
            &eq_usd,
            Some(if en {
                format!("Actual: {real_usd}")
            } else {
                format!("Фактически: {real_usd}")
            }),
        ))
        .child(stat_card(
            p,
            "usage-stat-lat",
            "Средний ответ",
            &avg_ms,
            Some(match &s.usage {
                Some(u) => {
                    if en {
                        format!("Measured {} · estimated {}", u.measured_count, u.estimated_count)
                    } else {
                        format!(
                            "Измерено {} · оценено {}",
                            u.measured_count, u.estimated_count
                        )
                    }
                }
                None => if en {
                    "Across all proxied requests".to_string()
                } else {
                    "По всем проксированным запросам".to_string()
                },
            }),
        ));

    let (by_backend, by_model, by_day) = match &s.usage {
        Some(u) => (
            u.by_backend.as_slice(),
            u.by_model.as_slice(),
            u.by_day.as_slice(),
        ),
        None => (&[][..], &[][..], &[][..]),
    };
    let acu = s.usage.as_ref().map(|u| u.total_acu).unwrap_or(0.0);
    let mut page = page_scroll(p)
        .child(header)
        .child(stats)
        .children((acu > 0.0).then(|| {
            row().w_full().gap(8.0).center_y().child(badge(
                p,
                format!("ACU (Devin): {acu:.2}"),
                p.muted,
                p.subtle,
            ))
        }))
        .child(daily_chart(p, by_day, s.usage_days))
        .child(bucket_table(
            p,
            if en { "By account" } else { "По аккаунтам" },
            if en {
                "Load across accounts, local CLIs and external providers"
            } else {
                "Распределение нагрузки между аккаунтами, локальными CLI и внешними провайдерами"
            },
            by_backend,
            &if en {
                format!("No data for the last {} days.", s.usage_days)
            } else {
                format!("Данных за последние {} дней пока нет.", s.usage_days)
            },
        ))
        .child(bucket_table(
            p,
            if en { "Top models" } else { "Топ моделей" },
            &if en {
                format!("Most used models over {} days", s.usage_days)
            } else {
                format!("Самые используемые модели за {} дней", s.usage_days)
            },
            by_model,
            &if en {
                format!("No data for the last {} days.", s.usage_days)
            } else {
                format!("Данных за последние {} дней пока нет.", s.usage_days)
            },
        ));
    page = page.child(el().h(1.0).fill(Color::TRANSPARENT));
    page
}
