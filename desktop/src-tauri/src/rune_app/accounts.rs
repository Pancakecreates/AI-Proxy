//! Accounts, CLI runtimes, custom ACP agents and registry page.

use ai_proxy_desktop_lib::facade::AccountQuotaReport;
use rune::tok::{radius, type_};
use rune::{El, Icon, TextStyle, Tx, col, el, icon, row, text, text_input};

use crate::common::{
    Btn, badge, button, button_with_icon, card_title, empty_state, error_line, message_line,
    page_header, page_scroll, panel, toggle,
};
use crate::icons::brand_badge;
use crate::state::{
    State, acp_login_start_action, acp_logout_action,
    add_provider_account_action, add_registry_agent_action, download_runtime_action,
    login_provider_action, refresh_accounts_page, regenerate_machine_action,
    remove_account_action, remove_custom_acp_agent_action, request_acp_auth_for,
    request_acp_registry, save_custom_acp_agent_action, toggle_provider_enabled_action,
};
use crate::theme::{Paint, truncate_chars};

/// Lucide-style Download glyph for CLI/ACP download buttons.
static ICON_DOWNLOAD: Icon = Icon {
    name: "ai-proxy-download",
    view: 16.0,
    body: r#"<path d="M8 2.6V10.4M5 7.7L8 10.7L11 7.7M3 13.2H13" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Lucide-style LogIn glyph for sign-in buttons.
static ICON_LOGIN: Icon = Icon {
    name: "ai-proxy-login",
    view: 16.0,
    body: r#"<path d="M6.4 2.8H4.2A1.3 1.3 0 0 0 2.9 4.1V11.9A1.3 1.3 0 0 0 4.2 13.2H6.4M10 5L13 8M10 11L13 8M7.2 8H13" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Lucide-style LogOut glyph for sign-out buttons.
static ICON_LOGOUT: Icon = Icon {
    name: "ai-proxy-logout",
    view: 16.0,
    body: r#"<path d="M9.6 2.8H11.8A1.3 1.3 0 0 1 13.1 4.1V11.9A1.3 1.3 0 0 1 11.8 13.2H9.6M7 5L4 8M7 11L4 8M3 8H9" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

struct ProviderInfo {
    key: &'static str,
    label: &'static str,
    brand: &'static str,
    loginable: bool,
    downloadable: bool,
}

/// Mirrors React `PROVIDERS_CATALOG` (v0.12.0) flags; Cursor is kept as a
/// Rune-side addition because the backend detects its CLI.
const PROVIDERS: &[ProviderInfo] = &[
    ProviderInfo { key: "devin", label: "Devin CLI", brand: "devin", loginable: true, downloadable: true },
    ProviderInfo { key: "antigravity", label: "Antigravity (Gemini)", brand: "gemini", loginable: true, downloadable: true },
    ProviderInfo { key: "claude", label: "Claude Code", brand: "claude", loginable: false, downloadable: false },
    ProviderInfo { key: "opencode", label: "OpenCode", brand: "opencode", loginable: true, downloadable: true },
    ProviderInfo { key: "grok", label: "Grok Build (xAI)", brand: "grok", loginable: true, downloadable: true },
    ProviderInfo { key: "codex", label: "Codex (ChatGPT)", brand: "openai", loginable: true, downloadable: true },
    ProviderInfo { key: "copilot", label: "GitHub Copilot", brand: "copilot", loginable: true, downloadable: true },
    ProviderInfo { key: "cursor", label: "Cursor", brand: "cursor", loginable: true, downloadable: true },
    ProviderInfo { key: "cline", label: "Cline", brand: "cline", loginable: true, downloadable: true },
    ProviderInfo { key: "mistral", label: "Mistral Vibe", brand: "mistral", loginable: true, downloadable: true },
    ProviderInfo { key: "kimi", label: "Kimi Code", brand: "kimi", loginable: true, downloadable: false },
    ProviderInfo { key: "hermes", label: "Hermes", brand: "hermes", loginable: true, downloadable: false },
];

struct AccountDisplay {
    id: String,
    label: String,
    email: Option<String>,
    managed: bool,
    dir: String,
}

fn runtime_path(s: &State, key: &str) -> Option<String> {
    let rt = s.runtimes.as_ref()?;
    let path = match key {
        "devin" => rt.devin_path.as_deref(),
        "antigravity" => rt.antigravity_path.as_deref(),
        "opencode" => rt.opencode_path.as_deref(),
        "grok" => rt.grok_path.as_deref(),
        "codex" => rt.codex_path.as_deref(),
        "copilot" => rt.copilot_path.as_deref(),
        "cursor" => rt.cursor_path.as_deref(),
        "cline" => rt.cline_path.as_deref(),
        "mistral" => rt.mistral_path.as_deref(),
        "kimi" => rt.kimi_path.as_deref(),
        "hermes" => rt.hermes_path.as_deref(),
        "claude" => rt.claude_path.as_deref(),
        _ => None,
    };
    path.map(str::to_string)
}

fn provider_enabled(s: &State, key: &str) -> bool {
    match key {
        "devin" => s.settings.enable_devin,
        "antigravity" => s.settings.enable_antigravity,
        "opencode" => s.settings.enable_opencode,
        "grok" => s.settings.enable_grok,
        "codex" => s.settings.enable_codex,
        "copilot" => s.settings.enable_copilot,
        "cursor" => s.settings.enable_cursor,
        "cline" => s.settings.enable_cline,
        "mistral" => s.settings.enable_mistral,
        "kimi" => s.settings.enable_kimi,
        "hermes" => s.settings.enable_hermes,
        "claude" => s.settings.enable_claude,
        _ => false,
    }
}

fn accounts_for_provider(s: &State, key: &str) -> Vec<AccountDisplay> {
    let mut out: Vec<AccountDisplay> = s
        .settings
        .provider_accounts
        .get(key)
        .map(|list| {
            list.iter()
                .map(|a| AccountDisplay {
                    id: a.id.clone(),
                    label: a.label.clone(),
                    email: a.email.clone(),
                    managed: a.managed,
                    dir: a.profile_dir.clone(),
                })
                .collect()
        })
        .unwrap_or_default();
    if key == "antigravity" {
        // React always merges the saved legacy list with the runtimes snapshot
        // (dedup by id) instead of falling back only when one side is empty.
        let mut legacy: Vec<AccountDisplay> = s
            .settings
            .antigravity_accounts
            .iter()
            .map(|a| AccountDisplay {
                id: a.id.clone(),
                label: a.label.clone(),
                email: a.email.clone(),
                managed: a.managed,
                dir: a.gemini_dir.clone(),
            })
            .collect();
        if let Some(rt) = &s.runtimes {
            legacy.extend(rt.antigravity_accounts.iter().map(|a| AccountDisplay {
                id: a.id.clone(),
                label: a.label.clone(),
                email: a.email.clone(),
                managed: a.managed,
                dir: a.gemini_dir.clone(),
            }));
        }
        for acc in legacy {
            if !out.iter().any(|a| a.id == acc.id) {
                out.push(acc);
            }
        }
    }
    out
}

/// Looks up install progress either by bare key (agent id / provider key) or
/// by the React-era `acp:<id>` prefix used for registry installs.
fn progress_for<'a>(
    map: &'a std::collections::HashMap<String, (String, f32)>,
    key: &str,
) -> Option<&'a (String, f32)> {
    map.get(key).or_else(|| map.get(&format!("acp:{key}")))
}

fn quota_for<'a>(s: &'a State, provider: &str, account_id: Option<&str>) -> Option<&'a AccountQuotaReport> {
    let key = match account_id {
        Some(id) => format!("{provider}:{id}"),
        None => provider.to_string(),
    };
    s.accounts.iter().find(|q| q.account_key == key)
}

fn action_button(
    p: Paint,
    key: String,
    label: impl Into<String>,
    style: Btn,
    ic: Option<&'static Icon>,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let raw: String = label.into();
    let label = crate::i18n::tr(p, &raw).into_owned();
    let (fill, hover, fg) = match style {
        Btn::Primary => (p.accent, p.accent.alpha(0.90), p.accent_fg),
        Btn::Secondary => (p.subtle, p.hover, p.text),
        Btn::Danger => (p.danger_soft, p.danger.alpha(0.22), p.danger),
        Btn::Ghost => (p.subtle, p.hover, p.text),
    };
    let mut b = row()
        .key(key)
        .role("button")
        .label(label.clone())
        .focusable(true)
        .h(30.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .radius(radius::SM)
        .fill(fill)
        .hover(hover)
        .on_press(on_press);
    if let Some(ic) = ic {
        b = b.child(icon(ic, 12.0).color(fg).a11y_hidden());
    }
    b.child(
        text(label)
            .key("label")
            .font(type_::LABEL)
            .color(fg)
            .a11y_hidden(),
    )
}


/// Translates backend-produced quota labels/notes (English) for the Russian UI.
fn quota_text(p: Paint, raw: &str) -> String {
    if p.lang == crate::i18n::Lang::En {
        return raw.to_string();
    }
    match raw {
        "Daily limit" => return "Дневной лимит".to_string(),
        "Weekly limit" => return "Недельный лимит".to_string(),
        "Session limit" => return "Лимит сессии".to_string(),
        "Monthly limit" => return "Месячный лимит".to_string(),
        _ => {}
    }
    for (en, ru) in [
        (" · Weekly Limit Remaining", " · недельный лимит"),
        (" · Five Hour Limit Remaining", " · лимит 5 часов"),
        (" · Daily Limit Remaining", " · дневной лимит"),
        (" · Session Limit Remaining", " · лимит сессии"),
    ] {
        if let Some(rest) = raw.strip_suffix(en) {
            return format!("{rest}{ru}");
        }
    }
    if let Some(rest) = raw.strip_prefix("Devin limits were last updated ") {
        if let Some(time) = rest.strip_suffix(" — run Devin CLI for fresh values.") {
            let time = time
                .replace(" h ago", " ч назад")
                .replace(" m ago", " мин назад")
                .replace(" ago", " назад");
            return format!("Лимиты Devin обновлялись {time} — запустите Devin CLI для свежих данных.");
        }
    }
    raw.to_string()
}

fn sign_in_badge(p: Paint, report: &AccountQuotaReport) -> El {
    if report.signed_in {
        badge(p, "Вход выполнен".to_string(), p.success, p.success_soft)
    } else {
        badge(p, "Ожидает входа".to_string(), p.warning, p.hover)
    }
}

fn quota_bars(p: Paint, report: &AccountQuotaReport) -> El {
    let mut col_bars = col().w_full().gap(10.0);
    if let Some(err) = &report.error {
        col_bars = col_bars.child(
            text(quota_text(p, err))
                .font(type_::LABEL)
                .color(p.muted)
                .wrap(),
        );
    }
    for w in &report.windows {
        let pct = (w.remaining_percent / 100.0).clamp(0.0, 1.0) as f32;
        let bar_color = if w.remaining_percent < 15.0 {
            p.danger
        } else if w.remaining_percent < 40.0 {
            p.warning
        } else {
            p.accent
        };
        let mut win = col()
            .w_full()
            .gap(4.0)
            .padding(10.0)
            .radius(radius::MD)
            .fill(p.subtle)
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .center_y()
                    .gap(8.0)
                    .child(
                        text(quota_text(p, &w.label))
                            .font(type_::LABEL)
                            .color(p.muted)
                            .grow(1.0)
                            .min_w(0.0),
                    )
                    .child(
                        text(if p.lang == crate::i18n::Lang::En {
                            format!("Remaining {:.0}%", w.remaining_percent)
                        } else {
                            format!("Осталось {:.0}%", w.remaining_percent)
                        })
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
            );
        if let Some(reset) = &w.resets_at {
            let reset_label = if p.lang == crate::i18n::Lang::En {
                format!("Resets: {}", crate::theme::short_time(reset))
            } else {
                format!("Сброс: {}", crate::theme::short_time(reset))
            };
            win = win.child(
                text(reset_label)
                    .font(type_::LABEL)
                    .color(p.faint),
            );
        }
        col_bars = col_bars.child(win);
    }
    col_bars
}

fn input_field(p: Paint, label: &str, control: El) -> El {
    let label = crate::i18n::tr(p, label).into_owned();
    col()
        .gap(4.0)
        .grow(1.0)
        .min_w(140.0)
        .child(text(label).font(type_::LABEL).color(p.muted))
        .child(control)
}

fn settings_input(p: Paint, field: El) -> El {
    field
        .single_line()
        .color(p.text)
        .grow(1.0)
        .h(30.0)
        .padding(8.0)
        .radius(radius::MD)
        .fill(p.subtle)
}

pub(crate) fn page(p: Paint, s: &State) -> El {
    let refresh_label = if s.busy.accounts {
        "Обновление…"
    } else {
        "Проверить лимиты"
    };
    let header = col()
        .w_full()
        .gap(6.0)
        .child(page_header(
            p,
            "Аккаунты и CLI",
            "Вход в аккаунты внутри приложения, квоты и автоустановка недостающих движков ACP и CLI.",
            vec![button_with_icon(
                p,
                "accounts-refresh",
                refresh_label,
                Btn::Secondary,
                Some(&crate::icons::REFRESH),
                |s| {
                    refresh_accounts_page(s);
                    if !s.acp_registry_loaded {
                        request_acp_registry(s);
                    }
                },
            )],
        ))
        .children(
            s.accounts_feedback
                .as_ref()
                .map(|(ok, msg)| message_line(p, !*ok, msg)),
        )
        .children(s.accounts_error.as_ref().map(|err| {
            let msg = if p.lang == crate::i18n::Lang::En {
                format!("Failed to load data: {err}")
            } else {
                format!("Не удалось получить данные: {err}")
            };
            message_line(p, true, &msg)
        }));

    // --- Providers and managed accounts -----------------------------------
    let mut providers_col = col().w_full().gap(0.0);
    for (pi, info) in PROVIDERS.iter().enumerate() {
        let exe = runtime_path(s, info.key);
        let enabled = provider_enabled(s, info.key);
        let accounts = accounts_for_provider(s, info.key);
        let def_report = quota_for(s, info.key, None);
        let install_prog = progress_for(&s.runtime_install_progress, info.key);
        let installing = install_prog.is_some();
        let busy_dl = s.account_busy.as_deref() == Some(format!("dl-{}", info.key).as_str());
        if pi > 0 {
            providers_col = providers_col.child(el().w_full().h(p.hair).fill(p.border).a11y_hidden());
        }
        let mut row_actions = row().gap(5.0).center_y().flex_wrap();
        if exe.is_none() && info.downloadable {
            let key = info.key.to_string();
            row_actions = row_actions.child(action_button(
                p,
                format!("accounts-download-{}", info.key),
                if busy_dl || installing { "Установка…" } else { "Скачать CLI" }.to_string(),
                Btn::Secondary,
                Some(&ICON_DOWNLOAD),
                move |s, _tx| download_runtime_action(s, key.clone()),
            ));
        }
        if exe.is_some() && info.loginable && info.key != "antigravity" {
            let key = info.key.to_string();
            let signed_in = def_report.is_some_and(|q| q.signed_in);
            row_actions = row_actions.child(action_button(
                p,
                format!("accounts-login-{}", info.key),
                if signed_in { "Обновить вход" } else { "Войти" }.to_string(),
                Btn::Secondary,
                Some(&ICON_LOGIN),
                move |s, _tx| login_provider_action(s, key.clone(), None),
            ));
        }
        if exe.is_some() && info.loginable {
            let key = info.key.to_string();
            row_actions = row_actions.child(action_button(
                p,
                format!("accounts-add-{}", info.key),
                "Добавить аккаунт".to_string(),
                Btn::Secondary,
                Some(&crate::icons::PLUS),
                move |s, _tx| add_provider_account_action(s, key.clone()),
            ));
        }
        if exe.is_some()
            && matches!(info.key, "devin" | "grok" | "codex")
            && def_report.is_some_and(|q| q.signed_in)
        {
            let confirm_key = format!("remove:{}:default", info.key);
            let confirming = s.confirm_account_action.as_deref() == Some(confirm_key.as_str());
            let key_string = info.key.to_string();
            let confirm_clone = confirm_key.clone();
            row_actions = row_actions.child(action_button(
                p,
                format!("accounts-logout-{}", info.key),
                if confirming { "Подтвердить" } else { "Выйти" }.to_string(),
                Btn::Danger,
                Some(&ICON_LOGOUT),
                move |s, _tx| {
                    if s.confirm_account_action.as_deref() == Some(confirm_clone.as_str()) {
                        remove_account_action(s, key_string.clone(), None, false);
                    } else {
                        s.confirm_account_action = Some(confirm_clone.clone());
                    }
                },
            ));
        }
        let provider_toggle_key = info.key.to_string();
        let switch = el()
            .key(format!("provider-toggle-{}", info.key))
            .role("switch")
            .label(if p.lang == crate::i18n::Lang::En {
                format!("Enable provider {}", info.label)
            } else {
                format!("Включить провайдера {}", info.label)
            })
            .checked(enabled)
            .focusable(true)
            .size(38.0, 22.0)
            .on_press(move |s: &mut State| toggle_provider_enabled_action(s, &provider_toggle_key))
            .child(toggle(p, enabled).a11y_hidden());
        row_actions = row_actions.child(switch);

        let mut provider_block = col().w_full().gap(8.0).px(10.0).py(10.0).child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .justify_between()
                .flex_wrap()
                .child(
                    row()
                        .gap(10.0)
                        .center_y()
                        .grow(1.0)
                        .min_w(0.0)
                        .child(brand_badge(p, &[info.brand, info.key, info.label], 20.0))
                        .child(
                            col()
                                .gap(2.0)
                                .grow(1.0)
                                .min_w(0.0)
                                .child(
                                    row()
                                        .gap(6.0)
                                        .center_y()
                                        .child(
                                            text(info.label)
                                                .font(TextStyle::new(12.5, 500.0))
                                                .color(p.text),
                                        )
                                        .children((!accounts.is_empty()).then(|| {
                                            badge(
                                                p,
                                                if p.lang == crate::i18n::Lang::En {
                                                    format!("{} acc.", accounts.len())
                                                } else {
                                                    format!("{} акк.", accounts.len())
                                                },
                                                p.muted,
                                                p.subtle,
                                            )
                                        })),
                                )
                                .child(
                                    text(
                                        install_prog
                                            .map(|(msg, pct)| format!("{msg} ({pct:.0}%)"))
                                            .or_else(|| exe.clone().map(|e| truncate_chars(&e, 72)))
                                            .unwrap_or_else(|| {
                                                if p.lang == crate::i18n::Lang::En {
                                                    "CLI not found on disk".to_string()
                                                } else {
                                                    "CLI не найден на диске".to_string()
                                                }
                                            }),
                                    )
                                    .font(if installing {
                                        type_::LABEL
                                    } else {
                                        type_::MONO_CAPTION
                                    })
                                    .color(if installing { p.accent } else { p.faint })
                                    .wrap(),
                                ),
                        ),
                )
                .child(row_actions),
        );

        if let Some(report) = def_report {
            if report.signed_in || !report.windows.is_empty() || report.error.is_some() {
                let mut block = col()
                    .w_full()
                    .gap(6.0)
                    .pl(30.0)
                    .child(
                        row()
                            .gap(8.0)
                            .center_y()
                            .flex_wrap()
                            .child(
                                text(
                                    report
                                        .email
                                        .clone()
                                        .unwrap_or_else(|| report.label.clone()),
                                )
                                .font(type_::LABEL)
                                .color(p.text),
                            )
                            .child(sign_in_badge(p, report)),
                    );
                block = block.child(quota_bars(p, report));
                provider_block = provider_block.child(block);
            }
        }

        for acc in &accounts {
            let report = quota_for(s, info.key, Some(&acc.id));
            let signed_in = report.is_some_and(|q| q.signed_in);
            let busy_login = s.account_busy.as_deref()
                == Some(format!("login-{}-{}", info.key, acc.id).as_str());
            let busy_out = s.account_busy.as_deref()
                == Some(format!("out-{}-{}", info.key, acc.id).as_str());
            let busy_regen = s.account_busy.as_deref()
                == Some(format!("regen-{}-{}", info.key, acc.id).as_str());
            let mut actions = row().gap(4.0).center_y().flex_wrap();
            if let Some(url) = report.and_then(|q| q.verification_url.clone()) {
                let url_clone = url.clone();
                actions = actions.child(action_button(
                    p,
                    format!("accounts-open-verify-{}-{}", info.key, acc.id),
                    "Подтвердить".to_string(),
                    Btn::Secondary,
                    None,
                    move |_s, tx| {
                        let _ = tx.open_url(&url_clone);
                    },
                ));
            }
            let login_provider = info.key.to_string();
            let login_id = acc.id.clone();
            actions = actions.child(action_button(
                p,
                format!("accounts-login-{}-{}", info.key, acc.id),
                if busy_login {
                    "Вход…".to_string()
                } else if signed_in {
                    "Обновить".to_string()
                } else {
                    "Войти".to_string()
                },
                Btn::Secondary,
                None,
                move |s, _tx| {
                    login_provider_action(s, login_provider.clone(), Some(login_id.clone()))
                },
            ));
            let regen_confirm_key = format!("regen:{}:{}", info.key, acc.id);
            if acc.managed {
                let confirming =
                    s.confirm_account_action.as_deref() == Some(regen_confirm_key.as_str());
                let provider = info.key.to_string();
                let id = acc.id.clone();
                let confirm_key = regen_confirm_key.clone();
                actions = actions.child(action_button(
                    p,
                    format!("accounts-regen-{}-{}", info.key, acc.id),
                    if confirming {
                        "Подтвердить ID".to_string()
                    } else if busy_regen {
                        "ID…".to_string()
                    } else {
                        "Новый ID".to_string()
                    },
                    if confirming { Btn::Danger } else { Btn::Secondary },
                    None,
                    move |s, _tx| {
                        if s.confirm_account_action.as_deref() == Some(confirm_key.as_str()) {
                            regenerate_machine_action(s, provider.clone(), id.clone());
                        } else {
                            s.confirm_account_action = Some(confirm_key.clone());
                        }
                    },
                ));
            }
            let remove_confirm_key = format!("remove:{}:{}", info.key, acc.id);
            let confirming_remove =
                s.confirm_account_action.as_deref() == Some(remove_confirm_key.as_str());
            let remove_provider = info.key.to_string();
            let remove_id = acc.id.clone();
            let delete_files = acc.managed;
            let confirm_key = remove_confirm_key.clone();
            actions = actions.child(action_button(
                p,
                format!("accounts-remove-{}-{}", info.key, acc.id),
                if confirming_remove {
                    "Удалить?".to_string()
                } else if busy_out {
                    "…".to_string()
                } else {
                    "Удалить".to_string()
                },
                Btn::Danger,
                None,
                move |s, _tx| {
                    if s.confirm_account_action.as_deref() == Some(confirm_key.as_str()) {
                        remove_account_action(
                            s,
                            remove_provider.clone(),
                            Some(remove_id.clone()),
                            delete_files,
                        );
                    } else {
                        s.confirm_account_action = Some(confirm_key.clone());
                    }
                },
            ));

            let mut acc_block = col()
                .w_full()
                .gap(6.0)
                .pl(30.0)
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .justify_between()
                        .flex_wrap()
                        .child(
                            col()
                                .gap(1.0)
                                .grow(1.0)
                                .min_w(0.0)
                                .child(
                                    text(
                                        report
                                            .and_then(|q| q.email.clone())
                                            .or_else(|| acc.email.clone())
                                            .unwrap_or_else(|| acc.label.clone()),
                                    )
                                    .font(type_::LABEL)
                                    .color(p.text),
                                )
                                .child(
                                    text(truncate_chars(&acc.dir, 70))
                                        .font(type_::MONO_CAPTION)
                                        .color(p.faint),
                                ),
                        )
                        .child(actions),
                );
            if let Some(q) = report {
                acc_block = acc_block.child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(sign_in_badge(p, q)),
                );
                acc_block = acc_block.child(quota_bars(p, q));
            }
            provider_block = provider_block.child(acc_block);
        }

        providers_col = providers_col.child(provider_block);
    }

    let providers_panel = panel(p)
        .gap(0.0)
        .child(
            col()
                .w_full()
                .gap(4.0)
                .pb(8.0)
                .child(card_title(
                    p,
                    "Провайдеры и аккаунты",
                    Some(
                        "Вход в CLI на этом компьютере и управляемые аккаунты с изолированными лимитами.",
                    ),
                )),
        )
        .child(providers_col);

    // --- Other limits (accounts outside the CLI catalog) ------------------
    let other_quotas: Vec<&AccountQuotaReport> = s
        .accounts
        .iter()
        .filter(|q| {
            !q.account_key.contains(':') && !PROVIDERS.iter().any(|p| p.key == q.provider)
        })
        .collect();
    let other_limits_panel = (!other_quotas.is_empty()).then(|| {
        let en = p.lang == crate::i18n::Lang::En;
        let mut body = col().w_full().gap(0.0);
        for (oi, q) in other_quotas.iter().enumerate() {
            if oi > 0 {
                body = body.child(el().w_full().h(p.hair).fill(p.border).a11y_hidden());
            }
            let status = if q.signed_in {
                q.email
                    .clone()
                    .unwrap_or_else(|| crate::i18n::tr(p, "Вход выполнен").into_owned())
            } else {
                crate::i18n::tr(p, "Вход не выполнен").into_owned()
            };
            let windows_label = if q.windows.is_empty() {
                crate::i18n::tr(p, "нет данных о квоте").into_owned()
            } else if en {
                format!(
                    "{} {}",
                    q.windows.len(),
                    if q.windows.len() == 1 {
                        "quota window"
                    } else {
                        "quota windows"
                    }
                )
            } else {
                format!("{} окон лимита", q.windows.len())
            };
            let mut item = col()
                .w_full()
                .gap(6.0)
                .px(10.0)
                .py(10.0)
                .child(
                    row()
                        .w_full()
                        .gap(10.0)
                        .center_y()
                        .justify_between()
                        .flex_wrap()
                        .child(
                            row()
                                .gap(10.0)
                                .center_y()
                                .grow(1.0)
                                .min_w(0.0)
                                .child(brand_badge(
                                    p,
                                    &["custom", q.provider.as_str(), q.label.as_str()],
                                    17.0,
                                ))
                                .child(
                                    col()
                                        .gap(2.0)
                                        .grow(1.0)
                                        .min_w(0.0)
                                        .child(
                                            text(q.label.clone())
                                                .font(TextStyle::new(12.5, 500.0))
                                                .color(p.text),
                                        )
                                        .child(
                                            text(status)
                                                .font(type_::LABEL)
                                                .color(p.faint)
                                                .wrap(),
                                        ),
                                ),
                        )
                        .child(
                            text(windows_label)
                                .font(type_::LABEL)
                                .color(p.faint),
                        ),
                );
            if !q.windows.is_empty() {
                item = item.child(quota_bars(p, q));
            }
            if let Some(err) = &q.error {
                item = item.child(
                    text(quota_text(p, err))
                        .font(type_::LABEL)
                        .color(p.muted)
                        .wrap(),
                );
            }
            body = body.child(item);
        }
        panel(p)
            .gap(0.0)
            .child(
                col().w_full().gap(4.0).pb(8.0).child(card_title(
                    p,
                    "Другие лимиты",
                    Some(
                        "Аккаунты вне каталога CLI — например, подписка Claude, найденная на этом компьютере.",
                    ),
                )),
            )
            .child(body)
    });

    // --- Custom ACP agents ------------------------------------------------
    let mut custom_col = col().w_full().gap(8.0);
    if s.settings.custom_acp_agents.is_empty() {
        custom_col = custom_col.child(empty_state(
            p,
            "Custom ACP агенты не добавлены. Добавьте свой CLI или установите агента из реестра.",
        ));
    } else {
        for agent in &s.settings.custom_acp_agents {
            let status = s.acp_auth.get(&agent.id);
            let flow = s.acp_login.get(&agent.id);
            let busy_login =
                s.account_busy.as_deref() == Some(format!("acp-login-{}", agent.id).as_str());
            let busy_logout =
                s.account_busy.as_deref() == Some(format!("acp-logout-{}", agent.id).as_str());
            let mut actions = row().gap(4.0).center_y().flex_wrap();
            let login_id = agent.id.clone();
            actions = actions.child(action_button(
                p,
                format!("acp-login-{}", agent.id),
                if busy_login {
                    "Вход…".to_string()
                } else {
                    "Войти".to_string()
                },
                Btn::Secondary,
                Some(&ICON_LOGIN),
                move |s, _tx| acp_login_start_action(s, login_id.clone()),
            ));
            let status_id = agent.id.clone();
            actions = actions.child(action_button(
                p,
                format!("acp-check-{}", agent.id),
                "Проверить вход".to_string(),
                Btn::Ghost,
                None,
                move |s, _tx| request_acp_auth_for(s, vec![status_id.clone()]),
            ));
            if status.is_some_and(|st| st.is_kilo) || status.is_some_and(|st| st.signed_in.is_some()) {
                let logout_id = agent.id.clone();
                actions = actions.child(action_button(
                    p,
                    format!("acp-logout-{}", agent.id),
                    if busy_logout {
                        "Выход…".to_string()
                    } else {
                        "Выйти".to_string()
                    },
                    Btn::Secondary,
                    None,
                    move |s, _tx| acp_logout_action(s, logout_id.clone()),
                ));
            }
            let confirm_key = format!("remove-acp:{}", agent.id);
            let confirming =
                s.confirm_account_action.as_deref() == Some(confirm_key.as_str());
            let remove_id = agent.id.clone();
            actions = actions.child(action_button(
                p,
                format!("acp-remove-{}", agent.id),
                if confirming {
                    "Удалить?".to_string()
                } else {
                    "Удалить".to_string()
                },
                Btn::Danger,
                None,
                move |s, _tx| {
                    if s.confirm_account_action.as_deref() == Some(confirm_key.as_str()) {
                        remove_custom_acp_agent_action(s, remove_id.clone());
                    } else {
                        s.confirm_account_action = Some(confirm_key.clone());
                    }
                },
            ));

            let reg_icon = s
                .acp_registry
                .iter()
                .find(|a| {
                    a.id == agent.id || a.name.to_lowercase() == agent.name.to_lowercase()
                })
                .and_then(|a| a.icon_url.clone());
            let _ = reg_icon;
            let mut agent_icon = el()
                .size(20.0, 20.0)
                .radius(5.0)
                .center()
                .a11y_hidden();
            agent_icon = agent_icon.child(brand_badge(
                p,
                &[
                    agent.name.as_str(),
                    agent.id.as_str(),
                    agent.command.as_str(),
                ],
                15.0,
            ));
            let mut card = col()
                .w_full()
                .gap(6.0)
                .px(10.0)
                .py(8.0)
                .radius(radius::MD)
                .fill(p.subtle)
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .justify_between()
                        .flex_wrap()
                        .child(
                            row()
                                .gap(10.0)
                                .center_y()
                                .grow(1.0)
                                .min_w(0.0)
                                .child(agent_icon)
                                .child(
                                    col()
                                        .gap(2.0)
                                        .grow(1.0)
                                        .min_w(0.0)
                                        .child(
                                            row()
                                                .gap(6.0)
                                                .center_y()
                                                .child(
                                                    text(agent.name.clone())
                                                        .font(type_::LABEL)
                                                        .color(p.text),
                                                )
                                                .children((!agent.enabled).then(|| {
                                                    badge(p, "Выкл", p.faint, p.hover)
                                                })),
                                        )
                                        .child(
                                            text(truncate_chars(
                                                &format!(
                                                    "{} {}",
                                                    agent.command,
                                                    agent.args.join(" ")
                                                ),
                                                80,
                                            ))
                                            .font(type_::MONO_CAPTION)
                                            .color(p.faint)
                                            .wrap(),
                                        ),
                                ),
                        )
                        .child(actions),
                );
            if let Some(st) = status {
                let label = match st.signed_in {
                    Some(true) => st
                        .email
                        .clone()
                        .unwrap_or_else(|| "Вход выполнен".to_string()),
                    Some(false) => "Нет входа".to_string(),
                    None => "Статус входа неизвестен".to_string(),
                };
                card = card.child(
                    text(crate::i18n::tr(p, &label))
                        .font(type_::LABEL)
                        .color(if st.signed_in == Some(false) {
                            p.warning
                        } else {
                            p.muted
                        }),
                );
            }
            if let Some(flow) = flow {
                if flow.phase == "waiting" {
                    let mut flow_col = col().w_full().gap(4.0).child(
                        text(crate::i18n::tr(p, "Откройте ссылку и введите код:"))
                            .font(type_::LABEL)
                            .color(p.muted),
                    );
                    if let Some(url) = &flow.verification_url {
                        let url_clone = url.clone();
                        let url_copy = url.clone();
                        flow_col = flow_col.child(
                            row()
                                .w_full()
                                .gap(6.0)
                                .center_y()
                                .child(
                                    text(truncate_chars(url, 64))
                                        .font(type_::MONO_CAPTION)
                                        .color(p.text)
                                        .grow(1.0)
                                        .min_w(0.0),
                                )
                                .child(action_button(
                                    p,
                                    format!("acp-open-url-{}", agent.id),
                                    "Открыть".to_string(),
                                    Btn::Secondary,
                                    None,
                                    move |_s, tx| {
                                        let _ = tx.open_url(&url_clone);
                                    },
                                ))
                                .child(action_button(
                                    p,
                                    format!("acp-copy-url-{}", agent.id),
                                    "Копировать".to_string(),
                                    Btn::Secondary,
                                    None,
                                    move |_s, tx| {
                                        tx.copy(url_copy.clone());
                                    },
                                )),
                        );
                    }
                    if let Some(code) = &flow.code {
                        let code_clone = code.clone();
                        flow_col = flow_col.child(
                            row()
                                .w_full()
                                .gap(6.0)
                                .center_y()
                                .child(
                                    text(code.clone())
                                        .font(TextStyle::new(12.0, 600.0).mono())
                                        .color(p.text)
                                        .grow(1.0),
                                )
                                .child(action_button(
                                    p,
                                    format!("acp-copy-code-{}", agent.id),
                                    "Копировать код".to_string(),
                                    Btn::Secondary,
                                    None,
                                    move |_s, tx| tx.copy(code_clone.clone()),
                                )),
                        );
                    }
                    card = card.child(flow_col);
                } else if let Some(err) = &flow.error {
                    card = card.child(error_line(p, err));
                } else if let Some(msg) = &flow.message {
                    card = card.child(
                        text(msg.clone())
                            .font(type_::LABEL)
                            .color(p.success)
                            .wrap(),
                    );
                }
            }
            custom_col = custom_col.child(card);
        }
    }

    let mut custom_panel = panel(p)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .justify_between()
                .flex_wrap()
                .child(card_title(
                    p,
                    "Custom ACP агенты",
                    Some("Подключение ACP-совместимых CLI: команда, аргументы, окружение и вход."),
                ))
                .child(button(
                    p,
                    "acp-form-toggle",
                    if s.acp_form_open { "Скрыть форму" } else { "Добавить" },
                    Btn::Secondary,
                    |s| s.acp_form_open = !s.acp_form_open,
                )),
        )
        .child(custom_col);
    if s.acp_form_open {
        let name_input = settings_input(
            p,
            text_input(&s.acp_new_name, type_::BODY)
                .key("acp-name-input")
                .label(crate::i18n::tr(p, "Название ACP-агента"))
                .placeholder(crate::i18n::tr(p, "Название"), p.faint),
        )
        .on_edit(|s: &mut State| &mut s.acp_new_name);
        let command_input = settings_input(
            p,
            text_input(&s.acp_new_command, type_::BODY)
                .key("acp-command-input")
                .label(crate::i18n::tr(p, "Команда ACP-агента"))
                .placeholder(crate::i18n::tr(p, "Команда или путь к exe"), p.faint),
        )
        .on_edit(|s: &mut State| &mut s.acp_new_command);
        let args_input = settings_input(
            p,
            text_input(&s.acp_new_args, type_::BODY)
                .key("acp-args-input")
                .label(crate::i18n::tr(p, "Аргументы ACP-агента"))
                .placeholder("acp", p.faint),
        )
        .on_edit(|s: &mut State| &mut s.acp_new_args);
        let cwd_input = settings_input(
            p,
            text_input(&s.acp_new_cwd, type_::BODY)
                .key("acp-cwd-input")
                .label(crate::i18n::tr(p, "Рабочая директория агента"))
                .placeholder(crate::i18n::tr(p, "Необязательно"), p.faint),
        )
        .on_edit(|s: &mut State| &mut s.acp_new_cwd);
        let auth_input = settings_input(
            p,
            text_input(&s.acp_new_auth, type_::BODY)
                .key("acp-auth-input")
                .label(crate::i18n::tr(p, "Метод авторизации ACP"))
                .placeholder(crate::i18n::tr(p, "Необязательно"), p.faint),
        )
        .on_edit(|s: &mut State| &mut s.acp_new_auth);
        let env_input = text_input(&s.acp_new_env, type_::BODY)
            .key("acp-env-input")
            .label(crate::i18n::tr(p, "Окружение ACP-агента"))
            .placeholder(crate::i18n::tr(p, "KEY=VALUE, по одному на строку"), p.faint)
            .color(p.text)
            .w_full()
            .min_h(54.0)
            .padding(8.0)
            .radius(radius::MD)
            .fill(p.subtle)
            .on_edit(|s: &mut State| &mut s.acp_new_env);
        custom_panel = custom_panel.child(
            col()
                .w_full()
                .gap(8.0)
                .padding(10.0)
                .radius(radius::MD)
                .fill(p.subtle)
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .flex_wrap()
                        .child(input_field(p, "Название", name_input))
                        .child(input_field(p, "Команда", command_input))
                        .child(input_field(p, "Аргументы", args_input)),
                )
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .flex_wrap()
                        .child(input_field(p, "Рабочая директория", cwd_input))
                        .child(input_field(p, "Метод авторизации", auth_input)),
                )
                .child(input_field(p, "Окружение (KEY=VALUE)", env_input))
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(button(
                            p,
                            "acp-save",
                            "Добавить агента",
                            Btn::Primary,
                            |s| save_custom_acp_agent_action(s),
                        ))
                        .child(button(p, "acp-cancel", "Отмена", Btn::Ghost, |s| {
                            s.acp_form_open = false;
                        })),
                ),
        );
    }

    // --- ACP registry -----------------------------------------------------
    let registry_search = text_input(&s.acp_registry_search, type_::BODY)
        .key("acp-registry-search")
        .label(crate::i18n::tr(p, "Поиск по реестру ACP"))
        .placeholder(crate::i18n::tr(p, "Поиск по реестру ACP…"), p.faint)
        .single_line()
        .color(p.text)
        .grow(1.0)
        .min_w(200.0)
        .h(30.0)
        .padding(8.0)
        .radius(radius::MD)
        .fill(p.subtle)
        .on_edit(|s: &mut State| &mut s.acp_registry_search);

    let query = s.acp_registry_search.text.trim().to_lowercase();
    let filtered_registry: Vec<_> = s
        .acp_registry
        .iter()
        .filter(|a| {
            query.is_empty()
                || a.name.to_lowercase().contains(&query)
                || a.id.to_lowercase().contains(&query)
                || a.description.to_lowercase().contains(&query)
        })
        .collect();

    let mut registry_panel = panel(p)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .justify_between()
                .flex_wrap()
                .child(card_title(
                    p,
                    "Реестр ACP",
                    Some("Готовые ACP-агенты: npx, uvx или устанавливаемый бинарник."),
                ))
                .child(action_button(
                    p,
                    "acp-registry-refresh".to_string(),
                    if s.acp_registry_loading {
                        "Загрузка…".to_string()
                    } else {
                        "Обновить реестр".to_string()
                    },
                    Btn::Secondary,
                    Some(&crate::icons::REFRESH),
                    |s, _tx| request_acp_registry(s),
                )),
        )
        .child(registry_search);
    if let Some(err) = &s.acp_registry_error {
        registry_panel = registry_panel.child(message_line(
            p,
            true,
            &format!("Не удалось загрузить реестр: {err}"),
        ));
    }
    if s.acp_registry.is_empty() {
        registry_panel = registry_panel.child(empty_state(
            p,
            if s.acp_registry_loading {
                "Загрузка каталога…"
            } else if s.acp_registry_error.is_some() {
                "Нажмите «Обновить реестр», чтобы повторить загрузку."
            } else {
                "Реестр ещё не загружен. Нажмите «Обновить реестр»."
            },
        ));
    } else if filtered_registry.is_empty() {
        registry_panel = registry_panel.child(empty_state(p, "Агенты по запросу не найдены."));
    } else {
        let mut list = col().key("acp-registry-list").w_full().gap(4.0).max_h(420.0).scroll(rune::ScrollSpec::default());
        for agent in filtered_registry.into_iter().take(60) {
            let already = s
                .settings
                .custom_acp_agents
                .iter()
                .any(|c| c.id == agent.id || c.name == agent.name);
            let busy_add =
                s.account_busy.as_deref() == Some(format!("acp-add-{}", agent.id).as_str());
            let install_prog = progress_for(&s.acp_install_progress, &agent.id);
            let installing = busy_add || install_prog.is_some();
            let agent_id = agent.id.clone();
            let add_btn = if already {
                badge(p, "Добавлен".to_string(), p.success, p.success_soft)
            } else {
                action_button(
                    p,
                    format!("acp-registry-add-{}", agent.id),
                    if installing {
                        "Установка…".to_string()
                    } else if agent.has_binary && !agent.has_npx {
                        "Установить".to_string()
                    } else {
                        "Добавить".to_string()
                    },
                    Btn::Secondary,
                    Some(&crate::icons::PLUS),
                    move |s, _tx| add_registry_agent_action(s, agent_id.clone()),
                )
            };
            let mut tags = row().gap(4.0).center_y();
            if agent.has_npx {
                let tip = crate::i18n::tr(
                    p,
                    "Запускается через npx: пакет скачается при первом обращении. Требуется установленный Node.js.",
                )
                .into_owned();
                tags = tags.child(badge(p, "npx", p.muted, p.subtle).help(tip));
            }
            if agent.has_uvx {
                let tip = crate::i18n::tr(
                    p,
                    "Запускается через uvx: пакет скачается при первом обращении. Требуется установленный Python/uv.",
                )
                .into_owned();
                tags = tags.child(badge(p, "uvx", p.muted, p.subtle).help(tip));
            }
            if agent.has_binary {
                let tip = crate::i18n::tr(
                    p,
                    "Бинарный файл будет скачан и установлен автоматически.",
                )
                .into_owned();
                tags = tags.child(badge(p, "binary", p.muted, p.subtle).help(tip));
            }
            // Rune loads remote `iconUrl` images only on web targets; on native
            // the element keeps its fill and the brand glyph child stays visible.
            let mut agent_icon = el()
                .size(24.0, 24.0)
                .radius(5.0)
                .center()
                .a11y_hidden();
            agent_icon = agent_icon.child(brand_badge(
                p,
                &[agent.id.as_str(), agent.name.as_str()],
                16.0,
            ));
            let mut info = col()
                .gap(2.0)
                .grow(1.0)
                .min_w(0.0)
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .flex_wrap()
                        .child(
                            text(agent.name.clone())
                                .font(type_::LABEL)
                                .color(p.text),
                        )
                        .children((!agent.version.is_empty()).then(|| {
                            text(format!("v{}", agent.version))
                                .font(type_::MONO_CAPTION)
                                .color(p.faint)
                        }))
                        .child(tags),
                )
                .child(
                    text(truncate_chars(&agent.description, 160))
                        .font(type_::LABEL)
                        .color(p.muted)
                        .wrap(),
                );
            if let Some((msg, pct)) = install_prog {
                let clamped = pct.clamp(0.0, 100.0);
                info = info
                    .child(
                        text(format!("{msg} ({pct:.0}%)"))
                            .font(type_::LABEL)
                            .color(p.accent)
                            .wrap(),
                    )
                    .child(
                        row()
                            .w_full()
                            .h(4.0)
                            .radius(2.0)
                            .fill(p.hover)
                            .child(
                                el()
                                    .grow(clamped.max(4.0))
                                    .h_full()
                                    .radius(2.0)
                                    .fill(p.accent),
                            )
                            .child(el().grow((100.0 - clamped).max(0.0)).h_full()),
                    );
            }
            list = list.child(
                row()
                    .w_full()
                    .gap(10.0)
                    .center_y()
                    .justify_between()
                    .flex_wrap()
                    .px(8.0)
                    .py(4.0)
                    .radius(radius::MD)
                    .fill(p.subtle)
                    .child(
                        row()
                            .gap(8.0)
                            .center_y()
                            .grow(1.0)
                            .min_w(0.0)
                            .child(agent_icon)
                            .child(info),
                    )
                    .child(add_btn),
            );
        }
        registry_panel = registry_panel.child(list);
    }

    // --- Local CLI runtimes ------------------------------------------------
    let runtimes_panel = panel(p)
        .child(card_title(
            p,
            "Локальные CLI",
            Some("Обнаруженные исполняемые файлы в системе"),
        ))
        .child(match &s.runtimes {
            None => empty_state(p, "Нажмите «Проверить лимиты», чтобы просканировать установленные CLI."),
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

    page_scroll(p)
        .child(header)
        .child(providers_panel)
        .children(other_limits_panel)
        .child(crate::settings::external_providers_panel(p, s))
        .child(custom_panel)
        .child(registry_panel)
        .child(runtimes_panel)
}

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
                path.map(|s| truncate_chars(s, 72)).unwrap_or_else(|| {
                    if p.lang == crate::i18n::Lang::En {
                        "Not found".to_string()
                    } else {
                        "Не найден".to_string()
                    }
                }),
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
