//! Test chat page ("Тест-чат"): SQLite-backed conversations sent through the
//! local OpenAI-compatible proxy endpoint.

use rune::tok::{radius, type_};
use rune::{Color, El, col, el, row, text, text_input};

use crate::common::{
    Btn, badge, button_with_icon, card_title, empty_state, message_line, page_header, page_scroll,
    panel,
};
use crate::state::{
    State, create_chat_action, delete_chat_action, select_chat_action, send_chat_action,
};
use crate::theme::{Paint, fmt_count, short_time};

pub(crate) fn page(p: Paint, s: &State) -> El {
    let mut list_col = col().w_full().gap(6.0);
    if s.chats.is_empty() {
        list_col = list_col.child(empty_state(
            p,
            "Пока нет тестовых чатов. Нажмите «Новый чат», чтобы проверить выбранную модель.",
        ));
    } else {
        for c in &s.chats {
            let selected = s.active_chat_id.as_deref() == Some(c.id.as_str());
            let confirming_delete = s.confirm_delete_chat.as_deref() == Some(c.id.as_str());
            let cid = c.id.clone();
            let cid_del = c.id.clone();
            list_col = list_col.child(
                row()
                    .key(format!("chat-item-{}", c.id))
                    .w_full()
                    .px(10.0)
                    .py(8.0)
                    .gap(8.0)
                    .center_y()
                    .radius(radius::MD)
                    .fill(if selected { p.accent_soft } else { p.subtle })
                    .border(p.hair, if selected { p.accent.alpha(0.45) } else { p.border })
                    .hover(p.hover)
                    .focusable(true)
                    .on_press(move |s: &mut State| select_chat_action(s, cid.clone()))
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(2.0)
                            .child(
                                text(crate::theme::truncate_chars(&c.title, 28))
                                    .font(type_::LABEL)
                                    .color(if selected { p.accent } else { p.text }),
                            )
                            .child(
                                text(crate::theme::truncate_chars(
                                    &format!("{} · {} сообщ.", c.model_id, c.message_count),
                                    32,
                                ))
                                .font(type_::MONO_CAPTION)
                                .color(p.faint),
                            ),
                    )
                    .child(
                        el()
                            .key(format!("chat-del-{}", c.id))
                            .role("button")
                            .label(if confirming_delete {
                                "Подтвердить удаление чата"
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
                                rune::icon(&crate::icons::TRASH, 12.0)
                                    .color(if confirming_delete { p.danger } else { p.faint })
                                    .a11y_hidden(),
                            ),
                    ),
            );
        }
    }

    let left = panel(p)
        .w(260.0)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .gap(8.0)
                .child(card_title(p, "Чаты", Some("История хранится в SQLite")))
                .child(button_with_icon(
                    p,
                    "chat-new",
                    "Новый",
                    Btn::Primary,
                    Some(&crate::icons::PLUS),
                    |s| create_chat_action(s),
                )),
        )
        .child(list_col);

    let active_chat = s
        .active_chat_id
        .as_deref()
        .and_then(|id| s.chats.iter().find(|c| c.id == id));

    let mut messages_col = col().w_full().gap(10.0);
    if active_chat.is_none() {
        messages_col = messages_col.child(empty_state(
            p,
            "Выберите чат слева или создайте новый.",
        ));
    } else if s.chat_messages.is_empty() {
        messages_col = messages_col.child(empty_state(
            p,
            "Отправьте сообщение, чтобы проверить ответ локального прокси.",
        ));
    } else {
        for m in &s.chat_messages {
            let is_user = m.role == "user";
            messages_col = messages_col.child(
                col()
                    .w_full()
                    .px(12.0)
                    .py(9.0)
                    .gap(5.0)
                    .radius(radius::MD)
                    .fill(if is_user { p.accent_soft } else { p.subtle })
                    .border(
                        p.hair,
                        if is_user {
                            p.accent.alpha(0.35)
                        } else {
                            p.border
                        },
                    )
                    .child(
                        row()
                            .w_full()
                            .gap(8.0)
                            .center_y()
                            .child(badge(
                                p,
                                if is_user { "Вы" } else { "Модель" }.to_string(),
                                if is_user { p.accent } else { p.muted },
                                if is_user {
                                    p.accent_soft
                                } else {
                                    Color::WHITE.alpha(if p.dark { 0.06 } else { 0.0 })
                                },
                            ))
                            .children(m.model_id.as_ref().map(|mid| {
                                text(mid.clone()).font(type_::MONO_CAPTION).color(p.faint)
                            }))
                            .child(el().grow(1.0))
                            .child(
                                text(short_time(&m.created_at))
                                    .font(type_::MONO_CAPTION)
                                    .color(p.faint),
                            ),
                    )
                    .child(
                        text(m.content.clone())
                            .font(type_::BODY)
                            .color(p.text)
                            .wrap(),
                    )
                    .children((!is_user && (m.latency_ms > 0 || m.output_tokens > 0)).then(|| {
                        text(format!(
                            "{} мс · {} → {} ток.",
                            m.latency_ms,
                            fmt_count(m.input_tokens),
                            fmt_count(m.output_tokens)
                        ))
                        .font(type_::MONO_CAPTION)
                        .color(p.faint)
                    })),
            );
        }
    }

    let send_label = if s.busy.chat_send {
        "Отправка…"
    } else {
        "Отправить"
    };
    let composer = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text_input(&s.chat_input, type_::BODY)
                .key("chat-input")
                .label("Сообщение")
                .placeholder("Напишите тестовый запрос…", p.faint)
                .color(p.text)
                .grow(1.0)
                .min_h(40.0)
                .max_h(140.0)
                .padding(10.0)
                .radius(radius::MD)
                .fill(p.subtle)
                .border(p.hair, p.border)
                .on_edit(|s: &mut State| &mut s.chat_input)
                .on_submit(|s: &mut State, _tx: &mut rune::Tx| send_chat_action(s)),
        )
        .child(button_with_icon(
            p,
            "chat-send",
            send_label,
            Btn::Primary,
            Some(&crate::icons::SEND),
            |s| send_chat_action(s),
        ));

    let right = panel(p)
        .grow(1.0)
        .min_w(0.0)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .gap(8.0)
                .child(card_title(
                    p,
                    active_chat
                        .map(|c| c.title.as_str())
                        .unwrap_or("Тест-чат"),
                    active_chat.map(|c| c.model_id.as_str()),
                ))
                .children(active_chat.map(|c| badge(p, c.protocol.clone(), p.muted, p.subtle))),
        )
        .children(s.chat_error.as_ref().map(|err| message_line(p, true, err)))
        .child(messages_col)
        .child(composer);

    page_scroll(p)
        .child(page_header(
            p,
            "Тест-чат",
            "Проверка моделей и диалогов через локальный прокси. История хранится в SQLite.",
            vec![],
        ))
        .child(row().w_full().gap(14.0).child(left).child(right))
}
