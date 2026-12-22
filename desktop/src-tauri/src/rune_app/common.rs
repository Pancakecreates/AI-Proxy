//! Shared Rune building blocks styled with the AI-Proxy tokens.

use rune::tok::{motion, radius, type_};
use rune::{Color, El, Icon, ScrollSpec, TextStyle, col, el, icon, row, text};

use crate::i18n::{tr, tr_message};
use crate::state::{State, check_updates, download_update, install_update};
use crate::theme::{Paint, card_fill};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Btn {
    Primary,
    Secondary,
    Danger,
    Ghost,
}

pub(crate) fn panel(p: Paint) -> El {
    col()
        .w_full()
        .padding(if p.compact { 12.0 } else { 16.0 })
        .gap(if p.compact { 8.0 } else { 12.0 })
        .fill(card_fill(p))
        .radius(8.0)
        .border(p.hair, p.border)
        .shadow(0.0, 4.0, p.shadow_soft)
}

pub(crate) fn page_scroll(p: Paint) -> El {
    let (px, pt, pb, gap) = if p.compact {
        (18.0, 16.0, 22.0, 12.0)
    } else {
        (24.0, 22.0, 32.0, 18.0)
    };
    col()
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll(ScrollSpec::default())
        .px(px)
        .pt(pt)
        .pb(pb)
        .gap(gap)
        .clip_fade(0.0, 8.0, 0.0, 18.0)
        .fill(p.bg)
}

pub(crate) fn page_header(
    p: Paint,
    title: &str,
    description: &str,
    actions: Vec<El>,
) -> El {
    let title_style = TextStyle::new(17.0, 600.0);
    let title = tr(p, title).into_owned();
    let description = tr(p, description).into_owned();
    row()
        .key("page-header")
        .w_full()
        .gap(12.0)
        .justify_between()
        .child(
            col()
                .gap(2.0)
                .grow(1.0)
                .min_w(0.0)
                .child(text(title).font(title_style).color(p.text))
                .child(
                    text(description)
                        .font(type_::LABEL)
                        .color(p.muted)
                        .wrap(),
                ),
        )
        .child(row().gap(8.0).center_y().children(actions))
}

pub(crate) fn card_title(p: Paint, title: &str, subtitle: Option<&str>) -> El {
    let title = tr(p, title).into_owned();
    let mut head = col().gap(2.0).grow(1.0).min_w(0.0);
    head = head.child(text(title).font(type_::TITLE).color(p.text));
    if let Some(sub) = subtitle {
        let sub = tr(p, sub).into_owned();
        head = head.child(text(sub).font(type_::LABEL).color(p.muted).wrap());
    }
    head
}

pub(crate) fn button(
    p: Paint,
    key: &'static str,
    label: impl Into<String>,
    style: Btn,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    button_with_icon(p, key, label, style, None, on_press)
}

pub(crate) fn button_with_icon(
    p: Paint,
    key: &'static str,
    label: impl Into<String>,
    style: Btn,
    leading: Option<&'static Icon>,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    let raw: String = label.into();
    let label = tr(p, &raw).into_owned();
    let (fill, hover, fg) = match style {
        Btn::Primary => (p.accent, p.accent.alpha(0.90), p.accent_fg),
        Btn::Secondary => (p.subtle, p.hover, p.text),
        Btn::Danger => (Color::TRANSPARENT, p.danger_soft, p.danger),
        Btn::Ghost => (Color::TRANSPARENT, p.subtle, p.muted),
    };
    let mut btn = el()
        .key(key)
        .role("button")
        .label(label.clone())
        .focusable(true)
        .h(30.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .radius(6.0)
        .fill(fill)
        .hover(hover)
        .on_press(on_press);
    if let Some(ic) = leading {
        btn = btn.child(icon(ic, 12.0).color(fg).a11y_hidden());
    }
    btn.child(
        text(label)
            .key("label")
            .font(type_::LABEL)
            .color(fg)
            .a11y_hidden(),
    )
}

pub(crate) fn icon_button(
    p: Paint,
    key: &'static str,
    label: &'static str,
    ic: &'static Icon,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    let label = tr(p, label).into_owned();
    el()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .size(26.0, 26.0)
        .center()
        .radius(5.0)
        .hover(p.subtle)
        .on_press(on_press)
        .child(icon(ic, 12.0).color(p.faint).a11y_hidden())
}

pub(crate) fn badge(_p: Paint, label: impl Into<String>, fg: Color, bg: Color) -> El {
    let raw: String = label.into();
    let label = tr(_p, &raw).into_owned();
    el()
        .h(20.0)
        .px(8.0)
        .center()
        .radius(6.0)
        .fill(bg)
        .child(
            text(label)
                .font(type_::LABEL)
                .color(fg)
                .a11y_hidden(),
        )
}

pub(crate) fn toggle(p: Paint, on: bool) -> El {
    let (w, h, k) = (38.0, 22.0, 18.0);
    let inset = (h - k) / 2.0;
    el()
        .size(w, h)
        .radius(h / 2.0)
        .fill(if on { p.accent } else if p.dark { Color::WHITE.alpha(0.12) } else { p.border_strong })
        .motion(motion::SNAPPY)
        .child(
            el()
                .size(k, k)
                .absolute(if on { w - k - inset } else { inset }, inset)
                .radius(k / 2.0)
                .fill(if p.dark { Color::srgb(0xfafafa) } else { Color::srgb(0xffffff) })
                .shadow(1.0, 3.0, p.shadow),
        )
}

pub(crate) fn toggle_row(
    p: Paint,
    key: &'static str,
    title: &str,
    description: Option<&str>,
    on: bool,
    flip: fn(&mut State),
) -> El {
    let title = tr(p, title).into_owned();
    let mut left = col().gap(2.0).grow(1.0).min_w(0.0);
    left = left.child(
        text(title.clone())
            .key("label")
            .font(type_::BODY)
            .color(p.text)
            .a11y_hidden(),
    );
    if let Some(desc) = description {
        let desc = tr(p, desc).into_owned();
        left = left.child(
            text(desc)
                .font(type_::LABEL)
                .color(p.muted)
                .wrap()
                .a11y_hidden(),
        );
    }
    row()
        .key(key)
        .role("switch")
        .label(title)
        .checked(on)
        .focusable(true)
        .w_full()
        .min_h(50.0)
        .px(14.0)
        .py(8.0)
        .gap(12.0)
        .center_y()
        .justify_between()
        .radius(radius::MD)
        .hover(p.hover)
        .press(p.hover)
        .on_press(flip)
        .child(left)
        .child(toggle(p, on).a11y_hidden())
}

pub(crate) fn setting_row(
    p: Paint,
    key: &'static str,
    title: &str,
    control: El,
) -> El {
    let title = tr(p, title).into_owned();
    row()
        .key(key)
        .w_full()
        .min_h(46.0)
        .px(14.0)
        .py(6.0)
        .gap(12.0)
        .center_y()
        .justify_between()
        .child(text(title).font(type_::BODY).color(p.text))
        .child(control)
}

pub(crate) fn segmented(
    p: Paint,
    key: &str,
    seg_w: f32,
    options: &'static [(&'static str, &'static str)],
    current: &str,
    pick: fn(&mut State, &'static str),
) -> El {
    let (h, pad) = (30.0, 2.0);
    let n = options.len() as f32;
    let w = seg_w * n + 2.0 * pad;
    let idx = options
        .iter()
        .position(|(value, _)| *value == current)
        .unwrap_or(0);
    let mut segs = row().key("segments");
    for (i, (value, title)) in options.iter().copied().enumerate() {
        let selected = i == idx;
        let title = tr(p, title).into_owned();
        segs = segs.child(
            el()
                .key(format!("{key}-{value}"))
                .role("segment")
                .label(title.clone())
                .checked(selected)
                .focusable(true)
                .size(seg_w, h - 2.0 * pad)
                .center()
                .radius(radius::SM)
                .hover(if selected { Color::TRANSPARENT } else { p.hover })
                .on_press(move |s: &mut State| pick(s, value))
                .child(
                    text(title)
                        .key("label")
                        .font(type_::LABEL)
                        .color(if selected { p.text } else { p.muted })
                        .a11y_hidden(),
                ),
        );
    }
    el()
        .key(key)
        .role("segmented")
        .size(w, h)
        .padding(pad)
        .radius(radius::MD)
        .fill(p.subtle)
        .border(p.hair, p.border)
        .motion(motion::SNAPPY)
        .child(
            el()
                .key("indicator")
                .size(seg_w, h - 2.0 * pad)
                .absolute(pad + idx as f32 * seg_w, pad)
                .radius(radius::SM)
                .fill(if p.dark { Color::WHITE.alpha(0.09) } else { Color::WHITE })
                .shadow(1.0, 2.0, p.shadow)
                .a11y_hidden(),
        )
        .child(segs)
}

pub(crate) fn stat_cell(
    p: Paint,
    key: &'static str,
    label: &str,
    value: impl Into<String>,
    hint: Option<String>,
) -> El {
    let big = TextStyle::new(22.0, 600.0);
    let label = tr(p, label).into_owned();
    let mut column = col()
        .key(key)
        .grow(1.0)
        .min_w(0.0)
        .padding(14.0)
        .gap(4.0)
        .fill(card_fill(p))
        .child(
            text(label)
                .font(type_::SECTION)
                .color(p.muted)
                .wrap(),
        )
        .child(text(value.into()).font(big).color(p.text).wrap());
    if let Some(hint) = hint {
        let hint = tr(p, &hint).into_owned();
        column = column.child(
            text(hint)
                .font(type_::LABEL)
                .color(p.faint)
                .wrap()
                .min_w(0.0),
        );
    }
    column
}

pub(crate) fn stat_card(
    p: Paint,
    key: &'static str,
    label: &str,
    value: impl Into<String>,
    hint: Option<String>,
) -> El {
    stat_cell(p, key, label, value, hint)
        .radius(radius::LG)
        .border(p.hair, p.border)
        .shadow(0.0, 4.0, p.shadow_soft)
}

pub(crate) fn message_line(p: Paint, error: bool, message: &str) -> El {
    let message = tr_message(p, message).into_owned();
    let mut line = row()
        .w_full()
        .padding(10.0)
        .radius(radius::MD)
        .fill(if error { p.danger_soft } else { p.success_soft });
    line = line.child(
        text(message)
            .font(type_::LABEL)
            .color(if error { p.danger } else { p.success })
            .wrap()
            .grow(1.0),
    );
    line
}

pub(crate) fn error_line(p: Paint, message: &str) -> El {
    let message = tr_message(p, message).into_owned();
    text(message)
        .font(type_::LABEL)
        .color(p.danger)
        .wrap()
        .w_full()
}

pub(crate) fn update_panel(p: Paint, s: &State) -> El {
    let saving = s.busy.saving;
    let mut head = row()
        .w_full()
        .gap(12.0)
        .center_y()
        .justify_between()
        .child(card_title(
            p,
            "Обновления",
            Some("Проверка сборок на GitHub Releases"),
        ));
    let mut actions = row().gap(8.0).center_y();
    if s.settings.receive_beta_updates {
        actions = actions.child(badge(p, "Бета-канал", p.accent, p.accent_soft));
    } else {
        actions = actions.child(badge(p, "Стабильный канал", p.muted, p.subtle));
    }
    let check_label = if s.busy.update_check {
        "Проверка…"
    } else {
        "Проверить"
    };
    let _ = saving;
    actions = actions.child(button(
        p,
        "update-check",
        check_label,
        Btn::Secondary,
        |s| check_updates(s),
    ));
    head = head.child(actions);

    let mut body = panel(p).key("update-panel").child(head);

    let en = p.lang == crate::i18n::Lang::En;
    if let Some(err) = &s.update_error {
        let msg = if en {
            format!("Update error: {err}")
        } else {
            format!("Ошибка обновления: {err}")
        };
        body = body.child(message_line(p, true, &msg).key("update-error"));
    }

    if let Some(info) = &s.update_info {
        if info.has_update {
            let mut block = col()
                .key("update-available")
                .w_full()
                .padding(14.0)
                .gap(8.0)
                .radius(radius::MD)
                .fill(p.accent_soft)
                .border(p.hair, p.accent.alpha(0.28));
            let mut title_row = row().w_full().gap(8.0).center_y();
            title_row = title_row.child(
                text(if en {
                    format!("Version {} available", info.latest_version)
                } else {
                    format!("Доступна версия {}", info.latest_version)
                })
                .font(type_::TITLE)
                .color(p.text),
            );
            if info.is_prerelease {
                title_row = title_row.child(badge(p, "PRE-RELEASE", p.accent, p.dark_or_white(0.12)));
            }
            block = block.child(title_row);
            block = block.child(
                text(if en {
                    format!("Current version {}", info.current_version)
                } else {
                    format!("Текущая версия {}", info.current_version)
                })
                .font(type_::LABEL)
                .color(p.muted),
            );
            if !info.release_notes.trim().is_empty() {
                block = block.child(
                    text(crate::theme::truncate_chars(info.release_notes.trim(), 320))
                        .font(type_::BODY)
                        .color(p.muted)
                        .wrap(),
                );
            }
            let ready = s
                .update_download
                .as_ref()
                .is_some_and(|dl| dl.ready && dl.version == info.latest_version);
            let mut buttons = row().gap(8.0).center_y();
            if ready {
                let install_label = if s.busy.update_install {
                    "Установка…"
                } else {
                    "Установить обновление"
                };
                buttons = buttons.child(button(
                    p,
                    "update-install",
                    install_label,
                    Btn::Primary,
                    |s| install_update(s),
                ));
            } else {
                let download_label = if s.busy.update_download {
                    "Скачивание…"
                } else {
                    "Скачать обновление"
                };
                buttons = buttons.child(button(
                    p,
                    "update-download",
                    download_label,
                    Btn::Primary,
                    |s| download_update(s),
                ));
            }
            if info.asset_size.is_some() || info.asset_name.is_some() {
                let detail = info
                    .asset_name
                    .clone()
                    .unwrap_or_default();
                if !detail.is_empty() {
                    buttons = buttons.child(
                        text(crate::theme::truncate_chars(&detail, 46))
                            .font(type_::MONO_CAPTION)
                            .color(p.faint),
                    );
                }
            }
            block = block.child(buttons);
            body = body.child(block);
        }
    }

    if let Some(msg) = &s.update_message {
        body = body.child(message_line(p, false, msg).key("update-message"));
    }

    let channel_hint = if s.settings.receive_beta_updates {
        "Включён приём бета-версий: предрелизы 1.0.0 предлагаются вместе со стабильными сборками."
    } else {
        "Получать бета-версии можно включить в Настройках — тогда приложение увидит предрелизы вроде 1.0.0-beta.1."
    };
    let channel_hint = tr(p, channel_hint);
    body.child(text(channel_hint.into_owned()).font(type_::LABEL).color(p.faint).wrap())
}

trait PaintExt {
    fn dark_or_white(self, alpha: f32) -> Color;
}

impl PaintExt for Paint {
    fn dark_or_white(self, alpha: f32) -> Color {
        if self.dark {
            Color::WHITE.alpha(alpha)
        } else {
            Color::BLACK.alpha(alpha)
        }
    }
}

pub(crate) fn empty_state(p: Paint, message: &str) -> El {
    let message = tr_message(p, message).into_owned();
    row()
        .w_full()
        .px(12.0)
        .py(14.0)
        .radius(radius::MD)
        .fill(p.subtle)
        .border(p.hair, p.border)
        .child(text(message).font(type_::LABEL).color(p.faint).wrap())
}
