//! Crisp stroke icons (16x16 viewBox) mirroring the Lucide set used by the
//! Tauri frontend, plus the AI Proxy logo mark from `TitleBar.tsx`.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use rune::{Color, El, Icon, OwnedIcon, el, icon};

use crate::theme::Paint;

pub static OVERVIEW: Icon = Icon {
    name: "ai-proxy-overview",
    view: 16.0,
    body: r#"<rect x="2" y="2" width="5" height="6" rx="1" stroke="currentColor" stroke-width="1.4"/><rect x="9" y="2" width="5" height="3.5" rx="1" stroke="currentColor" stroke-width="1.4"/><rect x="9" y="7.5" width="5" height="6.5" rx="1" stroke="currentColor" stroke-width="1.4"/><rect x="2" y="10" width="5" height="4" rx="1" stroke="currentColor" stroke-width="1.4"/>"#,
};

pub static CHAT: Icon = Icon {
    name: "ai-proxy-chat",
    view: 16.0,
    body: r#"<path d="M13.5 10.2A1.5 1.5 0 0 1 12 11.7H5l-2.5 2.3V3.8A1.5 1.5 0 0 1 4 2.3h8a1.5 1.5 0 0 1 1.5 1.5v6.4Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/>"#,
};

pub static MODELS: Icon = Icon {
    name: "ai-proxy-models",
    view: 16.0,
    body: r#"<path d="M8 2L13 4.7V11.3L8 14L3 11.3V4.7L8 2Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/><path d="M3 4.7L8 7.5L13 4.7M8 7.5V14" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/>"#,
};

pub static ACCOUNTS: Icon = Icon {
    name: "ai-proxy-accounts",
    view: 16.0,
    body: r#"<circle cx="5.5" cy="9.5" r="2.75" stroke="currentColor" stroke-width="1.4"/><path d="M7.6 7.4L13 2M10.8 4.2L12.6 6" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#,
};

pub static USAGE: Icon = Icon {
    name: "ai-proxy-usage",
    view: 16.0,
    body: r#"<path d="M3 13V8.5M8 13V3.5M13 13V6" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/><path d="M1.75 13.5H14.25" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/>"#,
};

pub static LOGS: Icon = Icon {
    name: "ai-proxy-logs",
    view: 16.0,
    body: r#"<rect x="3" y="2" width="10" height="12" rx="1.5" stroke="currentColor" stroke-width="1.4"/><path d="M5.5 5.5H10.5M5.5 8H10.5M5.5 10.5H8.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

pub static SETTINGS: Icon = Icon {
    name: "ai-proxy-settings",
    view: 24.0,
    body: r#"<path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/><circle cx="12" cy="12" r="3" stroke="currentColor" stroke-width="1.7"/>"#,
};

pub static MORE: Icon = Icon {
    name: "ai-proxy-more",
    view: 16.0,
    body: r#"<circle cx="3.6" cy="8" r="1.25" fill="currentColor"/><circle cx="8" cy="8" r="1.25" fill="currentColor"/><circle cx="12.4" cy="8" r="1.25" fill="currentColor"/>"#,
};

pub static CHEVRON_DOWN: Icon = Icon {
    name: "ai-proxy-chevron-down",
    view: 24.0,
    body: r#"<path d="m6 9 6 6 6-6" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static PLAY: Icon = Icon {
    name: "ai-proxy-play",
    view: 16.0,
    body: r#"<path d="M4.5 3L12.5 8L4.5 13V3Z" fill="currentColor"/>"#,
};

pub static STOP: Icon = Icon {
    name: "ai-proxy-stop",
    view: 16.0,
    body: r#"<rect x="4" y="4" width="8" height="8" rx="1.2" fill="currentColor"/>"#,
};

pub static REFRESH: Icon = Icon {
    name: "ai-proxy-refresh",
    view: 16.0,
    body: r#"<path d="M13 8A5 5 0 1 1 11.5 4.4L13 5.8M13 2.5V5.8H9.7" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static POWER: Icon = Icon {
    name: "ai-proxy-power",
    view: 16.0,
    body: r#"<path d="M8 2.2V7.4" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/><path d="M4.9 4.4A4.3 4.3 0 1 0 11.1 4.4" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
};

pub static SUN: Icon = Icon {
    name: "ai-proxy-sun",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="2.6" stroke="currentColor" stroke-width="1.4"/><path d="M8 1.8V3.2M8 12.8V14.2M1.8 8H3.2M12.8 8H14.2M3.6 3.6L4.6 4.6M11.4 11.4L12.4 12.4M3.6 12.4L4.6 11.4M11.4 4.6L12.4 3.6" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

pub static MOON: Icon = Icon {
    name: "ai-proxy-moon",
    view: 16.0,
    body: r#"<path d="M12.8 9.9A5.2 5.2 0 1 1 6.1 3.2A4.2 4.2 0 0 0 12.8 9.9Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/>"#,
};

pub static MONITOR: Icon = Icon {
    name: "ai-proxy-monitor",
    view: 16.0,
    body: r#"<rect x="2" y="2.8" width="12" height="8" rx="1.2" stroke="currentColor" stroke-width="1.4"/><path d="M5.5 13.2H10.5M8 10.8V13.2" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

pub static MINUS: Icon = Icon {
    name: "ai-proxy-minus",
    view: 16.0,
    body: r#"<path d="M3 8H13" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

pub static SQUARE: Icon = Icon {
    name: "ai-proxy-square",
    view: 16.0,
    body: r#"<rect x="3.5" y="3.5" width="9" height="9" rx="0.8" stroke="currentColor" stroke-width="1.2"/>"#,
};

pub static RESTORE: Icon = Icon {
    name: "ai-proxy-restore",
    view: 16.0,
    body: r#"<rect x="3" y="5.5" width="7.5" height="7.5" rx="0.7" stroke="currentColor" stroke-width="1.2"/><path d="M5.5 5.5V3.5H13V11H10.5" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round"/>"#,
};

pub static ROTATE_CCW: Icon = Icon {
    name: "ai-proxy-rotate-ccw",
    view: 16.0,
    body: r#"<path d="M3 8A5 5 0 1 0 4.5 4.4L3 5.8M3 2.5V5.8H6.3" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ROTATE_CW: Icon = Icon {
    name: "ai-proxy-rotate-cw",
    view: 16.0,
    body: r#"<path d="M13 8A5 5 0 1 1 11.5 4.4L13 5.8M13 2.5V5.8H9.7" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static CLOSE: Icon = Icon {
    name: "ai-proxy-close",
    view: 16.0,
    body: r#"<path d="M4 4L12 12M12 4L4 12" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

pub static SEND: Icon = Icon {
    name: "ai-proxy-send",
    view: 16.0,
    body: r#"<path d="M8 13V3.5M3.8 7.7L8 3.5L12.2 7.7" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static PLUS: Icon = Icon {
    name: "ai-proxy-plus",
    view: 16.0,
    body: r#"<path d="M8 3.2V12.8M3.2 8H12.8" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
};

pub static TRASH: Icon = Icon {
    name: "ai-proxy-trash",
    view: 16.0,
    body: r#"<path d="M3 4.5H13M6 4.5V3H10V4.5M4.5 4.5L5.2 13H10.8L11.5 4.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static COPY: Icon = Icon {
    name: "ai-proxy-copy",
    view: 16.0,
    body: r#"<rect x="5.5" y="5.5" width="8" height="8" rx="1.3" stroke="currentColor" stroke-width="1.3"/><path d="M3.5 10.5H3a1 1 0 0 1-1-1V3a1 1 0 0 1 1-1h6.5a1 1 0 0 1 1 1v.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

pub static CHECK: Icon = Icon {
    name: "ai-proxy-check",
    view: 16.0,
    body: r#"<path d="M3.2 8.4L6.4 11.6L12.8 4.8" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static SPARK: Icon = Icon {
    name: "ai-proxy-spark",
    view: 24.0,
    body: r#"<path d="M12 2.5c.7 4.9 4.6 8.8 9.5 9.5-4.9.7-8.8 4.6-9.5 9.5-.7-4.9-4.6-8.8-9.5-9.5 4.9-.7 8.8-4.6 9.5-9.5Z" fill="currentColor"/>"#,
};

macro_rules! brand_svg {
    ($name:ident, $key:literal, $file:literal) => {
        pub static $name: Icon = Icon::svg(
            concat!("ai-proxy-brand-", $key),
            include_str!(concat!("../../../public/brands/", $file)),
        );
    };
}

brand_svg!(BRAND_ICON_AGENT, "agent", "agent.svg");
brand_svg!(BRAND_ICON_ANTHROPIC, "anthropic", "anthropic.svg");
brand_svg!(BRAND_ICON_CLAUDE, "claude", "claude.svg");
brand_svg!(BRAND_ICON_CLINE, "cline", "cline-icon.svg");
brand_svg!(BRAND_ICON_COHERE, "cohere", "cohere.svg");
brand_svg!(BRAND_ICON_CURSOR, "cursor", "cursor-icon.svg");
brand_svg!(BRAND_ICON_DEEPSEEK, "deepseek", "deepseek.svg");
brand_svg!(BRAND_ICON_DEVIN, "devin", "devin.svg");
brand_svg!(BRAND_ICON_FLEX, "flex", "flex.svg");
brand_svg!(BRAND_ICON_GEMINI, "gemini", "gemini.svg");
brand_svg!(BRAND_ICON_GITLAB, "gitlab", "gitlab.svg");
brand_svg!(BRAND_ICON_GLM, "glm", "glm.svg");
brand_svg!(BRAND_ICON_GROK, "grok", "grok.svg");
brand_svg!(BRAND_ICON_HERMES, "hermes", "hermes.svg");
brand_svg!(BRAND_ICON_HUGGING_FACE, "hugging-face", "hugging-face.svg");
brand_svg!(BRAND_ICON_KILO, "kilo", "kilo.svg");
pub static BRAND_ICON_KIMI: Icon = Icon {
    name: "ai-proxy-brand-kimi",
    view: 256.0,
    body: r##"<rect width="256" height="256" rx="64" fill="#000000"/><path d="M210.112,45.5296 C217.376,45.5296 223.264,51.4176 223.264,58.6816 C223.264,65.9456 217.376,71.8336 210.112,71.8336 L198.5088,71.8336 C197.6512,71.8336 196.96,71.1424 196.96,70.2848 L196.96,58.6816 C196.96,51.4176 202.848,45.5296 210.112,45.5296 Z" fill="#1783FF"/><path d="M136.384,122.112 L186.0096,72.8704 C186.944,71.9424 186.4192,70.08 185.216,70.08 L158.5088,70.08 C158.2208,70.08 157.9392,70.1952 157.7088,70.4256 L104.2368,123.4624 C103.4048,124.2816 102.1696,123.552 102.1696,122.24 L102.1696,71.648 C102.1696,70.7776 101.6,70.08 100.9024,70.08 L82.5024,70.08 C81.8048,70.08 81.2352,70.7776 81.2352,71.648 L81.2352,180.7296 C81.2352,181.6 81.8048,182.2976 82.5024,182.2976 L100.9024,182.2976 C101.6,182.2976 102.1696,181.6 102.1696,180.7296 L102.1696,158.5024 C102.1696,158.0288 102.3424,157.5744 102.6432,157.28 L119.2192,140.832 C119.6224,140.4352 120.1728,140.3776 120.6208,140.672 L164.96,173.3056 C172.224,178.1888 180.3392,181.1904 188.576,182.08 C189.312,182.1568 189.9456,181.4272 189.9456,180.512 L189.9456,159.5776 C189.9456,158.7776 189.4656,158.1248 188.8192,158.0288 C183.968,157.2672 179.2384,155.392 174.9632,152.512 L136.5696,124.7168 C135.776,124.1856 135.6736,122.8096 136.384,122.112 Z" fill="#FFFFFF"/>"##,
};
brand_svg!(BRAND_ICON_META, "meta", "meta.svg");
brand_svg!(BRAND_ICON_MISTRAL, "mistral", "mistral.svg");
brand_svg!(BRAND_ICON_NVIDIA, "nvidia", "nvidia.svg");
brand_svg!(BRAND_ICON_OPENAI, "openai", "openai.svg");
brand_svg!(BRAND_ICON_OPENCODE, "opencode", "opencode-icon.svg");
brand_svg!(BRAND_ICON_OPENROUTER, "openrouter", "openrouter.svg");
brand_svg!(BRAND_ICON_PERPLEXITY, "perplexity", "perplexity.svg");
brand_svg!(BRAND_ICON_QWEN, "qwen", "qwen-icon.svg");
brand_svg!(BRAND_ICON_SERVER, "server", "server.svg");
brand_svg!(BRAND_ICON_TOKENROUTER, "tokenrouter", "tokenrouter.svg");
brand_svg!(BRAND_ICON_VERCEL, "vercel", "vercel.svg");
brand_svg!(BRAND_ICON_VSCODE, "vscode", "vscode.svg");
brand_svg!(BRAND_ICON_WINDSURF, "windsurf", "windsurf.svg");
brand_svg!(BRAND_ICON_X_AI, "x-ai", "x-ai.svg");
brand_svg!(BRAND_ICON_COPILOT, "copilot", "github-copilot.svg");

fn brand_key(hints: &[&str]) -> &'static str {
    const KNOWN: &[&str] = &[
        "claude",
        "anthropic",
        "openai",
        "codex",
        "gemini",
        "antigravity",
        "deepseek",
        "mistral",
        "grok",
        "meta",
        "qwen",
        "cohere",
        "nvidia",
        "perplexity",
        "hugging-face",
        "devin",
        "opencode",
        "copilot",
        "cursor",
        "cline",
        "kimi",
        "kilo",
        "flex",
        "glm",
        "z-ai",
        "openrouter",
        "tokenrouter",
        "gitlab",
        "vercel",
        "hermes",
        "server",
        "agent",
        "vscode",
        "windsurf",
        "x-ai",
    ];
    for hint in hints {
        let lower = hint.trim().to_lowercase();
        if let Some(found) = KNOWN.iter().find(|k| **k == lower) {
            return found;
        }
    }
    for hint in hints {
        let lower = hint.to_lowercase();
        for token in lower.split(|c: char| !c.is_ascii_alphanumeric() && c != '-') {
            if token.is_empty() {
                continue;
            }
            if let Some(found) = KNOWN.iter().find(|k| **k == token) {
                return found;
            }
        }
    }
    match hints.first().map(|h| h.trim().to_lowercase()).as_deref() {
        Some("external") => "server",
        Some("custom" | "acp") => "agent",
        _ => "unknown",
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BrandInk {
    Native,
    InvertInDark,
    Tinted,
}

fn brand_asset(key: &str) -> Option<(&'static Icon, BrandInk)> {
    use BrandInk::{InvertInDark as Invert, Native, Tinted};
    Some(match key {
        "claude" => (&BRAND_ICON_CLAUDE, Native),
        "anthropic" => (&BRAND_ICON_ANTHROPIC, Invert),
        "openai" | "codex" => (&BRAND_ICON_OPENAI, Invert),
        "gemini" | "antigravity" => (&BRAND_ICON_GEMINI, Native),
        "deepseek" => (&BRAND_ICON_DEEPSEEK, Native),
        "mistral" => (&BRAND_ICON_MISTRAL, Native),
        "grok" => (&BRAND_ICON_GROK, Invert),
        "meta" => (&BRAND_ICON_META, Native),
        "qwen" => (&BRAND_ICON_QWEN, Native),
        "cohere" => (&BRAND_ICON_COHERE, Native),
        "nvidia" => (&BRAND_ICON_NVIDIA, Native),
        "perplexity" => (&BRAND_ICON_PERPLEXITY, Native),
        "hugging-face" => (&BRAND_ICON_HUGGING_FACE, Native),
        "devin" => (&BRAND_ICON_DEVIN, Invert),
        "opencode" => (&BRAND_ICON_OPENCODE, Invert),
        "copilot" => (&BRAND_ICON_COPILOT, Invert),
        "cursor" => (&BRAND_ICON_CURSOR, Invert),
        "cline" => (&BRAND_ICON_CLINE, Invert),
        "kimi" => (&BRAND_ICON_KIMI, Native),
        "kilo" => (&BRAND_ICON_KILO, Native),
        "flex" => (&BRAND_ICON_FLEX, Invert),
        "glm" | "z-ai" => (&BRAND_ICON_GLM, Tinted),
        "openrouter" => (&BRAND_ICON_OPENROUTER, Tinted),
        "tokenrouter" => (&BRAND_ICON_TOKENROUTER, Tinted),
        "gitlab" => (&BRAND_ICON_GITLAB, Native),
        "vercel" => (&BRAND_ICON_VERCEL, Invert),
        "hermes" => (&BRAND_ICON_HERMES, Native),
        "server" => (&BRAND_ICON_SERVER, Native),
        "agent" => (&BRAND_ICON_AGENT, Native),
        "vscode" => (&BRAND_ICON_VSCODE, Native),
        "windsurf" => (&BRAND_ICON_WINDSURF, Invert),
        "x-ai" => (&BRAND_ICON_X_AI, Invert),
        _ => return None,
    })
}

fn inverted_brand(key: &'static str, source: &'static Icon) -> OwnedIcon {
    static CACHE: OnceLock<Mutex<HashMap<&'static str, OwnedIcon>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(icon) = cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(key)
        .cloned()
    {
        return icon;
    }

    let mut svg = source.body.to_string();
    let replacements: &[(&str, &str)] = match key {
        "anthropic" => &[("#181818", "#F4F4F5")],
        "cursor" => &[("#26251E", "#F4F4F5")],
        "opencode" => &[("#211E1E", "#F4F4F5"), ("#CFCECD", "#303132")],
        "cline" | "flex" => &[("#18181B", "#F4F4F5")],
        "kimi" => &[],
        _ => &[("#000000", "#F4F4F5"), ("#000", "#F4F4F5")],
    };
    for (from, to) in replacements {
        svg = svg.replace(from, to);
    }
    if key == "windsurf" {
        svg = svg.replace("<path d=", "<path fill=\"#F4F4F5\" d=");
    }
    let owned = OwnedIcon::svg(format!("{}-inverted", source.name), svg);
    cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, owned.clone());
    owned
}

/// Provider mark used in backend lists, model rows and gateway headers.
pub(crate) fn brand_badge(p: Paint, hints: &[&str], size: f32) -> El {
    let key = brand_key(hints);
    if let Some((asset, ink)) = brand_asset(key) {
        let tinted = if p.dark { p.text } else { Color::srgb(0x18181b) };
        return match ink {
            BrandInk::Native => icon(asset, size).a11y_hidden(),
            BrandInk::Tinted => icon(asset, size).color(tinted).a11y_hidden(),
            BrandInk::InvertInDark if p.dark => icon(inverted_brand(key, asset), size).a11y_hidden(),
            BrandInk::InvertInDark => icon(asset, size).a11y_hidden(),
        };
    }

    el()
        .size(size, size)
        .radius(5.0)
        .fill(p.subtle)
        .center()
        .a11y_hidden()
        .child(
            icon(&SPARK, size * 0.58)
                .color(if p.dark { p.muted } else { p.faint })
                .a11y_hidden(),
        )
}

pub static FILE: Icon = Icon {
    name: "ai-proxy-file",
    view: 16.0,
    body: r#"<path d="M4 2.5H9.5L12.5 5.5V13.5H4Z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/><path d="M9.5 2.5V5.5H12.5M6 8.5H10.5M6 11H9" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/>"#,
};

pub static FILES: Icon = Icon {
    name: "ai-proxy-files",
    view: 16.0,
    body: r#"<path d="M5.5 4.5V2.5H10L13 5.5V11.5H11" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"/><rect x="3" y="4.5" width="8.5" height="9" rx="1" stroke="currentColor" stroke-width="1.25"/>"#,
};

pub static FOLDER: Icon = Icon {
    name: "ai-proxy-folder",
    view: 16.0,
    body: r#"<path d="M2.5 4.5A1 1 0 0 1 3.5 3.5H6.5L8 5H12.5A1 1 0 0 1 13.5 6V11.5A1 1 0 0 1 12.5 12.5H3.5A1 1 0 0 1 2.5 11.5Z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/>"#,
};

pub static PENCIL: Icon = Icon {
    name: "ai-proxy-pencil",
    view: 16.0,
    body: r#"<path d="M3 13L3.5 10L10.5 3L13 5.5L6 12.5L3 13Z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/><path d="M9 4.5L11.5 7" stroke="currentColor" stroke-width="1.3"/>"#,
};

pub static EXPORT: Icon = Icon {
    name: "ai-proxy-export",
    view: 16.0,
    body: r#"<path d="M8 2.5V10M5 7.5L8 10.5L11 7.5M3 12.5H13" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static LOGO_MARK: Icon = Icon {
    name: "ai-proxy-logo-mark",
    view: 24.0,
    body: r#"<path d="M5.5 7.5L18 12L5.5 16.5" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/><circle cx="18" cy="12" r="2.4" fill="currentColor"/>"#,
};

pub static LOGO_NODES: Icon = Icon {
    name: "ai-proxy-logo-nodes",
    view: 24.0,
    body: r#"<circle cx="5.5" cy="7.5" r="2.1" fill="currentColor"/><circle cx="5.5" cy="16.5" r="2.1" fill="currentColor"/>"#,
};
