//! Playground page: SQLite-backed conversations sent through the local
//! router with model, effort, protocol and system-prompt controls.

use rune::tok::{radius, type_};
use rune::{
    Align, Color, El, FileDialogOptions, ScrollSpec, TextStyle, Tx, col, el, icon, row, text,
    text_input,
};

use ai_proxy_desktop_lib::facade::{ChatMessageRecord, ChatSummary};

use crate::common::{
    Btn, badge, button_with_icon, card_title, empty_state, message_line, page_header, panel,
};
use crate::icons::brand_badge;
use crate::state::{
    State, chat_effort_options, create_chat_action, default_chat_model, delete_chat_action,
    persist_chat_meta, select_chat_action, send_chat_action, set_chat_model_action,
    set_chat_protocol_action, stop_chat_generation_action, toggle_chat_thinking,
};
use crate::theme::{Paint, fmt_count, fmt_usd, local_datetime, truncate_chars};

const PROTOCOLS: &[(&str, &str)] = &[("anthropic", "Anthropic"), ("openai", "OpenAI")];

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

fn effort_options(p: Paint, s: &State) -> Vec<(String, String)> {
    chat_effort_options(s)
        .into_iter()
        .map(|level| {
            (
                level.to_string(),
                crate::i18n::tr(p, effort_label(level)).into_owned(),
            )
        })
        .collect()
}

fn effort_trigger(p: Paint, s: &State, narrow: bool) -> El {
    let label = crate::i18n::tr(p, "Усилие").into_owned();
    let current = crate::i18n::tr(p, effort_label(&s.chat_effort)).into_owned();
    let width = if narrow { 108.0 } else { 140.0 };
    crate::common::select_trigger(p, s, "chat-effort-select", &label, current, width)
}

fn protocol_trigger(p: Paint, s: &State, narrow: bool) -> El {
    let label = crate::i18n::tr(p, "Протокол").into_owned();
    let current_value = if s.chat_protocol.is_empty() {
        "anthropic"
    } else {
        s.chat_protocol.as_str()
    };
    let current = PROTOCOLS
        .iter()
        .find(|(value, _)| *value == current_value)
        .map(|(_, title)| (*title).to_string())
        .unwrap_or_else(|| current_value.to_string());
    let width = if narrow { 104.0 } else { 120.0 };
    crate::common::select_trigger(p, s, "chat-protocol-select", &label, current, width)
}

/// Root-level dropdown list for whichever Chat select is currently open.
pub(crate) fn select_overlay(p: Paint, s: &State) -> Vec<El> {
    let Some(id) = s.open_select.as_deref() else {
        return Vec::new();
    };
    if id == "chat-attach-menu" {
        // Anchored popover above the "+" button: an in-flow menu inside the composer
        // grew it without relayouting the conversation column, pushing the composer
        // controls below the window bottom.
        let scrim = el()
            .key("chat-select-scrim")
            .w_full()
            .h_full()
            .anchored_backdrop("chat-attach")
            .on_press(|s: &mut State| s.open_select = None);
        let mut menu = col()
            .key("chat-attach-menu")
            .w(220.0)
            .padding(4.0)
            .gap(1.0)
            .radius(radius::MD)
            .fill(if p.dark {
                Color::srgb(0x18181b)
            } else {
                Color::srgb(0xffffff)
            })
            .shadow(0.0, 10.0, p.shadow)
            .anchored("chat-attach", rune::Side::Top, Align::Start, 6.0)
            .anchored_round();
        let items: [(&str, &str, &'static rune::Icon); 3] = [
            ("chat-attach-file", "Файл", &crate::icons::FILE),
            ("chat-attach-files", "Несколько файлов", &crate::icons::FILES),
            ("chat-attach-folder", "Папка", &crate::icons::FOLDER),
        ];
        for (key, raw_label, ic) in items {
            let label = crate::i18n::tr(p, raw_label).into_owned();
            let key_for_click = key.to_string();
            menu = menu.child(
                row()
                    .key(key)
                    .role("button")
                    .label(label.clone())
                    .focusable(true)
                    .w_full()
                    .h(30.0)
                    .px(8.0)
                    .gap(8.0)
                    .center_y()
                    .radius(radius::SM)
                    .hover(p.hover)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        s.open_select = None;
                        open_attach_dialog(tx, &key_for_click);
                    })
                    .child(icon(ic, 13.0).color(p.muted).a11y_hidden())
                    .child(text(label).font(type_::LABEL).color(p.text).a11y_hidden()),
            );
        }
        return vec![scrim, menu];
    }
    if let Some(chat_id) = id.strip_prefix("chat-more-") {
        let chat_id = chat_id.to_string();
        let en = p.lang == crate::i18n::Lang::En;
        let scrim = el()
            .key("chat-select-scrim")
            .w_full()
            .h_full()
            .anchored_backdrop(id)
            .on_press(|s: &mut State| s.open_select = None);
        let mut menu = col()
            .key(format!("chat-more-menu-{chat_id}"))
            .w(170.0)
            .padding(4.0)
            .gap(1.0)
            .radius(radius::MD)
            .fill(crate::theme::card_fill(p))
            .border(p.hair, p.border)
            .shadow(0.0, 10.0, p.shadow)
            .anchored(id, rune::Side::Bottom, Align::End, 4.0)
            .anchored_round();
        let rename_label = if en { "Rename" } else { "Переименовать" };
        let delete_label = if en { "Delete chat" } else { "Удалить чат" };
        let rename_id = chat_id.clone();
        menu = menu.child(
            row()
                .key(format!("chat-more-rename-{chat_id}"))
                .role("button")
                .label(rename_label)
                .focusable(true)
                .w_full()
                .h(30.0)
                .px(8.0)
                .center_y()
                .radius(radius::SM)
                .hover(p.hover)
                .on_press(move |s: &mut State| {
                    s.open_select = None;
                    select_chat_action(s, rename_id.clone());
                    crate::state::begin_rename_chat_action(s);
                })
                .child(text(rename_label).font(type_::LABEL).color(p.text)),
        );
        let delete_id = chat_id.clone();
        menu = menu.child(
            row()
                .key(format!("chat-more-delete-{chat_id}"))
                .role("button")
                .label(delete_label)
                .focusable(true)
                .w_full()
                .h(30.0)
                .px(8.0)
                .center_y()
                .radius(radius::SM)
                .hover(p.danger_soft)
                .on_press(move |s: &mut State| {
                    s.open_select = None;
                    delete_chat_action(s, delete_id.clone());
                })
                .child(text(delete_label).font(type_::LABEL).color(p.danger)),
        );
        return vec![scrim, menu];
    }
    let (menu_key, width, options, current, picker): (
        &str,
        f32,
        Vec<(String, String)>,
        String,
        std::rc::Rc<dyn Fn(&mut State, &str)>,
    ) = match id {
        "chat-effort-select" => (
            "chat-effort-select-menu",
            150.0,
            effort_options(p, s),
            s.chat_effort.clone(),
            std::rc::Rc::new(|s: &mut State, value: &str| {
                s.chat_effort = value.to_string();
                persist_chat_meta(s);
            }),
        ),
        "chat-protocol-select" => (
            "chat-protocol-select-menu",
            130.0,
            PROTOCOLS
                .iter()
                .map(|(value, title)| ((*value).to_string(), (*title).to_string()))
                .collect(),
            if s.chat_protocol.is_empty() {
                "anthropic".to_string()
            } else {
                s.chat_protocol.clone()
            },
            std::rc::Rc::new(|s: &mut State, value: &str| {
                let value = if value == "openai" { "openai" } else { "anthropic" };
                set_chat_protocol_action(s, value);
            }),
        ),
        _ => return Vec::new(),
    };
    let menu = crate::common::select_menu(p, id, menu_key, width, options, &current, picker);
    let scrim = el()
        .key("chat-select-scrim")
        .w_full()
        .h_full()
        .anchored_backdrop(id)
        .on_press(|s: &mut State| s.open_select = None);
    vec![scrim, menu]
}

/// Human-readable model name for a stored chat or message model id.
fn chat_model_display(s: &State, model_id: &str) -> String {
    s.models
        .iter()
        .find(|m| {
            m.qualified_id == model_id || m.gateway_id == model_id || m.native_id == model_id
        })
        .map(|m| m.display_name.clone())
        .unwrap_or_else(|| model_id.to_string())
}

fn chat_markdown(s: &State, chat: &ChatSummary, messages: &[ChatMessageRecord]) -> String {
    let mut out = format!(
        "# {}\n\n- Модель: `{}`\n- Протокол: `{}`\n\n",
        chat.title,
        chat_model_display(s, &chat.model_id),
        chat.protocol
    );
    for m in messages {
        if m.role == "user" {
            out.push_str(&format!("## Пользователь\n\n{}\n\n", m.content));
        } else {
            let model = m
                .model_id
                .as_ref()
                .map(|id| format!(" ({})", chat_model_display(s, id)))
                .unwrap_or_default();
            out.push_str(&format!("## Ассистент{model}\n\n"));
            if !m.thinking.trim().is_empty() {
                out.push_str(&format!(
                    "<details>\n<summary>Ход мыслей</summary>\n\n{}\n\n</details>\n\n",
                    m.thinking
                ));
            }
            out.push_str(&format!("{}\n\n", m.content));
        }
    }
    out
}

fn safe_file_name(raw: &str) -> String {
    let mut name = String::new();
    for ch in raw.trim().chars() {
        if ch.is_alphanumeric() || matches!(ch, '-' | '_' | ' ') {
            name.push(ch);
        } else if !name.ends_with('-') {
            name.push('-');
        }
        if name.chars().count() >= 60 {
            break;
        }
    }
    let name = name
        .trim_matches(|c: char| c == '-' || c == ' ')
        .to_string();
    if name.is_empty() {
        "chat".to_string()
    } else {
        name
    }
}

fn export_button(
    p: Paint,
    s: &State,
    chat: &ChatSummary,
    messages: &[ChatMessageRecord],
    narrow: bool,
) -> El {
    let markdown = chat_markdown(s, chat, messages);
    let file_name = format!("{}.md", safe_file_name(&chat.title));
    let label = crate::i18n::tr(p, "Экспорт MD").into_owned();
    let button = el()
        .key("chat-export")
        .role("button")
        .label(label.clone())
        .help(label.clone())
        .focusable(true)
        .radius(radius::SM)
        .fill(p.subtle)
        .hover(p.hover)
        .on_press(move |_s: &mut State, tx: &mut Tx| {
            let markdown = markdown.clone();
            let file_name = file_name.clone();
            let options = FileDialogOptions {
                title: "Экспорт чата в Markdown".to_string(),
                file_name: Some(file_name),
                ..Default::default()
            }
            .filter("Markdown", &["md"]);
            tx.save_file(options, move |s: &mut State, result, _tx| match result {
                Ok(Some(path)) => match std::fs::write(&path, markdown.as_bytes()) {
                    Ok(()) => {
                        s.chat_export_message =
                            Some((true, format!("Чат сохранён: {}", path.display())));
                    }
                    Err(err) => {
                        s.chat_export_message =
                            Some((false, format!("Не удалось сохранить чат: {err}")));
                    }
                },
                Ok(None) => {}
                Err(err) => {
                    s.chat_export_message =
                        Some((false, format!("Не удалось открыть диалог: {err}")));
                }
            });
        });
    if narrow {
        button
            .size(30.0, 30.0)
            .center()
            .child(icon(&crate::icons::EXPORT, 13.0).color(p.muted).a11y_hidden())
    } else {
        button
            .h(30.0)
            .px(10.0)
            .center_y()
            .child(text(label).font(type_::LABEL).color(p.text).a11y_hidden())
    }
}

fn attach_button(p: Paint, s: &State) -> El {
    let label = crate::i18n::tr(p, "Прикрепить").into_owned();
    let open = s.open_select.as_deref() == Some("chat-attach-menu");
    el()
        .key("chat-attach")
        .role("button")
        .label(label.clone())
        .help(label)
        .checked(open)
        .focusable(true)
        .size(30.0, 30.0)
        .center()
        .radius(6.0)
        .fill(if open { p.accent_soft } else { Color::TRANSPARENT })
        .hover(p.hover)
        .on_press(|s: &mut State| {
            s.open_select = if s.open_select.as_deref() == Some("chat-attach-menu") {
                None
            } else {
                Some("chat-attach-menu".to_string())
            };
        })
        .child(
            icon(&crate::icons::PLUS, 14.0)
                .color(if open { p.accent } else { p.muted })
                .a11y_hidden(),
        )
}

fn open_attach_dialog(tx: &mut Tx, key: &str) {
    match key {
        "chat-attach-file" => {
            let options = FileDialogOptions {
                title: "Прикрепить файл".to_string(),
                ..Default::default()
            };
            tx.open_file(options, |s: &mut State, result, _tx| match result {
                Ok(Some(path)) => crate::state::attach_chat_file(s, path),
                Ok(None) => {}
                Err(err) => {
                    s.chat_error = Some(format!("Не удалось открыть файл: {err}"));
                }
            });
        }
        "chat-attach-files" => {
            let options = FileDialogOptions {
                title: "Прикрепить файлы".to_string(),
                ..Default::default()
            };
            tx.open_files(options, |s: &mut State, result, _tx| match result {
                Ok(Some(paths)) => crate::state::attach_chat_files(s, paths),
                Ok(None) => {}
                Err(err) => {
                    s.chat_error = Some(format!("Не удалось открыть файлы: {err}"));
                }
            });
        }
        "chat-attach-folder" => {
            let options = FileDialogOptions {
                title: "Прикрепить папку".to_string(),
                ..Default::default()
            };
            tx.open_folder(options, |s: &mut State, result, _tx| match result {
                Ok(Some(dir)) => crate::state::attach_chat_folder(s, dir),
                Ok(None) => {}
                Err(err) => {
                    s.chat_error = Some(format!("Не удалось открыть папку: {err}"));
                }
            });
        }
        _ => {}
    }
}

/// Square stop button shown in the composer while a response streams.
fn stop_button(p: Paint) -> El {
    let label = crate::i18n::tr(p, "Остановить").into_owned();
    el()
        .key("chat-stop")
        .role("button")
        .label(label.clone())
        .help(label)
        .focusable(true)
        .size(30.0, 30.0)
        .center()
        .radius(6.0)
        .fill(p.hover)
        .hover(p.border)
        .on_press(|s: &mut State| stop_chat_generation_action(s))
        .child(icon(&crate::icons::STOP, 13.0).color(p.text).a11y_hidden())
}

/// Square send button; it looks disabled while the input is empty.
fn send_button(p: Paint, enabled: bool, queued: bool) -> El {
    let label = crate::i18n::tr(p, if queued { "В очередь" } else { "Отправить" }).into_owned();
    let base = el()
        .key("chat-send")
        .role("button")
        .label(label.clone())
        .help(label);
    if !enabled {
        return base
            .disabled(true)
            .focusable(false)
            .size(30.0, 30.0)
            .center()
            .radius(6.0)
            .fill(Color::TRANSPARENT)
            .child(icon(&crate::icons::SEND, 14.0).color(p.faint).a11y_hidden())
            .dim(0.6);
    }
    base.focusable(true)
        .size(30.0, 30.0)
        .center()
        .radius(6.0)
        .fill(p.accent)
        .hover(p.accent.alpha(0.90))
        .on_press(|s: &mut State, tx: &mut Tx| {
            send_chat_action(s);
            tx.scroll_to_bottom("chat-messages");
        })
        .child(icon(&crate::icons::SEND, 14.0).color(p.accent_fg).a11y_hidden())
}

fn history_panel(p: Paint, s: &State, narrow: bool) -> El {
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
            let cid = c.id.clone();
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
                .radius(radius::MD)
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
                                    &format!(
                                        "{} · {} msgs",
                                        chat_model_display(s, &c.model_id),
                                        c.message_count
                                    ),
                                    32,
                                )
                            } else {
                                truncate_chars(
                                    &format!(
                                        "{} · {} сообщ.",
                                        chat_model_display(s, &c.model_id),
                                        c.message_count
                                    ),
                                    32,
                                )
                            })
                            .font(type_::MONO_CAPTION)
                            .color(p.faint),
                        ),
                );
            let more_open =
                s.open_select.as_deref() == Some(format!("chat-more-{}", c.id).as_str());
            let more_id = c.id.clone();
            let more_button = el()
                .key(format!("chat-more-{}", c.id))
                .role("button")
                .label(if p.lang == crate::i18n::Lang::En {
                    "Chat actions"
                } else {
                    "Действия с чатом"
                })
                .checked(more_open)
                .focusable(true)
                .size(24.0, 24.0)
                .center()
                .radius(radius::SM)
                .fill(if more_open {
                    p.hover
                } else {
                    Color::TRANSPARENT
                })
                .hover(p.hover)
                .on_press(move |s: &mut State| {
                    let key = format!("chat-more-{}", more_id);
                    s.open_select = if s.open_select.as_deref() == Some(key.as_str()) {
                        None
                    } else {
                        Some(key)
                    };
                })
                .child(icon(&crate::icons::MORE, 13.0).color(p.faint).a11y_hidden());
            list = list.child(
                row()
                    .key(format!("chat-row-{}", c.id))
                    .w_full()
                    .gap(2.0)
                    .center_y()
                    .radius(radius::MD)
                    .fill(if selected { p.hover } else { Color::TRANSPARENT })
                    .hover(p.hover)
                    .padding(0.0)
                    .child(select_button)
                    .child(more_button),
            );
        }
    }

    panel(p)
        .key("chat-history-panel")
        .w(if narrow { 210.0 } else { 246.0 })
        .h_full()
        .min_h(0.0)
        .gap(10.0)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .gap(8.0)
                .child(card_title(p, "Чаты", None))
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
        .child(search)
        .child(list)
}

fn message_card(p: Paint, s: &State, m: &ChatMessageRecord) -> El {
    let is_user = m.role == "user";
    if is_user {
        return row().w_full().justify_end().child(
            col()
                .max_w(380.0)
                .px(12.0)
                .py(9.0)
                .radius(radius::MD)
                .fill(p.subtle)
                .child(
                    text(m.content.clone())
                        .font(type_::BODY)
                        .color(p.text)
                        .wrap(),
                )
                .child(
                    text(local_datetime(&m.created_at))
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
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(badge(p, "Модель".to_string(), p.muted, p.hover))
                .children(
                    m.model_id.as_ref().map(|mid| {
                        text(chat_model_display(s, mid))
                            .font(type_::MONO_CAPTION)
                            .color(p.faint)
                    }),
                )
                .child(el().grow(1.0))
                .child(
                    text(local_datetime(&m.created_at))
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

fn conversation_panel(p: Paint, s: &State, narrow: bool) -> El {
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
    toolbar = toolbar
        .child(effort_trigger(p, s, narrow))
        .child(protocol_trigger(p, s, narrow))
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
    if let Some(active) = active_chat {
        let title_row = if s.chat_renaming {
            row()
                .key("chat-title-edit")
                .w_full()
                .gap(6.0)
                .center_y()
                .child(
                    text_input(&s.chat_title_input, type_::BODY)
                        .key("chat-title-input")
                        .label(crate::i18n::tr(p, "Название чата"))
                        .single_line()
                        .color(p.text)
                        .grow(1.0)
                        .h(30.0)
                        .padding(8.0)
                        .radius(radius::SM)
                        .fill(p.subtle)
                        .on_edit(|s: &mut State| &mut s.chat_title_input)
                        .on_submit(|s: &mut State, tx: &mut Tx| {
                            crate::state::save_rename_chat_action(s);
                            tx.instant();
                        }),
                )
                .child(button_with_icon(
                    p,
                    "chat-title-save",
                    "Сохранить",
                    Btn::Secondary,
                    Some(&crate::icons::CHECK),
                    |s| crate::state::save_rename_chat_action(s),
                ))
                .child(button_with_icon(
                    p,
                    "chat-title-cancel",
                    "Отмена",
                    Btn::Ghost,
                    None,
                    |s| crate::state::cancel_rename_chat_action(s),
                ))
        } else {
            let chat_id_for_copy = active.id.clone();
            row()
                .key("chat-title-row")
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text(truncate_chars(&active.title, 70))
                        .font(type_::TITLE)
                        .color(p.text)
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(
                    el()
                        .key("chat-copy-id")
                        .role("button")
                        .label(crate::i18n::tr(p, "Скопировать ID чата"))
                        .focusable(true)
                        .size(30.0, 30.0)
                        .center()
                        .radius(radius::SM)
                        .fill(p.subtle)
                        .hover(p.hover)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            tx.copy(chat_id_for_copy.clone());
                            s.copied_link = Some("chat-copy-id");
                        })
                        .child(
                            icon(
                                if s.copied_link == Some("chat-copy-id") {
                                    &crate::icons::CHECK
                                } else {
                                    &crate::icons::COPY
                                },
                                11.0,
                            )
                            .color(p.faint)
                            .a11y_hidden(),
                        ),
                )
                .child(if narrow {
                    let rename_label = crate::i18n::tr(p, "Переименовать").into_owned();
                    el()
                        .key("chat-rename")
                        .role("button")
                        .label(rename_label.clone())
                        .help(rename_label)
                        .focusable(true)
                        .size(30.0, 30.0)
                        .center()
                        .radius(radius::SM)
                        .fill(p.subtle)
                        .hover(p.hover)
                        .on_press(|s: &mut State| crate::state::begin_rename_chat_action(s))
                        .child(icon(&crate::icons::PENCIL, 13.0).color(p.muted).a11y_hidden())
                } else {
                    button_with_icon(
                        p,
                        "chat-rename",
                        "Переименовать",
                        Btn::Secondary,
                        None,
                        |s| crate::state::begin_rename_chat_action(s),
                    )
                })
                .child(export_button(p, s, active, &s.chat_messages, narrow))
        };
        right = right.child(title_row);
        if let Some((ok, msg)) = &s.chat_export_message {
            right = right.child(message_line(p, !*ok, msg));
        }
    }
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
        .scroll(ScrollSpec::stick_bottom());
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
                    text(crate::i18n::tr(p, "Ответы измеряются по токенам, времени и стоимости."))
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
            .child(
                row()
                    .gap(8.0)
                    .center_y()
                    .child(brand_badge(p, &hints, 14.0))
                    .child(text(model_label.clone()).font(type_::MONO_CAPTION).color(p.faint)),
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
        .min_h(46.0)
        .max_h(150.0)
        .padding(6.0)
        .radius(radius::SM)
        .fill(Color::TRANSPARENT)
        .on_edit(|s: &mut State| &mut s.chat_input)
        .on_submit(|s: &mut State, tx: &mut Tx| {
            send_chat_action(s);
            tx.scroll_to_bottom("chat-messages");
        });
    let mut composer = col()
        .key("chat-composer")
        .w_full()
        .gap(4.0)
        .padding(8.0)
        .radius(radius::MD)
        .fill(p.subtle);
    if !s.chat_attachments.is_empty() {
        let mut chips = row().w_full().gap(6.0).flex_wrap();
        for (i, a) in s.chat_attachments.iter().enumerate() {
            chips = chips.child(
                row()
                    .gap(5.0)
                    .center_y()
                    .h(26.0)
                    .px(8.0)
                    .radius(radius::SM)
                    .fill(p.bg)
                    .child(
                        text(truncate_chars(&a.name, 28))
                            .font(type_::MONO_CAPTION)
                            .color(p.muted),
                    )
                    .child(
                        el()
                            .key(format!("chat-attachment-remove-{i}"))
                            .role("button")
                            .label(crate::i18n::tr(p, "Убрать файл"))
                            .focusable(true)
                            .size(16.0, 16.0)
                            .center()
                            .radius(4.0)
                            .hover(p.hover)
                            .on_press(move |s: &mut State| {
                                crate::state::remove_chat_attachment(s, i)
                            })
                            .child(icon(&crate::icons::CLOSE, 9.0).color(p.faint).a11y_hidden()),
                    ),
            );
        }
        composer = composer.child(chips);
    }
    composer = composer.child(composer_input);
    let send_btn = send_button(
        p,
        !s.chat_input.text.trim().is_empty(),
        s.busy.chat_send,
    );
    let mut controls = row().gap(6.0).center_y();
    if s.busy.chat_send {
        controls = controls.child(stop_button(p));
    }
    controls = controls.child(send_btn);
    let mut bar = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(attach_button(p, s));
    if !s.chat_queue.is_empty() {
        bar = bar
            .child(
                text(if p.lang == crate::i18n::Lang::En {
                    format!("Queued: {}", s.chat_queue.len())
                } else {
                    format!("В очереди: {}", s.chat_queue.len())
                })
                .font(type_::LABEL)
                .color(p.muted)
                .truncate(),
            )
            .child(el().grow(1.0));
    } else if !narrow {
        bar = bar.child(
            text(crate::i18n::tr(p, "Enter отправит, Shift+Enter перенесёт строку"))
                .font(type_::LABEL)
                .color(p.faint)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        );
    } else {
        bar = bar.child(el().grow(1.0));
    }
    bar = bar.child(controls);
    composer = composer.child(bar);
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

pub(crate) fn page(p: Paint, s: &State, window_width: f32) -> El {
    let narrow = window_width < 1180.0;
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
            "Проверка моделей и диалогов через локальный прокси.",
            vec![],
        ))
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(14.0)
                .child(history_panel(p, s, narrow))
                .child(conversation_panel(p, s, narrow)),
        )
}
