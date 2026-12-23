//! Overview gateway cards: connection details and copyable client configs.

use ai_proxy_desktop_lib::facade::GatewayConfigState;
use rune::tok::type_;
use rune::{El, TextStyle, col, el, icon, row, text};

use crate::common::{Btn, button, card_title, message_line, panel};
use crate::icons::{CHECK, COPY, brand_badge};
use crate::state::{
    State, regenerate_api_key_action, remove_gateway_action, write_gateway_action,
};
use crate::theme::{Paint, card_fill, truncate_chars};

struct GatewayCard {
    brand: &'static str,
    title: &'static str,
    subtitle: &'static str,
    active: bool,
    gateway: &'static str,
    file_label: String,
    preview: String,
    copy: String,
    model: Option<String>,
    config_key: &'static str,
    copy_key: &'static str,
    create_key: &'static str,
}

fn mask_token(token: &str) -> String {
    let chars: Vec<char> = token.chars().collect();
    if chars.len() > 10 {
        let head: String = chars.iter().take(5).collect();
        let tail: String = chars.iter().skip(chars.len() - 4).collect();
        format!("{head}…{tail}")
    } else {
        "••••••••".to_string()
    }
}

fn claude_snippet(base_url: &str, token: &str) -> String {
    let doc = serde_json::json!({
        "env": {
            "ANTHROPIC_BASE_URL": base_url,
            "ANTHROPIC_AUTH_TOKEN": token,
        }
    });
    serde_json::to_string_pretty(&doc).unwrap_or_default()
}

fn opencode_snippet(base_url: &str, token: &str) -> String {
    let doc = serde_json::json!({
        "providers": {
            "aiproxy": {
                "name": "AI Proxy (local)",
                "package": "@opencode/ai/providers/openai-compatible",
                "settings": {
                    "baseURL": base_url,
                    "apiKey": token,
                },
                "discovery": { "format": "openrouter" },
            }
        }
    });
    serde_json::to_string_pretty(&doc).unwrap_or_default()
}

fn quote(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| format!("\"{value}\""))
}

fn codex_snippet(openai_url: &str, token: &str, model: Option<&str>) -> String {
    let root = openai_url.trim_end_matches('/');
    let root = root.strip_suffix("/v1").unwrap_or(root);
    let mut lines = vec!["model_provider = \"aiproxy\"".to_string()];
    if let Some(m) = model.filter(|m| !m.trim().is_empty()) {
        lines.push(format!("model = {}", quote(m)));
    }
    lines.push(String::new());
    lines.push("[model_providers.aiproxy]".to_string());
    lines.push("name = \"AI Proxy\"".to_string());
    lines.push(format!("base_url = {}", quote(openai_url)));
    lines.push("wire_api = \"responses\"".to_string());
    lines.push(format!(
        "model_catalog_url = {}",
        quote(&format!("{root}/codex-catalog.json"))
    ));
    lines.push(String::new());
    lines.push("[model_providers.aiproxy.auth]".to_string());
    if cfg!(target_os = "windows") {
        lines.push("command = \"cmd.exe\"".to_string());
        lines.push(format!("args = [\"/c\", {}]", quote(&format!("echo {token}"))));
    } else {
        lines.push("command = \"sh\"".to_string());
        lines.push(format!("args = [\"-c\", {}]", quote(&format!("echo {token}"))));
    }
    lines.join("\n")
}

fn token_of(s: &State) -> String {
    s.settings
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or("local-proxy")
        .to_string()
}

/// Three gateway cards: Anthropic, OpenAI/Codex and OpenCode.
pub(crate) fn gateway_panel(p: Paint, s: &State) -> El {
    let status = s.status.as_ref();
    let running = status.is_some_and(|st| st.running);
    let anthropic_url = status
        .and_then(|st| st.anthropic_url.clone())
        .unwrap_or_else(|| format!("http://{}:{}", s.settings.host, s.settings.anthropic_port));
    let openai_url = status
        .and_then(|st| st.openai_url.clone())
        .unwrap_or_else(|| {
            let port = if s.settings.openai_port != s.settings.anthropic_port {
                s.settings.openai_port
            } else {
                s.settings.anthropic_port
            };
            format!("http://{}:{port}/v1", s.settings.host)
        });
    let token = token_of(s);
    let preview_token = mask_token(&token);
    let want = s.settings.default_model.as_str();
    let codex_model = s
        .models
        .iter()
        .find(|m| {
            m.qualified_id == want || m.gateway_id == want || m.native_id == want
        })
        .or_else(|| s.models.first())
        .map(|m| m.gateway_id.clone());

    let claude = GatewayCard {
        brand: "claude",
        title: "Anthropic Gateway",
        subtitle: "Claude Desktop · Claude Code",
        active: running && s.settings.enable_anthropic,
        gateway: "claude",
        file_label: "~/.claude/settings.json · env".to_string(),
        preview: claude_snippet(&anthropic_url, &preview_token),
        copy: claude_snippet(&anthropic_url, &token),
        model: None,
        config_key: "gw-claude-config",
        copy_key: "gw-claude-copy",
        create_key: "gw-claude-create",
    };
    let codex = GatewayCard {
        brand: "openai",
        title: "OpenAI · Codex Gateway",
        subtitle: "/v1/chat/completions · /v1/responses",
        active: running && s.settings.enable_openai,
        gateway: "codex",
        file_label: "~/.codex/config.toml · [model_providers.aiproxy]".to_string(),
        preview: codex_snippet(&openai_url, &preview_token, codex_model.as_deref()),
        copy: codex_snippet(&openai_url, &token, codex_model.as_deref()),
        model: codex_model,
        config_key: "gw-openai-config",
        copy_key: "gw-openai-copy",
        create_key: "gw-codex-create",
    };
    let opencode = GatewayCard {
        brand: "opencode",
        title: "OpenCode",
        subtitle: "OpenCode через OpenAI API",
        active: running && s.settings.enable_openai,
        gateway: "opencode",
        file_label: "~/.config/opencode/opencode.jsonc · providers.aiproxy".to_string(),
        preview: opencode_snippet(&openai_url, &preview_token),
        copy: opencode_snippet(&openai_url, &token),
        model: None,
        config_key: "gw-opencode-config",
        copy_key: "gw-opencode-copy",
        create_key: "gw-opencode-create",
    };

    let regen_label = if s.confirm_regenerate_key {
        "Нажмите ещё раз"
    } else {
        "Перегенерировать токен"
    };
    let token_copied = s.copied_link == Some("gw-main-token");
    let token_for_copy = token.clone();
    let token_copy_button = el()
        .key("gw-main-token")
        .role("button")
        .label(crate::i18n::tr(p, "Скопировать токен").into_owned())
        .focusable(true)
        .size(30.0, 30.0)
        .center()
        .radius(5.0)
        .hover(p.subtle)
        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
            tx.copy(token_for_copy.clone());
            s.copied_link = Some("gw-main-token");
        })
        .child(
            icon(if token_copied { &CHECK } else { &COPY }, 12.0)
                .color(if token_copied { p.success } else { p.faint })
                .a11y_hidden(),
        );
    let token_bar = row()
        .key("gateway-token-bar")
        .w_full()
        .gap(8.0)
        .center_y()
        .justify_between()
        .child(
            row()
                .gap(8.0)
                .center_y()
                .grow(1.0)
                .min_w(0.0)
                .child(text(crate::i18n::tr(p, "API-токен")).font(type_::LABEL).color(p.faint))
                .child(
                    text(preview_token.clone())
                        .font(type_::BODY.mono())
                        .color(p.text)
                        .truncate(),
                ),
        )
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(token_copy_button)
                .child(button(
                    p,
                    "gw-regenerate-token",
                    regen_label,
                    Btn::Secondary,
                    |s| {
                        if s.confirm_regenerate_key {
                            regenerate_api_key_action(s);
                        } else {
                            s.confirm_regenerate_key = true;
                        }
                    },
                )),
        );

    // Full-width connection block: both primary gateway URLs and the shared API token
    // with their copy/regenerate actions. Harness configs follow below it.
    let main = panel(p)
        .key("gateway-main")
        .child(card_title(
            p,
            "Подключение",
            Some("Основные адреса шлюза и общий API-токен для всех клиентов"),
        ))
        .child(
            col()
                .w_full()
                .child(copy_value_row(
                    p,
                    s,
                    "Anthropic",
                    anthropic_url.clone(),
                    anthropic_url.clone(),
                    "gw-claude-url",
                    "gw-claude-url-row".to_string(),
                ))
                .child(el().w_full().h(p.hair).fill(p.border).a11y_hidden())
                .child(copy_value_row(
                    p,
                    s,
                    "OpenAI",
                    openai_url.clone(),
                    openai_url.clone(),
                    "gw-openai-url",
                    "gw-openai-url-row".to_string(),
                )),
        )
        .child(el().w_full().h(p.hair).fill(p.border).a11y_hidden())
        .child(token_bar);

    let mut section = col()
        .key("gateway-panel")
        .w_full()
        .gap(10.0)
        .child(main)
        .child(
            row()
                .key("gateway-grid")
                .w_full()
                .gap(8.0)
                .auto_fill_columns(300.0)
                .radius(8.0)
                .clip_rounded(8.0)
                .child(gateway_column(p, s, &claude))
                .child(gateway_column(p, s, &codex))
                .child(gateway_column(p, s, &opencode)),
        );
    if let Some((ok, message)) = &s.gateway_message {
        section = section.child(message_line(p, !*ok, message).key("gateway-message"));
    }
    section
}

fn copy_value_row(
    p: Paint,
    s: &State,
    label: &'static str,
    display: String,
    copy_text: String,
    key: &'static str,
    prefix: String,
) -> El {
    let copied = s.copied_link == Some(key);
    let copy_for_value = copy_text.clone();
    let role_label = crate::i18n::tr(p, &format!("Скопировать {label}")).into_owned();
    let display_label = crate::i18n::tr(p, label).into_owned();
    let value = row()
        .key(format!("{prefix}-value"))
        .role("button")
        .label(role_label.clone())
        .focusable(true)
        .grow(1.0)
        .min_w(0.0)
        .h(30.0)
        .center_y()
        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
            tx.copy(copy_for_value.clone());
            s.copied_link = Some(key);
        })
        .child(
            text(truncate_chars(&display, 34))
                .font(type_::BODY.mono())
                .color(if copied { p.success } else { p.text })
                .a11y_hidden(),
        );
    let icon_copy = copy_text.clone();
    let copy_button = el()
        .key(key)
        .role("button")
        .label(role_label)
        .focusable(true)
        .size(30.0, 30.0)
        .center()
        .radius(5.0)
        .hover(p.subtle)
        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
            tx.copy(icon_copy.clone());
            s.copied_link = Some(key);
        })
        .child(
            icon(if copied { &CHECK } else { &COPY }, 12.0)
                .color(if copied { p.success } else { p.faint })
                .a11y_hidden(),
        );
    row()
        .key(prefix)
        .w_full()
        .min_h(26.0)
        .gap(8.0)
        .center_y()
        .child(
            text(display_label)
                .w(68.0)
                .font(type_::LABEL)
                .color(p.faint)
                .truncate(),
        )
        .child(value)
        .child(copy_button)
}

fn compact_copy_button(
    p: Paint,
    s: &State,
    key: &'static str,
    copied_text: String,
) -> El {
    let copied = s.copied_link == Some(key);
    let raw_label = if copied { "Готово" } else { "Копировать" };
    let label = crate::i18n::tr(p, raw_label).into_owned();
    let text_for_click = copied_text.clone();
    el()
        .key(key)
        .role("button")
        .label(label.clone())
        .focusable(true)
        .h(30.0)
        .px(8.0)
        .gap(5.0)
        .center_y()
        .radius(5.0)
        .hover(p.subtle)
        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
            tx.copy(text_for_click.clone());
            s.copied_link = Some(key);
        })
        .child(
            icon(if copied { &CHECK } else { &COPY }, 11.0)
                .color(if copied { p.success } else { p.muted })
                .a11y_hidden(),
        )
        .child(
            text(label)
                .font(type_::LABEL)
                .color(if copied { p.success } else { p.muted })
                .a11y_hidden(),
        )
}

fn gateway_column(p: Paint, s: &State, card: &GatewayCard) -> El {
    let status_label = match card.active {
        true => crate::i18n::tr(p, "работает"),
        false => crate::i18n::tr(p, "выкл"),
    };
    let (dot, state_label, state_color) = if card.active {
        (p.success, status_label, p.faint)
    } else {
        (p.border_strong, status_label, p.faint)
    };
    let header = row()
        .w_full()
        .gap(8.0)
        .justify_between()
        .child(
            row()
                .gap(8.0)
                .center_y()
                .grow(1.0)
                .min_w(0.0)
                .child(brand_badge(p, &[card.brand], 22.0))
                .child(
                    col()
                        .gap(1.0)
                        .grow(1.0)
                        .min_w(0.0)
                        .child(
                            text(card.title)
                                .font(TextStyle::new(12.5, 600.0))
                                .color(p.text)
                                .truncate(),
                        )
                        .child(
                            text(crate::i18n::tr(p, card.subtitle))
                                .font(type_::LABEL)
                                .color(p.faint)
                                .truncate(),
                        ),
                ),
        )
        .child(
            row()
                .gap(5.0)
                .center_y()
                .child(el().size(6.0, 6.0).radius(3.0).fill(dot).a11y_hidden())
                .child(text(state_label).font(type_::LABEL).color(state_color)),
        );

    let file_label_style = TextStyle::new(10.5, 400.0).mono();
    let config_state = s
        .gateway_configs
        .get(card.gateway)
        .copied()
        .unwrap_or(GatewayConfigState::Missing);
    let mut config_actions = row().gap(6.0).center_y();
    config_actions = config_actions
        .child(compact_copy_button(p, s, card.copy_key, card.copy.clone()))
        .child({
            let gateway = card.gateway;
            let model = card.model.clone();
            let busy = s.gateway_busy == Some(card.gateway);
            match config_state {
                GatewayConfigState::Installed => {
                    let label = if busy { "Удаление…" } else { "Удалить" };
                    button(p, card.create_key, label, Btn::Danger, move |s| {
                        remove_gateway_action(s, gateway)
                    })
                }
                GatewayConfigState::OtherOnly => {
                    let label = if busy { "Сохранение…" } else { "Добавить наши" };
                    button(p, card.create_key, label, Btn::Secondary, move |s| {
                        write_gateway_action(s, gateway, model.clone())
                    })
                }
                GatewayConfigState::Missing => {
                    let label = if busy { "Создание…" } else { "Создать файл" };
                    button(p, card.create_key, label, Btn::Secondary, move |s| {
                        write_gateway_action(s, gateway, model.clone())
                    })
                }
            }
        });

    let body = col()
        .key(format!("gw-{}-card", card.gateway))
        .grow(1.0)
        .min_w(0.0)
        .gap(8.0)
        .padding(14.0)
        .fill(card_fill(p))
        .child(header)
        .child(el().w_full().h(p.hair).fill(p.border).a11y_hidden())
        .child(
            col()
                .w_full()
                .gap(6.0)
                .child(
                    row()
                        .w_full()
                        .h(30.0)
                        .gap(8.0)
                        .center_y()
                        .child(
                            text(card.file_label.clone())
                                .font(file_label_style)
                                .color(p.faint)
                                .grow(1.0)
                                .min_w(0.0)
                                .truncate(),
                        )
                        .child(config_actions),
                ),
        )
        .child(
            col()
                .key(format!("{}-preview", card.config_key))
                .w_full()
                .max_h(176.0)
                .scroll_xy()
                .padding(8.0)
                .radius(5.0)
                .fill(p.bg)
                .child(
                    text(card.preview.clone())
                        .font(TextStyle::new(10.5, 400.0).mono())
                        .color(p.muted)
                        .wrap(),
                ),
        );
    body
}
