//! Model catalog page.

use rune::tok::{radius, type_};
use rune::{Align, El, TextStyle, col, el, row, text, text_input};

use crate::common::{Btn, badge, button, card_title, message_line, page_scroll, panel};
use crate::state::{State, request_models};
use crate::theme::{Paint, truncate_chars};

fn format_context(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}M контекст", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{}K контекст", (tokens + 500) / 1_000)
    } else if tokens > 0 {
        format!("{tokens} контекст")
    } else {
        "контекст неизвестен".to_string()
    }
}

pub(crate) fn page(p: Paint, s: &State) -> El {
    let query = s.model_search.text.trim().to_lowercase();
    let filtered: Vec<_> = s
        .models
        .iter()
        .filter(|m| {
            query.is_empty()
                || m.display_name.to_lowercase().contains(&query)
                || m.qualified_id.to_lowercase().contains(&query)
                || m.backend_label.to_lowercase().contains(&query)
        })
        .collect();

    let search = text_input(&s.model_search, type_::BODY)
        .key("models-search")
        .label("Поиск по моделям")
        .placeholder("Поиск по названию, id или бэкенду…", p.faint)
        .color(p.text)
        .grow(1.0)
        .h(36.0)
        .padding(10.0)
        .radius(radius::MD)
        .fill(p.subtle)
        .border(p.hair, p.border);

    let head = row()
        .w_full()
        .gap(12.0)
        .center_y()
        .justify_between()
        .child(card_title(
            p,
            "Каталог моделей",
            Some("Модели, доступные локальному прокси через подключённые бэкенды"),
        ))
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(badge(
                    p,
                    format!("{} моделей", filtered.len()),
                    p.muted,
                    p.subtle,
                ))
                .child(button(p, "models-refresh", "Обновить", Btn::Secondary, |s| {
                    request_models(s)
                })),
        );

    let filter_panel = panel(p)
        .child(head)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(search)
                .child(
                    text(if s.busy.models { "Загрузка…" } else { "Фильтр применяется сразу" })
                        .font(type_::LABEL)
                        .color(p.faint),
                ),
        );

    let mut page = page_scroll(p).child(filter_panel);

    if let Some(err) = &s.models_error {
        page = page.child(message_line(
            p,
            true,
            &format!("Не удалось загрузить модели: {err}"),
        ));
    }

    let mono = TextStyle::new(12.0, 400.0).mono();
    let mut list = panel(p);
    if s.models.is_empty() {
        list = list.child(
            text(if s.busy.models {
                "Запрашиваем каталог у ядра…"
            } else {
                "Каталог пока пуст. Запустите прокси или нажмите «Обновить»: модели появятся после прогрева бэкендов."
            })
            .font(type_::BODY)
            .color(p.muted)
            .wrap()
            .w_full(),
        );
    } else if filtered.is_empty() {
        list = list.child(
            text(format!("По запросу «{}» ничего не найдено.", s.model_search.text.trim()))
                .font(type_::BODY)
                .color(p.muted),
        );
    } else {
        for (i, m) in filtered.iter().enumerate() {
            if i > 0 {
                list = list.child(el().w_full().h(p.hair).fill(p.border).a11y_hidden());
            }
            let mut title_row = row().gap(8.0).center_y().child(
                text(truncate_chars(&m.display_name, 46))
                    .font(type_::TITLE)
                    .color(p.text),
            );
            title_row = title_row.child(badge(p, m.backend_label.clone(), p.muted, p.subtle));
            if m.is_free {
                title_row = title_row.child(badge(p, "Бесплатно", p.success, p.success_soft));
            }
            if m.supports_images {
                title_row = title_row.child(badge(p, "Изображения", p.muted, p.subtle));
            }
            let body = col()
                .gap(3.0)
                .grow(1.0)
                .min_w(0.0)
                .child(title_row)
                .child(
                    text(truncate_chars(&m.qualified_id, 72))
                        .font(mono)
                        .color(p.faint)
                        .wrap(),
                );
            let right = col()
                .gap(2.0)
                .child(
                    text(format_context(m.max_input_tokens))
                        .font(type_::LABEL)
                        .color(p.muted)
                        .align(Align::End),
                )
                .child(
                    text(format!("до {}K ответа", m.max_tokens / 1000))
                        .font(type_::LABEL)
                        .color(p.faint)
                        .align(Align::End),
                );
            list = list.child(
                row()
                    .key(format!("model-{}", m.qualified_id))
                    .w_full()
                    .min_h(50.0)
                    .px(8.0)
                    .py(8.0)
                    .gap(12.0)
                    .center_y()
                    .justify_between()
                    .radius(radius::MD)
                    .hover(p.hover)
                    .child(body)
                    .child(right),
            );
        }
    }

    page.child(list).child(
        row()
            .w_full()
            .justify_between()
            .center_y()
            .child(
                text(format!(
                    "Показано {} из {}",
                    filtered.len(),
                    s.models.len()
                ))
                .font(type_::LABEL)
                .color(p.faint),
            )
            .child(
                text("Модели без бесплатного тарифа расходуют квоту выбранного бэкенда.")
                    .font(type_::LABEL)
                    .color(p.faint),
            ),
    )
}
