//! Usage & spend page ("Траты"): 30-day KPIs and breakdowns by backend,
//! model, and day.

use ai_proxy_desktop_lib::facade::UsageBucket;
use rune::tok::{radius, type_};
use rune::{El, GridTrack, col, el, row, text};

use crate::common::{
    Btn, button_with_icon, card_title, empty_state, page_header, page_scroll, panel, stat_card,
};
use crate::state::{State, request_usage};
use crate::theme::{Paint, fmt_count, fmt_usd, truncate_chars};

fn bucket_table(p: Paint, title: &str, subtitle: &str, rows: &[UsageBucket]) -> El {
    let mut body = col().w_full().gap(6.0);
    if rows.is_empty() {
        body = body.child(empty_state(p, "Данных за последние 30 дней пока нет."));
    } else {
        let max_req = rows.iter().map(|r| r.requests).max().unwrap_or(1).max(1) as f32;
        for r in rows.iter().take(12) {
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
                            .child(
                                text(truncate_chars(&r.label, 38))
                                    .grow(1.0)
                                    .min_w(0.0)
                                    .font(type_::LABEL)
                                    .color(p.text),
                            )
                            .child(
                                text(format!("{} запр.", fmt_count(r.requests)))
                                    .font(type_::MONO_CAPTION)
                                    .color(p.muted),
                            )
                            .child(
                                text(format!(
                                    "{} → {} ток.",
                                    fmt_count(r.input_tokens),
                                    fmt_count(r.output_tokens)
                                ))
                                .font(type_::MONO_CAPTION)
                                .color(p.faint),
                            )
                            .child(
                                text(fmt_usd(r.api_equivalent_usd))
                                    .w(68.0)
                                    .font(type_::MONO_CAPTION)
                                    .color(p.text),
                            ),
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

pub(crate) fn page(p: Paint, s: &State) -> El {
    let refresh_label = if s.busy.usage {
        "Обновление…"
    } else {
        "Обновить"
    };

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
                format!("{:.2} с", u.avg_latency_ms / 1000.0)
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

    let header = page_header(
        p,
        "Траты и использование",
        "Сводка запросов, токенов и API-эквивалента за последние 30 дней.",
        vec![button_with_icon(
            p,
            "usage-refresh",
            refresh_label,
            Btn::Secondary,
            Some(&crate::icons::REFRESH),
            |s| request_usage(s),
        )],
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
            Some(format!("Успешно {ok} · ошибок {err}")),
        ))
        .child(stat_card(
            p,
            "usage-stat-tok",
            "Токены",
            &inp,
            Some(format!("Вывод: {out} · кэш: {cache}")),
        ))
        .child(stat_card(
            p,
            "usage-stat-eq",
            "API-эквивалент",
            &eq_usd,
            Some(format!("Фактически: {real_usd}")),
        ))
        .child(stat_card(
            p,
            "usage-stat-lat",
            "Средний ответ",
            &avg_ms,
            Some("По всем проксированным запросам".to_string()),
        ));

    let (by_backend, by_model, by_day) = match &s.usage {
        Some(u) => (
            u.by_backend.as_slice(),
            u.by_model.as_slice(),
            u.by_day.as_slice(),
        ),
        None => (&[][..], &[][..], &[][..]),
    };

    page_scroll(p)
        .child(header)
        .child(stats)
        .child(bucket_table(
            p,
            "По бэкендам",
            "Распределение нагрузки между локальными CLI и внешними провайдерами",
            by_backend,
        ))
        .child(bucket_table(
            p,
            "По моделям",
            "Самые используемые модели за 30 дней",
            by_model,
        ))
        .child(bucket_table(
            p,
            "По дням",
            "Активность по датам",
            by_day,
        ))
}
