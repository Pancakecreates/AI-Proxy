//! Model catalog page.

use rune::tok::{radius, type_};
use rune::{Align, Color, El, TextStyle, Tx, col, el, icon, row, text, text_input};

use crate::common::{
    Btn, badge, button_with_icon, message_line, page_header, page_scroll, panel, toggle,
};
use crate::icons::brand_badge;
use crate::state::{
    State, model_is_disabled, open_chat_for_model_action, toggle_model_enabled_action,
    warm_up_backends_action,
};
use crate::theme::{Paint, plural_ru, truncate_chars};

fn format_context(p: Paint, tokens: u64) -> String {
    let en = p.lang == crate::i18n::Lang::En;
    if tokens >= 1_000_000 {
        if en {
            format!("{:.1}M context", tokens as f64 / 1_000_000.0)
        } else {
            format!("{:.1}M контекст", tokens as f64 / 1_000_000.0)
        }
    } else if tokens >= 1_000 {
        if en {
            format!("{}K context", (tokens + 500) / 1_000)
        } else {
            format!("{}K контекст", (tokens + 500) / 1_000)
        }
    } else if tokens > 0 {
        if en {
            format!("{tokens} context")
        } else {
            format!("{tokens} контекст")
        }
    } else if en {
        "context unknown".to_string()
    } else {
        "контекст неизвестен".to_string()
    }
}

fn small_button(
    p: Paint,
    key: String,
    label: &str,
    ic: &'static rune::Icon,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let raw_label: String = label.to_string();
    let label = crate::i18n::tr(p, &raw_label).into_owned();
    row()
        .key(key)
        .role("button")
        .label(label.clone())
        .focusable(true)
        .h(24.0)
        .px(7.0)
        .gap(4.0)
        .center_y()
        .radius(radius::SM)
        .fill(p.subtle)
        .hover(p.hover)
        .on_press(on_press)
        .child(icon(ic, 11.0).color(p.muted).a11y_hidden())
        .child(
            text(label)
                .font(type_::LABEL)
                .color(p.muted)
                .a11y_hidden(),
        )
}

pub(crate) fn page(p: Paint, s: &State) -> El {
    let query = s.model_search.text.trim().to_lowercase();
    let mut providers: Vec<(&str, &str)> = Vec::new();
    for m in &s.models {
        if !providers
            .iter()
            .any(|(key, _)| *key == m.backend_key.as_str())
        {
            providers.push((m.backend_key.as_str(), m.backend_label.as_str()));
        }
    }
    let filtered: Vec<_> = s
        .models
        .iter()
        .filter(|m| {
            (s.model_backend_filter == "all" || m.backend_key == s.model_backend_filter)
                && (query.is_empty()
                    || m.display_name.to_lowercase().contains(&query)
                    || m.qualified_id.to_lowercase().contains(&query)
                    || m.native_id.to_lowercase().contains(&query)
                    || m.description.to_lowercase().contains(&query)
                    || m.backend_label.to_lowercase().contains(&query)
                    || m.brand.to_lowercase().contains(&query))
        })
        .collect();

    let refresh_label = if s.warming_up || s.busy.models {
        "Обновление…"
    } else {
        "Обновить"
    };
    let description = if p.lang == crate::i18n::Lang::En {
        format!(
            "{} models from all active providers and accounts.",
            s.models.len()
        )
    } else {
        format!(
            "{} {} со всех активных провайдеров и аккаунтов.",
            s.models.len(),
            plural_ru(s.models.len() as u64, "модель", "модели", "моделей")
        )
    };
    let en = p.lang == crate::i18n::Lang::En;
    let count_label = if en {
        format!(
            "{} {}",
            filtered.len(),
            if filtered.len() == 1 { "model" } else { "models" }
        )
    } else {
        format!(
            "{} {}",
            filtered.len(),
            plural_ru(filtered.len() as u64, "модель", "модели", "моделей")
        )
    };
    let header = page_header(
        p,
        "Модели",
        &description,
        vec![
            badge(p, count_label, p.muted, p.subtle),
            button_with_icon(
                p,
                "models-refresh",
                refresh_label,
                Btn::Secondary,
                Some(&crate::icons::REFRESH),
                |s| warm_up_backends_action(s),
            ),
        ],
    );

    let search = text_input(&s.model_search, type_::BODY)
        .key("models-search")
        .label(crate::i18n::tr(p, "Поиск по моделям"))
        .placeholder(crate::i18n::tr(p, "Поиск модели или провайдера"), p.faint)
        .single_line()
        .color(p.text)
        .grow(1.0)
        .min_w(220.0)
        .h(34.0)
        .padding(9.0)
        .radius(radius::MD)
        .fill(p.subtle)
        .border(p.hair, p.border)
        .on_edit(|s: &mut State| &mut s.model_search);

    let mut chips = row().key("models-filters").flex_wrap().gap(6.0).center_y();
    let all_selected = s.model_backend_filter == "all";
    chips = chips.child(
        el()
            .key("models-filter-all")
            .role("button")
            .label(crate::i18n::tr(p, "Все провайдеры"))
            .checked(all_selected)
            .focusable(true)
            .h(26.0)
            .px(9.0)
            .center_y()
            .radius(radius::SM)
            .fill(if all_selected { p.accent_soft } else { p.subtle })
            .border(p.hair, if all_selected { p.accent.alpha(0.45) } else { p.border })
            .hover(p.hover)
            .on_press(|s: &mut State| s.model_backend_filter = "all".to_string())
            .child(
                text(if p.lang == crate::i18n::Lang::En {
                    format!("All · {}", s.models.len())
                } else {
                    format!("Все · {}", s.models.len())
                })
                    .font(type_::LABEL)
                    .color(if all_selected { p.accent } else { p.muted }),
            ),
    );
    for (key, label) in &providers {
        let selected = s.model_backend_filter == *key;
        let key_str = key.to_string();
        chips = chips.child(
            el()
                .key(format!("models-filter-{key}"))
                .role("button")
                .label(match p.lang {
                    crate::i18n::Lang::En => format!("Provider {label}"),
                    crate::i18n::Lang::Ru => format!("Провайдер {label}"),
                })
                .checked(selected)
                .focusable(true)
                .h(26.0)
                .px(9.0)
                .center_y()
                .radius(radius::SM)
                .fill(if selected { p.accent_soft } else { p.subtle })
                .border(p.hair, if selected { p.accent.alpha(0.45) } else { p.border })
                .hover(p.hover)
                .on_press(move |s: &mut State| s.model_backend_filter = key_str.clone())
                .child(
                    text((*label).to_string())
                        .font(type_::LABEL)
                        .color(if selected { p.accent } else { p.muted }),
                ),
        );
    }

    let filter_panel = panel(p)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .flex_wrap()
                .child(search)
                .child(chips),
        )
        .child(
            text(if s.warming_up || s.busy.models {
                if p.lang == crate::i18n::Lang::En {
                    "Loading and warming up backends…"
                } else {
                    "Загрузка и прогрев бэкендов…"
                }
            } else if p.lang == crate::i18n::Lang::En {
                "Search and filters apply instantly; disabled models are hidden from the proxy API."
            } else {
                "Поиск и фильтр применяются сразу; выключенные модели скрываются из API прокси."
            })
            .font(type_::LABEL)
            .color(p.faint),
        );

    let mut page = page_scroll(p).child(header).child(filter_panel);

    if let Some(err) = &s.models_error {
        let msg = if p.lang == crate::i18n::Lang::En {
            format!("Failed to load models: {err}")
        } else {
            format!("Не удалось загрузить модели: {err}")
        };
        page = page.child(message_line(p, true, &msg));
    }

    let mono = TextStyle::new(11.5, 400.0).mono();
    let mut list = panel(p).gap(0.0);
    let en = p.lang == crate::i18n::Lang::En;
    if s.models.is_empty() {
        let msg = if s.warming_up || s.busy.models {
            if en {
                "Requesting catalog from the core…"
            } else {
                "Запрашиваем каталог у ядра…"
            }
        } else if en {
            "Catalog is empty. Start the proxy or press Refresh: models appear after backends warm up."
        } else {
            "Каталог пока пуст. Запустите прокси или нажмите «Обновить»: модели появятся после прогрева бэкендов."
        };
        list = list.child(
            text(msg)
                .font(type_::BODY)
                .color(p.muted)
                .wrap()
                .w_full(),
        );
    } else if filtered.is_empty() {
        let msg = if query.is_empty() {
            if en {
                "The selected provider has no models.".to_string()
            } else {
                "У выбранного провайдера нет моделей.".to_string()
            }
        } else if en {
            format!("Nothing matches «{}».", s.model_search.text.trim())
        } else {
            format!("По запросу «{}» ничего не найдено.", s.model_search.text.trim())
        };
        list = list.child(
            text(msg)
                .font(type_::BODY)
                .color(p.muted),
        );
    } else {
        for (i, m) in filtered.iter().enumerate() {
            if i > 0 {
                list = list.child(el().w_full().h(p.hair).fill(p.border).a11y_hidden());
            }
            let disabled = model_is_disabled(&s.settings, m);
            let mut title_row = row().gap(6.0).center_y().flex_wrap().child(
                text(truncate_chars(&m.display_name, 44))
                    .font(TextStyle::new(12.5, 500.0))
                    .color(if disabled { p.muted } else { p.text }),
            );
            title_row = title_row.child(badge(p, m.backend_label.clone(), p.muted, p.subtle));
            if m.is_free {
                title_row = title_row.child(badge(p, "Бесплатно", p.success, p.success_soft));
            }
            if m.supports_images {
                title_row = title_row.child(badge(p, "Изображения", p.muted, p.subtle));
            }
            for effort in &m.supported_efforts {
                title_row = title_row.child(badge(
                    p,
                    effort.as_str().to_string(),
                    p.muted,
                    p.hover,
                ));
            }
            for speed in &m.supported_speeds {
                title_row = title_row.child(badge(
                    p,
                    speed.as_str().to_string(),
                    p.muted,
                    p.hover,
                ));
            }

            let hints = [
                m.brand.as_str(),
                m.backend_label.as_str(),
                m.qualified_id.as_str(),
                m.backend_key.as_str(),
            ];
            let mut info = col()
                .gap(2.0)
                .grow(1.0)
                .min_w(0.0)
                .child(title_row);
            if !m.description.trim().is_empty() {
                info = info.child(
                    text(truncate_chars(m.description.trim(), 140))
                        .font(type_::LABEL)
                        .color(p.faint)
                        .wrap(),
                );
            }
            let q_copy_key = format!("model-copy-id-{}", m.qualified_id);
            let copied_q = s.copied_model.as_deref() == Some(q_copy_key.as_str());
            let q_text = m.qualified_id.clone();
            let q_button = row()
                .key(format!("model-copy-id-{}", m.qualified_id))
                .role("button")
                .label(crate::i18n::tr(p, "Скопировать ID для OpenAI и Codex"))
                .focusable(true)
                .h(22.0)
                .px(5.0)
                .gap(4.0)
                .center_y()
                .radius(radius::SM)
                .hover(p.hover)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    tx.copy(q_text.clone());
                    s.copied_model = Some(format!("model-copy-id-{}", q_text));
                })
                .child(
                    icon(
                        if copied_q {
                            &crate::icons::CHECK
                        } else {
                            &crate::icons::COPY
                        },
                        11.0,
                    )
                    .color(if copied_q { p.success } else { p.faint })
                    .a11y_hidden(),
                );
            let mut ids =
                col().gap(1.0).child(row().gap(4.0).center_y().child(q_button).child(
                    text(truncate_chars(&m.qualified_id, 64))
                        .font(mono)
                        .color(p.faint)
                        .wrap(),
                ));
            if m.gateway_id != m.qualified_id {
                let g_copy_key = format!("model-copy-gateway-{}", m.qualified_id);
                let copied_g = s.copied_model.as_deref() == Some(g_copy_key.as_str());
                let g_text = m.gateway_id.clone();
                let g_key = g_copy_key.clone();
                ids = ids.child(
                    row()
                        .gap(4.0)
                        .center_y()
                        .child(
                            el()
                                .key(format!("model-copy-gateway-{}", m.qualified_id))
                                .role("button")
                                .label(crate::i18n::tr(p, "Скопировать ID для Claude Code"))
                                .focusable(true)
                                .h(22.0)
                                .px(5.0)
                                .center_y()
                                .radius(radius::SM)
                                .hover(p.hover)
                                .on_press(move |s: &mut State, tx: &mut Tx| {
                                    tx.copy(g_text.clone());
                                    s.copied_model = Some(g_key.clone());
                                })
                                .child(
                                    icon(
                                        if copied_g {
                                            &crate::icons::CHECK
                                        } else {
                                            &crate::icons::COPY
                                        },
                                        11.0,
                                    )
                                    .color(if copied_g { p.success } else { p.faint })
                                    .a11y_hidden(),
                                ),
                        )
                        .child(
                            text(truncate_chars(&m.gateway_id, 64))
                                .font(mono)
                                .color(p.faint)
                                .wrap(),
                        ),
                );
            }
            info = info.child(ids);

            let toggle_key = format!("model-toggle-{}", m.qualified_id);
            let toggle_label = if en {
                format!("Show model {}", m.display_name)
            } else {
                format!("Показывать модель {}", m.display_name)
            };
            let toggle_id = m.qualified_id.clone();
            let switch = el()
                .key(toggle_key)
                .role("switch")
                .label(toggle_label)
                .checked(!disabled)
                .focusable(true)
                .size(38.0, 22.0)
                .on_press(move |s: &mut State| toggle_model_enabled_action(s, toggle_id.clone()))
                .child(toggle(p, !disabled).a11y_hidden());
            let test_id = m.qualified_id.clone();
            let test_btn = small_button(
                p,
                format!("model-test-{}", m.qualified_id),
                "Тест",
                &crate::icons::CHAT,
                move |s: &mut State, _tx: &mut Tx| open_chat_for_model_action(s, test_id.clone()),
            );

            let max_answer = if p.lang == crate::i18n::Lang::En {
                format!("up to {}K reply", m.max_tokens / 1000)
            } else {
                format!("до {}K ответа", m.max_tokens / 1000)
            };
            let right = col()
                .gap(4.0)
                .center_y()
                .child(
                    text(format_context(p, m.max_input_tokens))
                        .font(type_::LABEL)
                        .color(p.muted)
                        .align(Align::End),
                )
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(
                            text(max_answer)
                                .font(type_::LABEL)
                                .color(p.faint),
                        )
                        .child(switch)
                        .child(test_btn),
                );

            list = list.child(
                row()
                    .key(format!("model-{}", m.qualified_id))
                    .w_full()
                    .min_h(54.0)
                    .px(8.0)
                    .py(8.0)
                    .gap(12.0)
                    .center_y()
                    .justify_between()
                    .radius(6.0)
                    .fill(if disabled { p.subtle } else { Color::TRANSPARENT })
                    .hover(p.subtle)
                    .child(brand_badge(p, &hints, 22.0))
                    .child(info)
                    .child(right),
            );
        }
    }

    page.child(list).child(
        row()
            .w_full()
            .gap(8.0)
            .justify_between()
            .center_y()
            .flex_wrap()
            .child(
                text(if p.lang == crate::i18n::Lang::En {
                    format!("Showing {} of {}", filtered.len(), s.models.len())
                } else {
                    format!("Показано {} из {}", filtered.len(), s.models.len())
                })
                .font(type_::LABEL)
                .color(p.faint),
            )
            .child(
                text(crate::i18n::tr(p, "Модели без бесплатного тарифа расходуют квоту выбранного бэкенда."))
                    .font(type_::LABEL)
                    .color(p.faint),
            ),
    )
}
