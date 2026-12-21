//! Crisp stroke icons (16x16 viewBox) mirroring the Lucide set used by the
//! Tauri frontend, plus the AI Proxy logo mark from `TitleBar.tsx`.

use rune::Icon;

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
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="2.2" stroke="currentColor" stroke-width="1.4"/><path d="M8 2V3.6M8 12.4V14M2 8H3.6M12.4 8H14M3.76 3.76L4.89 4.89M11.11 11.11L12.24 12.24M3.76 12.24L4.89 11.11M11.11 4.89L12.24 3.76" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#,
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

pub static CLOSE: Icon = Icon {
    name: "ai-proxy-close",
    view: 16.0,
    body: r#"<path d="M4 4L12 12M12 4L4 12" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

pub static SEND: Icon = Icon {
    name: "ai-proxy-send",
    view: 16.0,
    body: r#"<path d="M2.5 8L13.5 3L10.5 13L7.8 9.2L2.5 8Z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/>"#,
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

pub static LOGO_MARK: Icon = Icon {
    name: "ai-proxy-logo-mark",
    view: 24.0,
    body: r#"<path d="M5.5 7.5L18 12L5.5 16.5" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/><circle cx="5.5" cy="7.5" r="2.2" fill="currentColor" opacity="0.72"/><circle cx="5.5" cy="16.5" r="2.2" fill="currentColor" opacity="0.72"/><circle cx="18" cy="12" r="2.5" fill="currentColor"/>"#,
};
