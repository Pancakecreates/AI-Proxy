//! Playground page: SQLite-backed conversations sent through the local
//! router with model, effort, protocol and system-prompt controls.

use rune::tok::{radius, type_};
use rune::{Align, Color, El, ScrollSpec, TextStyle, Tx, col, el, icon, row, text, text_input};

use ai_proxy_desktop_lib::facade::ChatMessageRecord;

use crate::common::{
    Btn, badge, button_with_icon, card_title, empty_state, message_line, page_header, panel,
    segmented,
};
use crate::icons::brand_badge;
use crate::state::{
    State, create_chat_action, cycle_chat_effort_action, default_chat_model, delete_chat_action,
    persist_chat_meta, select_chat_action, send_chat_action, set_chat_model_action,
    set_chat_protocol_action, stop_chat_generation_action, toggle_chat_thinking,
};
use crate::theme::{Paint, fmt_count, fmt_usd, short_time, truncate_chars};

const PROTOCOLS: &[(&str, &str)] = &[("anthropic", "Anthropic"), ("openai", "OpenAI")];

fn pick_protocol(s: &mut State, value: &'static str) {
    set_chat_protocol_action(s, value);
}

fn effort_label(level: &str) -> &'static str {
    match level {
        "none" => "Выкл",
        "minimal" => "Минимальное",
        "low" => "Низкое",
        "medium" => "Среднее",
        "high" => "Высокое",
        "xhigh" => "Очень высокое",
        "max" => "Максимум",
        _ => "По умолчанию",
    }
}

fn fmt_latency(ms: u64, en: bool) -> String {
    if ms >= 1000 {
        format!("{:.2} {}", ms as f64 / 1000.0, if en { "s" } else { "с" })
    } else {
        format!("{ms} {}", if en { "ms" } else { "мс" })
    }
}

fn history_panel(p: Paint, s: &State) -> El {
    let mut list = col()
        .key("chat-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(4.0)
        .scroll(ScrollSpec::default());
    if s.chats.is_empty() {
        list = list.child(empty_state(
            p,
            "Нет сохранённых чатов. Напишите сообщение или нажмите «Новый».",
        ));
    } else {
        for c in &s.chats {
            let selected = s.active_chat_id.as_deref() == Some(c.id.as_str());
            let confirming_delete = s.confirm_delete_chat.as_deref() == Some(c.id.as_str());
            let cid = c.id.clone();
            let cid_del = c.id.clone();
            let select_button = el()
                .key(format!("chat-item-{}", c.id))
                .role("button")
                .label(c.title.clone())
                .checked(selected)
                .focusable(true)
                .grow(1.0)
                .min_w(0.0)
                .px(8.0)
                .py(7.0)
                .radius(radius::SM)
                .hover(p.hover)
                .on_press(move |s: &mut State| select_chat_action(s, cid.clone()))
                .child(
                    col()
                        .w_full()
                        .gap(2.0)
                        .child(
                            text(truncate_chars(&c.title, 30))
                                .font(type_::LABEL)
                                .color(if selected { p.accent } else { p.text }),
                        )
                        .child(
                            text(if p.lang == crate::i18n::Lang::En {
                                truncate_chars(
                                    &format!("{} · {} msgs", c.model_id, c.message_count),
                                    32,
                                )
                            } else {
                                truncate_chars(
                                    &format!("{} · {} сообщ.", c.model_id, c.message_count),
                                    32,
                                )
                            })
                            .font(type_::MONO_CAPTION)
                            .color(p.faint),
                        ),
                );
            let delete_button = el()
                .key(format!("chat-del-{}", c.id))
                .role("button")
                .label(if confirming_delete {
                    if p.lang == crate::i18n::Lang::En {
                        "Confirm chat deletion"
                    } else {
                        "Подтвердить удаление чата"
                    }
                } else if p.lang == crate::i18n::Lang::En {
                    "Delete chat"
                } else {
                    "Удалить чат"
                })
                .checked(confirming_delete)
                .focusable(true)
                .size(24.0, 24.0)
                .radius(radius::SM)
                .center()
                .fill(if confirming_delete {
                    p.danger_soft
                } else {
                    Color::TRANSPARENT
                })
                .hover(p.danger_soft)
                .on_press(move |s: &mut State| {
                    if s.confirm_delete_chat.as_deref() == Some(cid_del.as_str()) {
                        delete_chat_action(s, cid_del.clone());
                    } else {
                        s.confirm_delete_chat = Some(cid_del.clone());
                    }
                })
                .child(
                    icon(&crate::icons::TRASH, 12.0)
                        .color(if confirming_delete { p.danger } else { p.faint })
                        .a11y_hidden(),
                );
            list = list.child(
                row()
                    .key(format!("chat-row-{}", c.id))
                    .w_full()
                    .gap(2.0)
                    .center_y()
                    .radius(radius::MD)
                    .fill(if selected { p.accent_soft } else { p.subtle })
                    .border(p.hair, if selected { p.accent.alpha(0.45) } else { p.border })
                    .padding(3.0)
                    .child(select_button)
                    .child(delete_button),
            );
        }
    }

    panel(p)
        .key("chat-history-panel")
        .w(246.0)
        .h_full()
        .min_h(0.0)
        .gap(10.0)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .gap(8.0)
                .child(card_title(p, "Чаты", Some("История в SQLite")))
                .child(button_with_icon(
                    p,
                    "chat-new",
                    "Новый",
                    Btn::Primary,
                    Some(&crate::icons::PLUS),
                    |s| create_chat_action(s),
                )),
        )
        .child(list)
}

fn model_picker(p: Paint, s: &State) -> El {
    let query = s.chat_model_search.text.trim().to_lowercase();
    let models: Vec<_> = s
        .models
        .iter()
        .filter(|m| {
            query.is_empty()
                || m.display_name.to_lowercase().contains(&query)
                || m.qualified_id.to_lowercase().contains(&query)
                || m.backend_label.to_lowercase().contains(&query)
        })
        .collect();
    let search = text_input(&s.chat_model_search, type_::BODY)
        .key("chat-model-search")
        .label(crate::i18n::tr(p, "Поиск модели"))
        .placeholder(crate::i18n::tr(p, "Поиск модели…"), p.faint)
        .single_line()
        .color(p.text)
        .w_full()
        .h(30.0)
        .padding(7.0)
        .radius(radius::SM)
        .fill(p.bg)
        .border(p.hair, p.border)
        .on_edit(|s: &mut State| &mut s.chat_model_search);
    let mut list = col()
        .key("chat-model-options")
        .w_full()
        .max_h(190.0)
        .gap(2.0)
        .scroll(ScrollSpec::default());
    if models.is_empty() {
        list = list.child(
            text(crate::i18n::tr(p, "Модели не найдены."))
                .font(type_::LABEL)
                .color(p.muted)
                .px(4.0)
                .py(6.0),
        );
    } else {
        for m in models.into_iter().take(80) {
            let selected = s.chat_model == m.qualified_id;
            let qualified = m.qualified_id.clone();
            let hints = [
                m.brand.as_str(),
                m.backend_label.as_str(),
                m.qualified_id.as_str(),
                m.backend_key.as_str(),
            ];
            list = list.child(
                row()
                    .key(format!("chat-model-option-{}", m.qualified_id))
                    .role("button")
                    .label(m.display_name.clone())
                    .checked(selected)
                    .focusable(true)
                    .w_full()
                    .h(30.0)
                    .px(6.0)
                    .gap(8.0)
                    .center_y()
                    .radius(radius::SM)
                    .fill(if selected { p.accent_soft } else { Color::TRANSPARENT })
                    .hover(p.hover)
                    .on_press(move |s: &mut State| set_chat_model_action(s, qualified.clone()))
                    .child(brand_badge(p, &hints, 15.0))
                    .child(
                        text(truncate_chars(&m.display_name, 34))
                            .grow(1.0)
                            .min_w(0.0)
                            .font(type_::LABEL)
                            .color(p.text),
                    )
                    .child(badge(p, m.backend_label.clone(), p.muted, p.subtle)),
            );
        }
    }
    col()
        .key("chat-model-picker")
        .w_full()
        .gap(6.0)
        .padding(8.0)
        .radius(radius::MD)
        .fill(p.subtle)
        .border(p.hair, p.border)
        .child(search)
        .child(list)
}

fn message_card(p: Paint, s: &State, m: &ChatMessageRecord) -> El {
    let is_user = m.role == "user";
    if is_user {
        return row().w_full().justify_end().child(
            col()
                .max_w(560.0)
                .px(12.0)
                .py(9.0)
                .radius(radius::MD)
                .fill(p.accent_soft)
                .border(p.hair, p.accent.alpha(0.35))
                .child(
                    text(m.content.clone())
                        .font(type_::BODY)
                        .color(p.text)
                        .wrap(),
                )
                .child(
                    text(short_time(&m.created_at))
                        .font(type_::MONO_CAPTION)
                        .color(p.faint)
                        .align(Align::End),
                ),
        );
    }
    let thinking_open = s
        .chat_open_thinking
        .get(&m.id)
        .copied()
        .unwrap_or(s.settings.show_thinking_in_chat);
    let mut card = col()
        .key(format!("chat-msg-{}", m.id))
        .w_full()
        .px(12.0)
        .py(9.0)
        .gap(6.0)
        .radius(radius::MD)
        .fill(p.subtle)
        .border(p.hair, p.border)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(badge(p, "Модель".to_string(), p.muted, p.hover))
                .children(
                    m.model_id
                        .as_ref()
                        .map(|mid| text(mid.clone()).font(type_::MONO_CAPTION).color(p.faint)),
                )
                .child(el().grow(1.0))
                .child(
                    text(short_time(&m.created_at))
                        .font(type_::MONO_CAPTION)
                        .color(p.faint),
                ),
        );
    if !m.thinking.trim().is_empty() {
        let mid = m.id.clone();
            let thinking_label = match (p.lang == crate::i18n::Lang::En, thinking_open) {
                (true, true) => "▾ Thinking",
                (true, false) => "▸ Thinking",
                (false, true) => "▾ Ход мыслей",
                (false, false) => "▸ Ход мыслей",
            };
            card = card.child(
            row()
                .key(format!("chat-thinking-{}", m.id))
                .role("button")
                .label(crate::i18n::tr(p, "Ход мыслей"))
                .checked(thinking_open)
                .focusable(true)
                .px(4.0)
                .py(2.0)
                .radius(radius::SM)
                .hover(p.hover)
                .on_press(move |s: &mut State| toggle_chat_thinking(s, &mid))
                .child(
                    text(thinking_label)
                    .font(type_::LABEL)
                    .color(p.muted),
                ),
        );
        if thinking_open {
            card = card.child(
                col()
                    .w_full()
                    .px(9.0)
                    .py(7.0)
                    .radius(radius::SM)
                    .fill(p.bg)
                    .border(p.hair, p.border)
                    .child(
                        text(m.thinking.clone())
                            .font(TextStyle::new(11.0, 400.0))
                            .color(p.muted)
                            .wrap(),
                    ),
            );
        }
    }
    card = card.child(
        text(m.content.clone())
            .font(type_::BODY)
            .color(p.text)
            .wrap(),
    );
    let mut meta = row().w_full().gap(10.0).center_y().flex_wrap();
    meta = meta
        .child(
            text(format!(
                "{} {}",
                fmt_count(m.input_tokens),
                if p.lang == crate::i18n::Lang::En {
                    "in"
                } else {
                    "вх."
                }
            ))
            .font(type_::MONO_CAPTION)
            .color(p.faint),
        )
        .child(
            text(format!(
                "{} {}",
                fmt_count(m.output_tokens),
                if p.lang == crate::i18n::Lang::En {
                    "out"
                } else {
                    "исх."
                }
            ))
            .font(type_::MONO_CAPTION)
            .color(p.faint),
        )
        .child(
            text(if m.usage_source == "measured" {
                crate::i18n::tr(p, "точно")
            } else {
                crate::i18n::tr(p, "оценка")
            })
            .font(type_::MONO_CAPTION)
            .color(p.faint),
        )
        .child(
            text(fmt_latency(m.latency_ms, p.lang == crate::i18n::Lang::En))
                .font(type_::MONO_CAPTION)
                .color(p.faint),
        );
    if m.cost_usd > 0.0 {
        meta = meta.child(
            text(fmt_usd(m.cost_usd))
                .font(type_::MONO_CAPTION)
                .color(p.faint),
        );
    }
    card.child(meta)
}

fn conversation_panel(p: Paint, s: &State) -> El {
    let active_chat = s
        .active_chat_id
        .as_deref()
        .and_then(|id| s.chats.iter().find(|c| c.id == id));
    let model_id = default_chat_model(s);
    let selected_model = s
        .models
        .iter()
        .find(|m| m.qualified_id == model_id || m.gateway_id == model_id || m.native_id == model_id);
    let model_label = selected_model
        .map(|m| m.display_name.clone())
        .unwrap_or_else(|| model_id.clone());
    let hints = [
        selected_model.map(|m| m.brand.as_str()).unwrap_or("devin"),
        selected_model.map(|m| m.backend_key.as_str()).unwrap_or(""),
        selected_model.map(|m| m.qualified_id.as_str()).unwrap_or(model_id.as_str()),
    ];

    let mut toolbar = row().w_full().gap(6.0).center_y();
    toolbar = toolbar.child(
        row()
            .key("chat-model-toggle")
            .role("button")
            .label(if p.lang == crate::i18n::Lang::En {
                format!("Model: {model_label}")
            } else {
                format!("Модель: {model_label}")
            })
            .checked(s.chat_picker_open)
            .focusable(true)
            .grow(1.0)
            .min_w(0.0)
            .h(30.0)
            .px(8.0)
            .gap(7.0)
            .center_y()
            .radius(radius::MD)
            .fill(p.subtle)
            .border(p.hair, p.border)
            .hover(p.hover)
            .on_press(|s: &mut State| s.chat_picker_open = !s.chat_picker_open)
            .child(brand_badge(p, &hints, 15.0))
            .child(
                text(truncate_chars(&model_label, 36))
                    .grow(1.0)
                    .min_w(0.0)
                    .font(type_::LABEL)
                    .color(p.text)
                    .truncate(),
            ),
    );
        let effort_text = crate::i18n::tr(p, effort_label(&s.chat_effort)).into_owned();
        let effort_a11y = if p.lang == crate::i18n::Lang::En {
            format!("Effort: {effort_text}")
        } else {
            format!("Усилие: {effort_text}")
        };
        let effort_button = el()
                .key("chat-effort-cycle")
                .role("button")
                .label(effort_a11y)
                .focusable(true)
                .h(30.0)
                .px(8.0)
                .center_y()
                .radius(radius::MD)
                .fill(p.subtle)
                .border(p.hair, p.border)
                .hover(p.hover)
                .on_press(|s: &mut State| cycle_chat_effort_action(s))
                .child(
                    text(effort_text)
                        .font(type_::LABEL)
                        .color(p.text)
                        .a11y_hidden(),
                );
    toolbar = toolbar
        .child(effort_button)
        .child(segmented(
            p,
            "chat-protocol",
            66.0,
            PROTOCOLS,
            if s.chat_protocol.is_empty() {
                "anthropic"
            } else {
                &s.chat_protocol
            },
            pick_protocol,
        ))
        .child(
            el()
                .key("chat-system-toggle")
                .role("button")
                .label(crate::i18n::tr(p, "Системный промпт"))
                .checked(s.chat_show_system)
                .focusable(true)
                .size(30.0, 30.0)
                .radius(radius::MD)
                .center()
                .fill(if s.chat_show_system { p.accent_soft } else { p.subtle })
                .border(p.hair, p.border)
                .hover(p.hover)
                .on_press(|s: &mut State| {
                    s.chat_show_system = !s.chat_show_system;
                    if !s.chat_show_system {
                        persist_chat_meta(s);
                    }
                })
                .child(
                    icon(&crate::icons::SPARK, 13.0)
                        .color(if s.chat_show_system { p.accent } else { p.muted })
                        .a11y_hidden(),
                ),
        );

    let mut right = col().w_full().gap(8.0).grow(1.0).min_w(0.0).min_h(0.0);
    right = right.child(toolbar);
    if s.chat_picker_open {
        right = right.child(model_picker(p, s));
    }
    if s.chat_show_system {
        let prompt_input = text_input(&s.chat_system_prompt, type_::BODY)
            .key("chat-system-input")
            .label(crate::i18n::tr(p, "Системный промпт"))
            .placeholder(crate::i18n::tr(p, "Системные инструкции для этого плейграунда…"), p.faint)
            .color(p.text)
            .w_full()
            .min_h(56.0)
            .max_h(130.0)
            .padding(9.0)
            .radius(radius::MD)
            .fill(p.subtle)
            .border(p.hair, p.border)
            .on_edit(|s: &mut State| &mut s.chat_system_prompt);
        right = right.child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(prompt_input)
                .child(button_with_icon(
                    p,
                    "chat-system-save",
                    "Сохранить",
                    Btn::Secondary,
                    Some(&crate::icons::CHECK),
                    |s| persist_chat_meta(s),
                )),
        );
    }

    if let Some(err) = &s.chat_error {
        right = right.child(message_line(p, true, err));
    }

    let mut messages = col()
        .key("chat-messages")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(12.0)
        .py(4.0)
        .scroll(ScrollSpec::default());
    if active_chat.is_none() {
        messages = messages.child(empty_state(
            p,
            "Выберите чат слева, создайте новый или просто напишите сообщение.",
        ));
    } else if s.chat_messages.is_empty() && !s.busy.chat_send {
        messages = messages.child(
            col()
                .w_full()
                .py(28.0)
                .gap(6.0)
                .center()
                .child(brand_badge(p, &hints, 28.0))
                .child(
                    text(crate::i18n::tr(p, "Песочница моделей"))
                        .font(TextStyle::new(13.0, 500.0))
                        .color(p.text),
                )
                .child(
                    text(crate::i18n::tr(p, "Сообщения сохраняются в SQLite, ответы измеряются по токенам, времени и стоимости."))
                        .font(type_::LABEL)
                        .color(p.muted)
                        .wrap()
                        .max_w(360.0),
                ),
        );
    }
    for m in &s.chat_messages {
        messages = messages.child(message_card(p, s, m));
    }
    let generating_here = s.busy.chat_send
        && s.chat_generating_chat_id.as_deref() == s.active_chat_id.as_deref();
    if generating_here {
        let mut stream = col()
            .key("chat-stream")
            .w_full()
            .px(12.0)
            .py(9.0)
            .gap(6.0)
            .radius(radius::MD)
            .fill(p.subtle)
            .border(p.hair, p.border)
            .child(
                row()
                    .gap(8.0)
                    .center_y()
                    .child(brand_badge(p, &hints, 14.0))
                    .child(text(model_id.clone()).font(type_::MONO_CAPTION).color(p.faint)),
            );
        if !s.chat_stream_thinking.trim().is_empty() && s.settings.show_thinking_in_chat {
            stream = stream.child(
                col()
                    .w_full()
                    .px(9.0)
                    .py(7.0)
                    .radius(radius::SM)
                    .fill(p.bg)
                    .child(
                        text(s.chat_stream_thinking.clone())
                            .font(TextStyle::new(11.0, 400.0))
                            .color(p.muted)
                            .wrap(),
                    ),
            );
        }
        let stream_text = if s.chat_stream_text.is_empty() {
            if p.lang == crate::i18n::Lang::En {
                "Waiting for model response…".to_string()
            } else {
                "Ожидание ответа модели…".to_string()
            }
        } else {
            s.chat_stream_text.clone()
        };
        stream = stream.child(
            text(stream_text)
                .font(type_::BODY)
                .color(if s.chat_stream_text.is_empty() {
                    p.faint
                } else {
                    p.text
                })
                .wrap(),
        );
        messages = messages.child(stream);
    }
    right = right.child(messages);

    let composer_input = text_input(&s.chat_input, type_::BODY)
        .key("chat-input")
        .label(crate::i18n::tr(p, "Сообщение"))
        .placeholder(crate::i18n::tr(p, "Напишите тестовый запрос…"), p.faint)
        .color(p.text)
        .w_full()
        .min_h(62.0)
        .max_h(150.0)
        .padding(10.0)
        .radius(radius::MD)
        .fill(p.subtle)
        .border(p.hair, p.border)
        .on_edit(|s: &mut State| &mut s.chat_input)
        .on_submit(|s: &mut State, _tx: &mut Tx| send_chat_action(s));
    let send_or_stop = if s.busy.chat_send {
        button_with_icon(
            p,
            "chat-stop",
            "Остановить",
            Btn::Secondary,
            Some(&crate::icons::STOP),
            |s| stop_chat_generation_action(s),
        )
    } else {
        button_with_icon(
            p,
            "chat-send",
            "Отправить",
            Btn::Primary,
            Some(&crate::icons::SEND),
            |s| send_chat_action(s),
        )
    };
    let composer = col()
        .key("chat-composer")
        .w_full()
        .gap(6.0)
        .child(composer_input)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .justify_between()
                .child(
                    text(crate::i18n::tr(p, "Enter отправит, Shift+Enter перенесёт строку"))
                        .font(type_::LABEL)
                        .color(p.faint),
                )
                .child(send_or_stop),
        );
    right = right.child(composer);

    panel(p)
        .key("chat-conversation-panel")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .gap(8.0)
        .child(right)
}

pub(crate) fn page(p: Paint, s: &State) -> El {
    col()
        .key("page-chat-root")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(24.0)
        .pt(18.0)
        .pb(18.0)
        .gap(12.0)
        .fill(p.bg)
        .child(page_header(
            p,
            "Плейграунд",
            "Проверка моделей и диалогов через локальный прокси. История хранится в SQLite.",
            vec![],
        ))
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(14.0)
                .child(history_panel(p, s))
                .child(conversation_panel(p, s)),
        )
}
