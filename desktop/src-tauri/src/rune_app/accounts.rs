//! Accounts and CLI runtimes page ("Аккаунты и CLI").

use rune::tok::{radius, type_};
use rune::{El, col, el, row, text};

use crate::common::{
    Btn, badge, button_with_icon, card_title, empty_state, message_line, page_header, page_scroll,
    panel,
};
use crate::icons::brand_badge;
use crate::state::{State, refresh_accounts_page};
use crate::theme::{Paint, truncate_chars};

fn runtime_row(p: Paint, name: &str, path: Option<&str>) -> El {
    let found = path.is_some();
    row()
        .w_full()
        .px(12.0)
        .py(9.0)
        .gap(10.0)
        .center_y()
        .radius(6.0)
        .fill(p.subtle)
        .border(p.hair, p.border)
        .child(brand_badge(p, &[name], 18.0))
        .child(
            el()
                .size(6.0, 6.0)
                .radius(3.0)
                .fill(if found { p.success } else { p.faint })
                .a11y_hidden(),
        )
        .child(
            text(name.to_string())
                .w(120.0)
                .font(type_::LABEL)
                .color(p.text),
        )
        .child(
            text(
                path.map(|s| truncate_chars(s, 72))
                    .unwrap_or_else(|| "Не найден".to_string()),
            )
            .grow(1.0)
            .min_w(0.0)
            .font(type_::MONO_CAPTION)
            .color(if found { p.muted } else { p.faint }),
        )
        .child(badge(
            p,
            if found { "Установлен" } else { "Нет" }.to_string(),
            if found { p.success } else { p.faint },
            if found { p.success_soft } else { p.hover },
        ))
}

pub(crate) fn page(p: Paint, s: &State) -> El {
    let refresh_label = if s.busy.accounts {
        "Обновление…"
    } else {
        "Обновить"
    };

    let header = col()
        .w_full()
        .gap(6.0)
        .child(page_header(
            p,
            "Аккаунты и CLI",
            "Локальные CLI-рантаймы, авторизация и текущие лимиты провайдеров.",
            vec![button_with_icon(
                p,
                "accounts-refresh",
                refresh_label,
                Btn::Secondary,
                Some(&crate::icons::REFRESH),
                |s| refresh_accounts_page(s),
            )],
        ))
        .children(s.accounts_error.as_ref().map(|err| message_line(p, true, err)));

    let runtimes_panel = panel(p)
        .child(card_title(
            p,
            "Локальные CLI",
            Some("Обнаруженные исполняемые файлы в системе"),
        ))
        .child(match &s.runtimes {
            None => empty_state(p, "Нажмите «Обновить», чтобы просканировать установленные CLI."),
            Some(rt) => col()
                .w_full()
                .gap(6.0)
                .child(runtime_row(p, "Codex", rt.codex_path.as_deref()))
                .child(runtime_row(p, "OpenCode", rt.opencode_path.as_deref()))
                .child(runtime_row(p, "Claude", rt.claude_path.as_deref()))
                .child(runtime_row(p, "Grok", rt.grok_path.as_deref()))
                .child(runtime_row(p, "Antigravity", rt.antigravity_path.as_deref()))
                .child(runtime_row(p, "Devin", rt.devin_path.as_deref()))
                .child(runtime_row(p, "Copilot", rt.copilot_path.as_deref()))
                .child(runtime_row(p, "Cursor", rt.cursor_path.as_deref()))
                .child(runtime_row(p, "Cline", rt.cline_path.as_deref()))
                .child(runtime_row(p, "Mistral", rt.mistral_path.as_deref()))
                .child(runtime_row(p, "Kimi", rt.kimi_path.as_deref()))
                .child(runtime_row(p, "Hermes", rt.hermes_path.as_deref())),
        });

    let mut quotas_col = col().w_full().gap(8.0);
    if s.accounts.is_empty() {
        quotas_col = quotas_col.child(empty_state(
            p,
            "Нет данных по аккаунтам и квотам. Нажмите «Обновить».",
        ));
    } else {
        for acc in &s.accounts {
            let mut card = col()
                .w_full()
                .px(12.0)
                .py(10.0)
                .gap(8.0)
                .radius(radius::MD)
                .fill(p.subtle)
                .border(p.hair, p.border)
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(text(acc.label.clone()).font(type_::LABEL).color(p.text))
                        .child(badge(p, acc.provider.clone(), p.muted, p.hover))
                        .children(acc.email.as_ref().map(|e| {
                            text(e.clone()).font(type_::MONO_CAPTION).color(p.faint)
                        }))
                        .child(el().grow(1.0))
                        .child(badge(
                            p,
                            if acc.signed_in {
                                "Вход выполнен"
                            } else {
                                "Нет входа"
                            }
                            .to_string(),
                            if acc.signed_in { p.success } else { p.warning },
                            if acc.signed_in { p.success_soft } else { p.hover },
                        )),
                );
            if let Some(err) = &acc.error {
                card = card.child(text(err.clone()).font(type_::LABEL).color(p.danger).wrap());
            }
            for w in &acc.windows {
                let pct = (w.remaining_percent / 100.0).clamp(0.0, 1.0) as f32;
                let bar_color = if w.remaining_percent < 15.0 {
                    p.danger
                } else if w.remaining_percent < 40.0 {
                    p.warning
                } else {
                    p.accent
                };
                card = card.child(
                    col()
                        .w_full()
                        .gap(4.0)
                        .child(
                            row()
                                .w_full()
                                .justify_between()
                                .center_y()
                                .child(text(w.label.clone()).font(type_::LABEL).color(p.muted))
                                .child(
                                    text(format!("Осталось {:.0}%", w.remaining_percent))
                                        .font(type_::MONO_CAPTION)
                                        .color(p.text),
                                ),
                        )
                        .child(
                            row()
                                .w_full()
                                .h(6.0)
                                .radius(3.0)
                                .fill(p.hover)
                                .child(
                                    el()
                                        .grow((pct * 100.0).max(1.0))
                                        .h_full()
                                        .radius(3.0)
                                        .fill(bar_color),
                                )
                                .child(el().grow(((1.0 - pct) * 100.0).max(0.0)).h_full()),
                        ),
                );
            }
            quotas_col = quotas_col.child(card);
        }
    }

    let quotas_panel = panel(p)
        .child(card_title(
            p,
            "Аккаунты и квоты",
            Some("Статус авторизации и остаток лимитов по окнам"),
        ))
        .child(quotas_col);

    page_scroll(p)
        .child(header)
        .child(quotas_panel)
        .child(runtimes_panel)
}
