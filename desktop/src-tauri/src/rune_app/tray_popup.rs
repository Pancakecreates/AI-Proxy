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
pub(crate) const POPUP_HEIGHT: f32 = 306.0;

const HEADER_HEIGHT: f32 = 36.0;
const ENDPOINT_ROW_HEIGHT: f32 = 30.0;
const ENDPOINT_SECTION_HEIGHT: f32 = ENDPOINT_ROW_HEIGHT * 2.0;
const ACTIONS_PADDING: f32 = 12.0;
const ACTION_HEIGHT: f32 = 32.0;
const TOGGLE_HEIGHT: f32 = 34.0;
const STATUS_LINE_HEIGHT: f32 = 22.0;
const HAIRLINE: f32 = 1.0;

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

fn update_state(s: &State) -> (bool, bool, bool, bool, bool) {
    let checking = s.busy.update_check;
    let downloading = s.busy.update_download
        || s.update_download.as_ref().is_some_and(|dl| dl.downloading);
    let ready = s
        .update_download
        .as_ref()
        .is_some_and(|dl| dl.ready && !dl.downloading);
    let update_busy = checking || downloading;
    let up_to_date = s.update_info.as_ref().is_some_and(|info| !info.has_update)
        && !update_busy
        && !ready;
    (checking, downloading, ready, update_busy, up_to_date)
}

pub(crate) fn popup_height(s: &State) -> f32 {
    let running = s.status.as_ref().is_some_and(|st| st.running);
    let (_, _, ready, _, up_to_date) = update_state(s);
    let has_error = s.update_error.is_some();
    let mut height = HEADER_HEIGHT
        + HAIRLINE
        + ENDPOINT_SECTION_HEIGHT
        + HAIRLINE
        + ACTIONS_PADDING;
    height += TOGGLE_HEIGHT;
    height += HAIRLINE;
    if running {
        height += ACTION_HEIGHT;
    }
    height += ACTION_HEIGHT;
    height += ACTION_HEIGHT;
    if up_to_date {
        height += STATUS_LINE_HEIGHT;
    }
    if has_error {
        height += STATUS_LINE_HEIGHT;
    }
    if ready {
        height += ACTION_HEIGHT;
    }
    height += HAIRLINE;
    height += ACTION_HEIGHT;
    height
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
        .h(ACTION_HEIGHT)
        .px(10.0)
        .gap(9.0)
        .center_y()
        .radius(radius::SM)
        .hover(p.subtle)
        .on_press(on_press)
        .child(icon(ic, 13.0).color(color).a11y_hidden())
        .child(
            text(label)
                .key("label")
                .font(TextStyle::new(12.0, 500.0))
                .color(color)
                .a11y_hidden(),
        )
}

fn endpoint_row(
    p: Paint,
    s: &State,
    name: &'static str,
    port: u16,
    suffix: &'static str,
    active: bool,
    key: &'static str,
    url: String,
) -> El {
    let copied = s.copied_link == Some(key);
    let label = crate::i18n::tr(p, &format!("Скопировать адрес {name}")).into_owned();
    row()
        .key(key)
        .role("button")
        .label(label)
        .checked(copied)
        .focusable(true)
        .w_full()
        .h(ENDPOINT_ROW_HEIGHT)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .justify_between()
        .hover(p.subtle)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            tx.copy(url.clone());
            s.copied_link = Some(key);
        })
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(
                    el()
                        .size(6.0, 6.0)
                        .radius(3.0)
                        .fill(if active { p.success } else { p.border_strong })
                        .a11y_hidden(),
                )
                .child(
                    text(name)
                        .font(TextStyle::new(11.5, 500.0))
                        .color(p.text),
                ),
        )
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(
                    icon(
                        if copied {
                            &crate::icons::CHECK
                        } else {
                            &crate::icons::COPY
                        },
                        11.0,
                    )
                    .color(if copied { p.success } else { p.faint })
                    .a11y_hidden(),
                )
                .child(
                    text(format!(":{port}{suffix}"))
                        .font(TextStyle::new(11.0, 400.0).mono())
                        .color(p.muted),
                ),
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
        .h(HEADER_HEIGHT)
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
                .child(
                    el()
                        .size(6.0, 6.0)
                        .radius(3.0)
                        .fill(status_color)
                        .a11y_hidden(),
                )
                .child(
                    text(status_label)
                        .font(TextStyle::new(11.0, 500.0))
                        .color(p.muted),
                ),
        );

    let host = s.settings.host.as_str();
    let endpoints = col()
        .w_full()
        .key("tray-endpoints")
        .child(endpoint_row(
            p,
            s,
            "Anthropic",
            s.settings.anthropic_port,
            "",
            running && s.settings.enable_anthropic,
            "tray-copy-anthropic",
            format!("http://{host}:{}", s.settings.anthropic_port),
        ))
        .child(endpoint_row(
            p,
            s,
            "OpenAI",
            s.settings.openai_port,
            "/v1",
            running && s.settings.enable_openai,
            "tray-copy-openai",
            format!("http://{host}:{}/v1", s.settings.openai_port),
        ));

    let (checking, downloading, ready, update_busy, up_to_date) = update_state(s);
    let percent = s
        .update_download
        .as_ref()
        .map(|dl| dl.percent.clamp(0.0, 100.0))
        .unwrap_or(0.0);
    let update_label = if checking {
        crate::i18n::tr(p, "Проверяем обновления…").into_owned()
    } else if downloading {
        if p.lang == crate::i18n::Lang::En {
            format!("Downloading… {percent:.0}%")
        } else {
            format!("Скачивание… {percent:.0}%")
        }
    } else {
        crate::i18n::tr(p, "Проверить обновления").into_owned()
    };
    let update_error = s.update_error.clone();

    let mut actions = col().w_full().gap(0.0).px(6.0).py(0.0);
    actions = actions
        .child(el().w_full().h(6.0).a11y_hidden())
        .child(
            row()
                .key("tray-proxy-toggle")
            .role("switch")
            .label(crate::i18n::tr(p, "Прокси"))
            .checked(running)
            .focusable(true)
            .w_full()
            .h(TOGGLE_HEIGHT)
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
        )
        .child(el().w_full().h(6.0).a11y_hidden())
        .child(el().w_full().h(HAIRLINE).fill(p.border).a11y_hidden());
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
        .child(action_button(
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
        ))
        .child(action_button(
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
            row()
                .key("tray-update-none")
                .w_full()
                .h(STATUS_LINE_HEIGHT)
                .px(10.0)
                .center_y()
                .child(
                    text(crate::i18n::tr(p, "У вас последняя версия"))
                        .font(TextStyle::new(11.0, 400.0))
                        .color(p.success),
                ),
        );
    }
    if let Some(err) = update_error {
        actions = actions.child(
            row()
                .key("tray-update-error")
                .w_full()
                .h(STATUS_LINE_HEIGHT)
                .px(10.0)
                .center_y()
                .child(
                    text(truncate_chars(&err, 52))
                        .font(TextStyle::new(11.0, 400.0))
                        .color(p.danger),
                ),
        );
    }
    if ready {
        let version = s.update_download.as_ref().map(|dl| dl.version.clone());
        let install_label = version
            .filter(|v| !v.trim().is_empty())
            .map(|v| {
                if p.lang == crate::i18n::Lang::En {
                    format!("Update to v{v}")
                } else {
                    format!("Обновить до v{v}")
                }
            })
            .unwrap_or_else(|| {
                crate::i18n::tr(p, "Установить обновление").into_owned()
            });
        actions = actions.child(action_button(
            p,
            "tray-install-update",
            &install_label,
            &crate::icons::ROTATE_CCW,
            p.accent,
            |s: &mut State, _tx: &mut Tx| install_update(s),
        ));
    }
    actions = actions
        .child(el().w_full().h(HAIRLINE).fill(p.border).a11y_hidden())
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
                .child(el().w_full().h(HAIRLINE).fill(p.border).a11y_hidden())
                .child(endpoints)
                .child(el().w_full().h(HAIRLINE).fill(p.border).a11y_hidden())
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
        let pos = popup_position(tray, (264, 306), work_area);
        assert!(pos.1 + 306 <= 1040, "popup must stay inside work area: {pos:?}");
        assert!(pos.0 + 264 <= 1920, "popup must stay inside work area: {pos:?}");
        assert!(pos.1 < 1040 - 306);
    }

    #[test]
    fn popup_opens_below_top_taskbar() {
        let work_area = [0, 40, 1920, 1040];
        let tray = Some([900, 4, 24, 32]);
        let pos = popup_position(tray, (264, 306), work_area);
        assert_eq!(pos.1, 48);
    }

    #[test]
    fn popup_handles_side_taskbar_and_tiny_work_area() {
        let left = popup_position(Some([2, 500, 32, 24]), (264, 306), [40, 0, 1000, 800]);
        assert_eq!(left.0, 48);
        let tiny = popup_position(Some([10, 10, 8, 8]), (264, 306), [0, 0, 100, 100]);
        assert_eq!(tiny, (8, 8));
    }

    #[test]
    fn popup_falls_back_to_bottom_right_without_tray_rect() {
        let pos = popup_position(None, (264, 306), [0, 0, 1920, 1040]);
        assert_eq!(pos, (1920 - 264 - 8, 1040 - 306 - 8));
    }

    #[test]
    fn popup_height_tracks_visible_rows_without_bottom_gap() {
        let mut state = State::new(None, None, true);
        crate::state::apply_demo(&mut state);
        let with_running_ready = popup_height(&state);
        assert_eq!(with_running_ready, 306.0);
        state.status = None;
        state.update_download = None;
        let compact = popup_height(&state);
        assert_eq!(compact, 242.0);
    }
}
