//! Model catalog page.

use rune::tok::{radius, type_};
use rune::{Align, El, TextStyle, col, el, row, text, text_input};

use crate::common::{
    Btn, badge, button_with_icon, message_line, page_header, page_scroll, panel,
};
use crate::icons::brand_badge;
use crate::state::{State, request_models};
use crate::theme::{Paint, plural_ru, truncate_chars};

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

    let refresh_label = if s.busy.models { "Обновление…" } else { "Обновить" };
    let header = page_header(
        p,
        "Модели",
        "Каталог моделей, доступных локальному прокси через подключённые бэкенды.",
        vec![
            badge(
                p,
                format!(
                    "{} {}",
                    filtered.len(),
                    plural_ru(filtered.len() as u64, "модель", "модели", "моделей")
                ),
                p.muted,
                p.subtle,
            ),
            button_with_icon(
                p,
                "models-refresh",
                refresh_label,
                Btn::Secondary,
                Some(&crate::icons::REFRESH),
                |s| request_models(s),
            ),
        ],
    );

    let search = text_input(&s.model_search, type_::BODY)
        .key("models-search")
        .label("Поиск по моделям")
        .placeholder("Поиск по названию, id или бэкенду…", p.faint)
        .single_line()
        .color(p.text)
        .grow(1.0)
        .h(34.0)
        .padding(9.0)
        .radius(radius::MD)
        .fill(p.subtle)
        .border(p.hair, p.border)
        .on_edit(|s: &mut State| &mut s.model_search);

    let filter_panel = panel(p).child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(search)
            .child(
                text(if s.busy.models {
                    "Загрузка…"
                } else {
                    "Фильтр применяется сразу"
                })
                .font(type_::LABEL)
                .color(p.faint),
            ),
    );

    let mut page = page_scroll(p).child(header).child(filter_panel);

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
            text(format!(
                "По запросу «{}» ничего не найдено.",
                s.model_search.text.trim()
            ))
            .font(type_::BODY)
            .color(p.muted),
        );
    } else {
        for (i, m) in filtered.iter().enumerate() {
            if i > 0 {
                list = list.child(el().w_full().h(p.hair).fill(p.border).a11y_hidden());
            }
            let mut title_row = row().gap(8.0).center_y().child(
                text(truncate_chars(&m.display_name, 44))
                    .font(TextStyle::new(12.5, 500.0))
                    .color(p.text),
            );
            title_row = title_row.child(badge(p, m.backend_label.clone(), p.muted, p.subtle));
            if m.is_free {
                title_row = title_row.child(badge(p, "Бесплатно", p.success, p.success_soft));
            }
            if m.supports_images {
                title_row = title_row.child(badge(p, "Изображения", p.muted, p.subtle));
            }
            let hints = [
                m.brand.as_str(),
                m.backend_label.as_str(),
                m.qualified_id.as_str(),
                m.backend_key.as_str(),
            ];
            let body = row()
                .gap(10.0)
                .center_y()
                .grow(1.0)
                .min_w(0.0)
                .child(brand_badge(p, &hints, 20.0))
                .child(
                    col()
                        .gap(2.0)
                        .grow(1.0)
                        .min_w(0.0)
                        .child(title_row)
                        .child(
                            text(truncate_chars(&m.qualified_id, 72))
                                .font(mono)
                                .color(p.faint)
                                .wrap(),
                        ),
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
                    .radius(6.0)
                    .hover(p.subtle)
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
                text(format!("Показано {} из {}", filtered.len(), s.models.len()))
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
