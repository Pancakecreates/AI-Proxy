//! AI-Proxy design tokens mapped onto Rune colours.
//!
//! Values mirror `desktop/src/index.css`: pure black canvas, #101010 cards,
//! hairline white borders and the copper accent, so the Rune port stays
//! recognisable next to the Tauri build.

use rune::{Color, oklch};

#[derive(Clone, Copy)]
pub(crate) struct Paint {
    pub(crate) dark: bool,
    pub(crate) compact: bool,
    pub(crate) lang: crate::i18n::Lang,
    pub(crate) bg: Color,
    pub(crate) card: Color,
    pub(crate) sidebar: Color,
    pub(crate) subtle: Color,
    pub(crate) hover: Color,
    pub(crate) nav_active: Color,
    pub(crate) border: Color,
    pub(crate) border_strong: Color,
    pub(crate) text: Color,
    pub(crate) muted: Color,
    pub(crate) faint: Color,
    pub(crate) accent: Color,
    pub(crate) accent_fg: Color,
    pub(crate) accent_soft: Color,
    pub(crate) success: Color,
    pub(crate) success_soft: Color,
    pub(crate) warning: Color,
    pub(crate) danger: Color,
    pub(crate) danger_soft: Color,
    pub(crate) shadow: Color,
    pub(crate) shadow_soft: Color,
    pub(crate) hair: f32,
}

pub(crate) fn accent_color(name: &str, dark: bool) -> Color {
    match (name, dark) {
        ("emerald", true) => oklch(0.70, 0.14, 158.0),
        ("emerald", false) => oklch(0.55, 0.14, 158.0),
        ("cobalt", true) => oklch(0.66, 0.16, 255.0),
        ("cobalt", false) => oklch(0.53, 0.17, 255.0),
        ("zinc", true) => oklch(0.88, 0.004, 260.0),
        ("zinc", false) => oklch(0.30, 0.006, 260.0),
        (_, true) => oklch(0.66, 0.14, 43.0),
        (_, false) => oklch(0.568, 0.152, 41.0),
    }
}

pub(crate) fn paint(dark: bool, accent_name: &str, scale: f32, lang: crate::i18n::Lang) -> Paint {
    let hair = 1.0 / scale.max(1.0);
    if dark {
        let accent = accent_color(accent_name, true);
        Paint {
            dark: true,
            compact: false,
            lang,
            bg: Color::srgb(0x000000),
            card: Color::srgb(0x101010),
            sidebar: Color::srgb(0x050505),
            subtle: Color::WHITE.alpha(0.045),
            hover: Color::WHITE.alpha(0.08),
            nav_active: Color::WHITE.alpha(0.07),
            border: Color::WHITE.alpha(0.06),
            border_strong: Color::WHITE.alpha(0.13),
            text: Color::srgb(0xf4f4f5),
            muted: Color::srgb(0xa3a3a3),
            faint: Color::srgb(0x737373),
            accent,
            accent_fg: oklch(0.17, 0.02, 42.0),
            accent_soft: accent.alpha(0.14),
            success: oklch(0.72, 0.15, 152.0),
            success_soft: oklch(0.72, 0.15, 152.0).alpha(0.13),
            warning: oklch(0.77, 0.145, 72.0),
            danger: oklch(0.68, 0.19, 25.0),
            danger_soft: oklch(0.68, 0.19, 25.0).alpha(0.13),
            shadow: Color::BLACK.alpha(0.35),
            shadow_soft: Color::BLACK.alpha(0.45),
            hair,
        }
    } else {
        let accent = accent_color(accent_name, false);
        Paint {
            dark: false,
            compact: false,
            lang,
            bg: Color::srgb(0xfafafa),
            card: Color::srgb(0xffffff),
            sidebar: Color::srgb(0xfafafa),
            subtle: Color::srgb(0xf4f4f5),
            hover: Color::srgb(0xe9e9eb),
            nav_active: Color::srgb(0xefeff1),
            border: Color::srgb(0xebebed),
            border_strong: Color::srgb(0xd8d8dc),
            text: Color::srgb(0x18181b),
            muted: Color::srgb(0x52525b),
            faint: Color::srgb(0x71717a),
            accent,
            accent_fg: oklch(0.99, 0.002, 40.0),
            accent_soft: accent.alpha(0.10),
            success: oklch(0.53, 0.14, 150.0),
            success_soft: oklch(0.53, 0.14, 150.0).alpha(0.10),
            warning: oklch(0.60, 0.145, 68.0),
            danger: oklch(0.56, 0.19, 25.0),
            danger_soft: oklch(0.56, 0.19, 25.0).alpha(0.09),
            shadow: Color::BLACK.alpha(0.08),
            shadow_soft: Color::BLACK.alpha(0.08),
            hair,
        }
    }
}

/// Soft elevated panel used for every card on the canvas.
pub(crate) fn card_fill(p: Paint) -> Color {
    if p.dark {
        Color::srgb(0x101010)
    } else {
        p.card
    }
}

pub(crate) fn fmt_count(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.2}B", n as f64 / 1_000_000_000.0)
    } else if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 10_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

pub(crate) fn fmt_usd(v: f64) -> String {
    if v <= 0.0 {
        "$0.00".to_string()
    } else if v < 0.01 {
        format!("${v:.4}")
    } else {
        format!("${v:.2}")
    }
}

pub(crate) fn short_time(raw: &str) -> String {
    if raw.len() >= 19 {
        raw[..19].replace('T', " ")
    } else if raw.len() >= 16 {
        raw[..16].replace('T', " ")
    } else {
        raw.replace('T', " ")
    }
}

/// Local date and time in the user-friendly form `dd.mm.yyyy hh:mm`.
pub(crate) fn local_datetime(raw: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(raw)
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%d.%m.%Y %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| raw.replace('T', " "))
}

pub(crate) fn plural_ru<'a>(n: u64, one: &'a str, few: &'a str, many: &'a str) -> &'a str {
    let mod100 = n % 100;
    let mod10 = n % 10;
    if (11..=14).contains(&mod100) {
        many
    } else {
        match mod10 {
            1 => one,
            2..=4 => few,
            _ => many,
        }
    }
}

pub(crate) fn truncate_chars(raw: &str, max: usize) -> String {
    let mut out: String = raw.chars().take(max).collect();
    if raw.chars().count() > max {
        out.push('…');
    }
    out
}

pub(crate) fn mask_key(raw: Option<&str>) -> String {
    let key = raw.unwrap_or("");
    if key.is_empty() {
        "—".to_string()
    } else if key.chars().count() <= 14 {
        key.to_string()
    } else {
        let head: String = key.chars().take(10).collect();
        let tail: String = key.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
        format!("{head}…{tail}")
    }
}
