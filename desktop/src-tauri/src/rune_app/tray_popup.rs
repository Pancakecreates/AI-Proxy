//! Custom tray popup window sharing application state with the main window.

use rune::tok::radius;
use rune::{Color, Cx, El, Icon, TextStyle, Tx, col, el, icon, row, text};

use crate::common::toggle;
use crate::state::{
    State, check_updates_from_tray, close_tray_popup, install_update, quit_gracefully,
    restart_proxy, toggle_proxy,
};
use crate::theme::{Paint, paint, truncate_chars};

pub(crate) const POPUP_WIDTH: f32 = 264.0;
pub(crate) const POPUP_HEIGHT: f32 = 314.0;

pub(crate) fn popup_position(
    tray_rect: Option<[i32; 4]>,
    popup_size: (i32, i32),
    work_area: [i32; 4],
) -> (i32, i32) {
    let (pw, ph) = popup_size;
    let [wx, wy, ww, wh] = work_area;
    let margin = 8;
    let gap = 8;
    let min_x = wx + margin;
    let max_x = (wx + ww - pw - margin).max(min_x);
    let min_y = wy + margin;
    let max_y = (wy + wh - ph - margin).max(min_y);
    let clamp = |value: i32, min: i32, max: i32| value.clamp(min, max);

    match tray_rect.filter(|[_, _, w, h]| *w > 0 && *h > 0) {
        Some([tx, ty, tw, th]) => {
            let cx = tx + tw / 2;
            let cy = ty + th / 2;
            let mut x = cx - pw / 2;
            let y;
            if ty >= wy + wh {
                y = ty - ph - gap;
            } else if ty + th <= wy {
                y = ty + th + gap;
            } else if tx >= wx + ww {
                x = tx - pw - gap;
                y = cy - ph / 2;
            } else if tx + tw <= wx {
                x = tx + tw + gap;
                y = cy - ph / 2;
            } else if cy >= wy + wh / 2 {
                y = ty - ph - gap;
            } else {
                y = ty + th + gap;
            }
            (clamp(x, min_x, max_x), clamp(y, min_y, max_y))
        }
        None => (max_x, max_y),
    }
}

fn action_button(
    p: Paint,
    key: &'static str,
    label: &str,
    ic: &'static Icon,
    color: Color,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let label = crate::i18n::tr(p, label).into_owned();
    row()
        .key(key)
        .role("button")
        .label(label.clone())
        .focusable(true)
        .w_full()
        .h(32.0)
        .px(10.0)
        .gap(9.0)
        .center_y()
        .radius(radius::SM)
        .hover(p.subtle)
        .on_press(on_press)
        .child(icon(ic, 13.0).color(color).a11y_hidden())
        .child(
            text(label.to_string())
                .key("label")
                .font(TextStyle::new(12.0, 500.0))
                .color(color)
                .a11y_hidden(),
        )
}

fn endpoint(p: Paint, name: &'static str, port: u16, active: bool) -> El {
    row()
        .gap(6.0)
        .center_y()
        .grow(1.0)
        .min_w(0.0)
        .child(
            el()
                .size(6.0, 6.0)
                .radius(3.0)
                .fill(if active { p.success } else { p.border_strong })
                .a11y_hidden(),
        )
        .child(text(name).font(TextStyle::new(11.0, 400.0)).color(p.text))
        .child(el().grow(1.0))
        .child(
            text(format!(":{port}"))
                .font(TextStyle::new(11.0, 400.0).mono())
                .color(p.muted),
        )
}

pub(crate) fn view(s: &State, cx: &mut Cx<State>) -> El {
    cx.press_cursor(rune::Cursor::Pointer);
    let dark = match s.settings.theme.as_str() {
        "dark" => true,
        "light" => false,
        _ => cx.system_dark(),
    };
    let lang = crate::i18n::resolve(&s.settings.language);
    let mut p = paint(dark, &s.settings.accent, cx.env().scale, lang);
    p.compact = s.settings.density == "compact";
    cx.focus_ring(2.0, 2.0, p.accent);
    let running = s.status.as_ref().is_some_and(|st| st.running);
    let starting = s.status.as_ref().is_some_and(|st| st.starting);
    let models_count = s.status.as_ref().map(|st| st.models_count).unwrap_or(0);
    let status_label = match p.lang {
        crate::i18n::Lang::En => {
            if starting {
                "Starting".to_string()
            } else if running {
                format!("{models_count} models")
            } else {
                "Stopped".to_string()
            }
        }
        crate::i18n::Lang::Ru => {
            if starting {
                "Запуск".to_string()
            } else if running {
                format!("{models_count} мод.")
            } else {
                "Остановлен".to_string()
            }
        }
    };
    let status_color = if starting {
        p.warning
    } else if running {
        p.success
    } else {
        p.faint
    };

    let header = row()
        .w_full()
        .h(36.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .justify_between()
        .fill(p.sidebar)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(
                    el()
                        .size(15.0, 15.0)
                        .a11y_hidden()
                        .child(
                            icon(&crate::icons::LOGO_NODES, 15.0)
                                .color(p.text)
                                .absolute(0.0, 0.0)
                                .a11y_hidden(),
                        )
                        .child(
                            icon(&crate::icons::LOGO_MARK, 15.0)
                                .color(p.accent)
                                .absolute(0.0, 0.0)
                                .a11y_hidden(),
                        ),
                )
                .child(
                    text("AI Proxy")
                        .font(TextStyle::new(12.0, 600.0))
                        .color(p.text),
                ),
        )
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(el().size(6.0, 6.0).radius(3.0).fill(status_color).a11y_hidden())
                .child(
                    text(status_label)
                        .font(TextStyle::new(11.0, 500.0))
                        .color(p.muted),
                ),
        );

    let endpoints = row()
        .w_full()
        .px(12.0)
        .py(7.0)
        .gap(16.0)
        .child(endpoint(
            p,
            "Anthropic",
            s.settings.anthropic_port,
            running && s.settings.enable_anthropic,
        ))
        .child(endpoint(
            p,
            "OpenAI",
            s.settings.openai_port,
            running && s.settings.enable_openai,
        ));

    let checking = s.busy.update_check;
    let downloading = s.busy.update_download
        || s.update_download.as_ref().is_some_and(|dl| dl.downloading);
    let ready = s
        .update_download
        .as_ref()
        .is_some_and(|dl| dl.ready && !dl.downloading);
    let percent = s
        .update_download
        .as_ref()
        .map(|dl| dl.percent.clamp(0.0, 100.0))
        .unwrap_or(0.0);
    let update_busy = checking || downloading;
    let update_label = if checking {
        "Проверяем обновления…".to_string()
    } else if downloading {
        format!("Скачивание… {percent:.0}%")
    } else {
        "Проверить обновления".to_string()
    };
    let up_to_date = s.update_info.as_ref().is_some_and(|info| !info.has_update)
        && !update_busy
        && !ready;
    let update_error = s.update_error.clone();

    let mut actions = col().w_full().gap(1.0).px(6.0).py(6.0);
    actions = actions.child(action_button(
        p,
        "tray-open-window",
        "Открыть окно",
        &crate::icons::MONITOR,
        p.text,
        |s: &mut State, tx: &mut Tx| {
            if let Some(handle) = &s.main_handle {
                handle.open();
            }
            close_tray_popup(s, tx);
        },
    ));
    actions = actions.child(action_button(
        p,
        "tray-check-updates",
        &update_label,
        &crate::icons::REFRESH,
        if update_busy { p.muted } else { p.text },
        |s: &mut State, _tx: &mut Tx| {
            if s.busy.update_check || s.busy.update_download || s.busy.update_install {
                return;
            }
            check_updates_from_tray(s);
        },
    ));
    if up_to_date {
        actions = actions.child(
            text(crate::i18n::tr(p, "У вас последняя версия"))
                .key("tray-update-none")
                .px(10.0)
                .pb(4.0)
                .font(TextStyle::new(11.0, 400.0))
                .color(p.success),
        );
    }
    if let Some(err) = update_error {
        actions = actions.child(
            text(truncate_chars(&err, 120))
                .key("tray-update-error")
                .px(10.0)
                .pb(4.0)
                .font(TextStyle::new(11.0, 400.0))
                .color(p.danger)
                .wrap(),
        );
    }
    if ready {
        let version = s.update_download.as_ref().map(|dl| dl.version.clone());
        let install_label = version
            .filter(|v| !v.trim().is_empty())
            .map(|v| format!("Обновить до v{v}"))
            .unwrap_or_else(|| "Установить обновление".to_string());
        actions = actions.child(action_button(
            p,
            "tray-install-update",
            &install_label,
            &crate::icons::ROTATE_CCW,
            p.accent,
            |s: &mut State, _tx: &mut Tx| install_update(s),
        ));
    }
    actions = actions.child(
        row()
            .key("tray-proxy-toggle")
            .role("switch")
            .label(crate::i18n::tr(p, "Прокси"))
            .checked(running)
            .focusable(true)
            .w_full()
            .h(34.0)
            .px(10.0)
            .gap(8.0)
            .center_y()
            .justify_between()
            .radius(radius::SM)
            .hover(p.subtle)
            .on_press(|s: &mut State, tx: &mut Tx| {
                if s.busy.action || s.status.as_ref().is_some_and(|st| st.starting) {
                    return;
                }
                toggle_proxy(s);
                close_tray_popup(s, tx);
            })
            .child(
                text(crate::i18n::tr(p, "Прокси"))
                    .key("label")
                    .font(TextStyle::new(12.0, 500.0))
                    .color(p.text)
                    .a11y_hidden(),
            )
            .child(toggle(p, running).a11y_hidden()),
    );
    if running {
        actions = actions.child(action_button(
            p,
            "tray-restart-proxy",
            "Перезапустить",
            &crate::icons::ROTATE_CW,
            p.muted,
            |s: &mut State, tx: &mut Tx| {
                if s.busy.action || s.status.as_ref().is_some_and(|st| st.starting) {
                    return;
                }
                restart_proxy(s);
                close_tray_popup(s, tx);
            },
        ));
    }
    actions = actions
        .child(el().w_full().h(p.hair).fill(p.border).a11y_hidden())
        .child(action_button(
            p,
            "tray-quit",
            "Выход",
            &crate::icons::POWER,
            p.danger,
            |s: &mut State, tx: &mut Tx| {
                close_tray_popup(s, tx);
                quit_gracefully(s, tx);
            },
        ));

    el()
        .key("tray-popup-root")
        .w_full()
        .h_full()
        .padding(1.0)
        .fill(Color::TRANSPARENT)
        .child(
            col()
                .w_full()
                .h_full()
                .radius(10.0)
                .fill(if p.dark { p.sidebar } else { p.card })
                .border(p.hair, p.border)
                .clip_rounded(10.0)
                .child(header)
                .child(el().w_full().h(p.hair).fill(p.border).a11y_hidden())
                .child(endpoints)
                .child(el().w_full().h(p.hair).fill(p.border).a11y_hidden())
                .child(actions),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popup_opens_above_bottom_taskbar_and_clamps_to_work_area() {
        let work_area = [0, 0, 1920, 1040];
        let tray = Some([1850, 1044, 24, 32]);
        let pos = popup_position(tray, (264, 314), work_area);
        assert!(pos.1 + 314 <= 1040, "popup must stay inside work area: {pos:?}");
        assert!(pos.0 + 264 <= 1920, "popup must stay inside work area: {pos:?}");
        assert!(pos.1 < 1040 - 314);
    }

    #[test]
    fn popup_opens_below_top_taskbar() {
        let work_area = [0, 40, 1920, 1040];
        let tray = Some([900, 4, 24, 32]);
        let pos = popup_position(tray, (264, 314), work_area);
        assert_eq!(pos.1, 48);
    }

    #[test]
    fn popup_handles_side_taskbar_and_tiny_work_area() {
        let left = popup_position(Some([2, 500, 32, 24]), (264, 314), [40, 0, 1000, 800]);
        assert_eq!(left.0, 48);
        let tiny = popup_position(Some([10, 10, 8, 8]), (264, 314), [0, 0, 100, 100]);
        assert_eq!(tiny, (8, 8));
    }

    #[test]
    fn popup_falls_back_to_bottom_right_without_tray_rect() {
        let pos = popup_position(None, (264, 314), [0, 0, 1920, 1040]);
        assert_eq!(pos, (1920 - 264 - 8, 1040 - 314 - 8));
    }
}
