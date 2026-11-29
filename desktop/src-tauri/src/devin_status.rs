use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct DevinStatusWindow {
    pub label: String,
    pub remaining_percent: f64,
    pub reset_at_unix: Option<u64>,
    pub window_minutes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedDevinUserStatus {
    pub email: Option<String>,
    pub tier_label: Option<String>,
    pub windows: Vec<DevinStatusWindow>,
}

#[derive(Debug, Clone)]
pub struct DevinStatusCacheEntry {
    pub fetched_at_secs: u64,
    pub status: ParsedDevinUserStatus,
}

#[derive(Debug, Clone)]
enum ProtoValue {
    Varint(u64),
    Bytes(Vec<u8>),
}

fn read_varint(data: &[u8], pos: &mut usize) -> Option<u64> {
    let mut result = 0u64;
    let mut shift = 0u32;
    loop {
        let byte = *data.get(*pos)?;
        *pos += 1;
        result |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(result);
        }
        shift += 7;
        if shift > 63 {
            return None;
        }
    }
}

fn proto_fields(data: &[u8]) -> HashMap<u32, ProtoValue> {
    let mut found = HashMap::new();
    let mut pos = 0usize;
    while pos < data.len() {
        let Some(tag) = read_varint(data, &mut pos) else {
            break;
        };
        let number = (tag >> 3) as u32;
        let wire = (tag & 0x07) as u8;
        let value = match wire {
            0 => read_varint(data, &mut pos).map(ProtoValue::Varint),
            1 => {
                pos = pos.saturating_add(8);
                None
            }
            2 => {
                let Some(len) = read_varint(data, &mut pos) else {
                    break;
                };
                let len = usize::try_from(len).unwrap_or(0);
                if pos.saturating_add(len) > data.len() {
                    break;
                }
                let bytes = data[pos..pos + len].to_vec();
                pos += len;
                Some(ProtoValue::Bytes(bytes))
            }
            5 => {
                pos = pos.saturating_add(4);
                None
            }
            _ => break,
        };
        if let Some(value) = value {
            found.entry(number).or_insert(value);
        }
    }
    found
}

fn message(fields: &HashMap<u32, ProtoValue>, number: u32) -> HashMap<u32, ProtoValue> {
    match fields.get(&number) {
        Some(ProtoValue::Bytes(bytes)) => proto_fields(bytes),
        _ => HashMap::new(),
    }
}

fn varint(fields: &HashMap<u32, ProtoValue>, number: u32) -> Option<u64> {
    match fields.get(&number) {
        Some(ProtoValue::Varint(v)) => Some(*v),
        _ => None,
    }
}

fn text(fields: &HashMap<u32, ProtoValue>, number: u32) -> Option<String> {
    match fields.get(&number) {
        Some(ProtoValue::Bytes(bytes)) => std::str::from_utf8(bytes)
            .ok()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        _ => None,
    }
}

fn varint_signed(fields: &HashMap<u32, ProtoValue>, number: u32) -> Option<i64> {
    varint(fields, number).map(|value| {
        if value >= (1u64 << 63) {
            (value as i128 - (1i128 << 64)) as i64
        } else {
            value as i64
        }
    })
}

fn timestamp_unix(fields: &HashMap<u32, ProtoValue>, number: u32) -> Option<u64> {
    let nested = message(fields, number);
    varint(&nested, 1)
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0u32;
    let mut padding = false;
    for byte in input.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if byte == b'=' {
            padding = true;
            continue;
        }
        if padding {
            return None;
        }
        let value = match byte {
            b'A'..=b'Z' => u32::from(byte - b'A'),
            b'a'..=b'z' => u32::from(byte - b'a') + 26,
            b'0'..=b'9' => u32::from(byte - b'0') + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1u32 << bits).saturating_sub(1);
        }
    }
    Some(out)
}

fn teams_tier(value: u64) -> Option<&'static str> {
    match value {
        1 => Some("Teams"),
        2 => Some("Pro"),
        3 => Some("Enterprise SaaS"),
        4 => Some("Hybrid"),
        5 => Some("Enterprise Self Hosted"),
        6 => Some("Waitlist Pro"),
        7 => Some("Teams Ultimate"),
        8 => Some("Pro Ultimate"),
        9 => Some("Trial"),
        10 => Some("Enterprise Self Serve"),
        11 => Some("Enterprise SaaS Pooled"),
        12 => Some("Devin Enterprise"),
        14 => Some("Devin Teams"),
        15 => Some("Devin Teams V2"),
        16 => Some("Devin Pro"),
        17 => Some("Devin Max"),
        18 => Some("Max"),
        19 => Some("Devin Free"),
        20 => Some("Devin Trial"),
        _ => None,
    }
}

fn percent_remaining(value: Option<u64>) -> f64 {
    value.unwrap_or(0).min(100) as f64
}

pub fn parse_user_status_payload(payload: &[u8]) -> ParsedDevinUserStatus {
    let status = proto_fields(payload);
    let plan_status = message(&status, 13);
    let plan = message(&plan_status, 1);
    let email = text(&status, 7);
    let tier_label = text(&plan, 2)
        .or_else(|| varint(&plan, 1).and_then(teams_tier).map(str::to_string))
        .or_else(|| varint(&status, 10).and_then(teams_tier).map(str::to_string));

    let mut windows = Vec::new();
    if !plan_status.is_empty() {
        let quota_plan = varint(&plan, 35) == Some(2);
        for (label, hidden_field, remaining_field, reset_field, minutes) in [
            ("Дневной лимит", 36u32, 14u32, 17u32, Some(24 * 60u64)),
            ("Недельный лимит", 37u32, 15u32, 18u32, Some(7 * 24 * 60u64)),
        ] {
            if varint(&plan, hidden_field).unwrap_or(0) != 0 {
                continue;
            }
            let reset = varint(&plan_status, reset_field);
            if reset.unwrap_or(0) > 0 || quota_plan {
                windows.push(DevinStatusWindow {
                    label: label.to_string(),
                    remaining_percent: percent_remaining(varint(&plan_status, remaining_field)),
                    reset_at_unix: reset,
                    window_minutes: minutes,
                });
            }
        }

        let plan_end = timestamp_unix(&plan_status, 3);
        for (label, limit_field, used_field) in [
            ("Prompt credits", 12u32, 6u32),
            ("Flow credits", 13u32, 5u32),
            ("Flex credits", 14u32, 7u32),
        ] {
            let limit = varint_signed(&plan, limit_field).unwrap_or(0);
            let used = varint_signed(&plan_status, used_field).unwrap_or(0).max(0);
            if limit > 0 {
                let remaining = ((limit - used).max(0) as f64 / limit as f64) * 100.0;
                windows.push(DevinStatusWindow {
                    label: label.to_string(),
                    remaining_percent: remaining.clamp(0.0, 100.0),
                    reset_at_unix: plan_end,
                    window_minutes: None,
                });
            }
        }
    }

    ParsedDevinUserStatus {
        email,
        tier_label,
        windows,
    }
}

pub fn parse_status_cache_file(bytes: &[u8]) -> Option<DevinStatusCacheEntry> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let payload_b64 = value.get("payload")?.as_str()?;
    let payload = decode_base64(payload_b64)?;
    let fetched_at_secs = value.get("fetched_at_secs")?.as_u64()?;
    let status = parse_user_status_payload(&payload);
    if status.windows.is_empty() && status.tier_label.is_none() && status.email.is_none() {
        return None;
    }
    Some(DevinStatusCacheEntry {
        fetched_at_secs,
        status,
    })
}

pub fn default_cache_dir() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("DEVIN_CACHE_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            if !local.trim().is_empty() {
                return Some(PathBuf::from(local).join("devin").join("cli"));
            }
        }
        return dirs::home_dir().map(|h| h.join("AppData").join("Local").join("devin").join("cli"));
    }
    #[cfg(target_os = "macos")]
    {
        return dirs::home_dir()
            .map(|h| h.join("Library").join("Caches").join("devin").join("cli"));
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        if let Ok(xdg) = std::env::var("XDG_CACHE_HOME") {
            if !xdg.trim().is_empty() {
                return Some(PathBuf::from(xdg).join("devin").join("cli"));
            }
        }
        dirs::home_dir().map(|h| h.join(".cache").join("devin").join("cli"))
    }
}

pub fn read_latest_status_cache(
    preferred_email: Option<&str>,
    extra_dirs: &[PathBuf],
) -> Option<DevinStatusCacheEntry> {
    let mut dirs = Vec::new();
    if let Some(default) = default_cache_dir() {
        dirs.push(default);
    }
    for dir in extra_dirs {
        if !dirs.iter().any(|d| d == dir) {
            dirs.push(dir.clone());
        }
    }

    let mut best: Option<DevinStatusCacheEntry> = None;
    let preferred = preferred_email
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with("user_status.") || !name.ends_with(".bin") {
                continue;
            }
            let Ok(bytes) = std::fs::read(entry.path()) else {
                continue;
            };
            let Some(parsed) = parse_status_cache_file(&bytes) else {
                continue;
            };
            if let Some(want) = &preferred {
                let matches = parsed
                    .status
                    .email
                    .as_deref()
                    .map(str::to_lowercase)
                    .as_deref()
                    == Some(want.as_str());
                if !matches {
                    continue;
                }
            }
            if best
                .as_ref()
                .map(|b| parsed.fetched_at_secs > b.fetched_at_secs)
                .unwrap_or(true)
            {
                best = Some(parsed);
            }
        }
    }
    best
}

pub fn profile_cache_dir(profile_dir: &Path) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        profile_dir.join("local-appdata").join("devin").join("cli")
    }
    #[cfg(target_os = "macos")]
    {
        profile_dir
            .join("home")
            .join("Library")
            .join("Caches")
            .join("devin")
            .join("cli")
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        profile_dir.join("xdg-cache").join("devin").join("cli")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varint_bytes(mut value: u64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let mut byte = (value & 0x7f) as u8;
            value >>= 7;
            if value != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if value == 0 {
                break;
            }
        }
        out
    }

    fn field_varint(number: u32, value: u64) -> Vec<u8> {
        let mut out = varint_bytes(u64::from(number << 3));
        out.extend(varint_bytes(value));
        out
    }

    fn field_bytes(number: u32, value: &[u8]) -> Vec<u8> {
        let mut out = varint_bytes(u64::from((number << 3) | 2));
        out.extend(varint_bytes(value.len() as u64));
        out.extend_from_slice(value);
        out
    }

    fn sample_payload() -> Vec<u8> {
        let mut plan = Vec::new();
        plan.extend(field_varint(1, 16));
        plan.extend(field_bytes(2, b"Pro"));
        plan.extend(field_varint(35, 2));

        let mut plan_status = Vec::new();
        plan_status.extend(field_bytes(1, &plan));
        plan_status.extend(field_varint(14, 99));
        plan_status.extend(field_varint(17, 1_796_025_600));
        plan_status.extend(field_varint(18, 1_796_544_000));

        let mut payload = Vec::new();
        payload.extend(field_bytes(7, b"user@example.com"));
        payload.extend(field_varint(10, 16));
        payload.extend(field_bytes(13, &plan_status));
        payload
    }

    #[test]
    fn parses_quota_windows_and_email() {
        let parsed = parse_user_status_payload(&sample_payload());
        assert_eq!(parsed.email.as_deref(), Some("user@example.com"));
        assert_eq!(parsed.tier_label.as_deref(), Some("Pro"));
        assert_eq!(parsed.windows.len(), 2);
        assert_eq!(parsed.windows[0].label, "Дневной лимит");
        assert_eq!(parsed.windows[0].remaining_percent, 99.0);
        assert_eq!(parsed.windows[0].reset_at_unix, Some(1_796_025_600));
        assert_eq!(parsed.windows[1].label, "Недельный лимит");
        assert_eq!(parsed.windows[1].remaining_percent, 0.0);
        assert_eq!(parsed.windows[1].reset_at_unix, Some(1_796_544_000));
    }

    #[test]
    fn parses_cache_envelope() {
        let payload = sample_payload();
        let encoded = base64_encode_for_test(&payload);
        let raw = format!(r#"{{"version":1,"fetched_at_secs":123,"payload":"{encoded}"}}"#);
        let parsed = parse_status_cache_file(raw.as_bytes()).expect("cache");
        assert_eq!(parsed.fetched_at_secs, 123);
        assert_eq!(parsed.status.email.as_deref(), Some("user@example.com"));
    }

    fn base64_encode_for_test(data: &[u8]) -> String {
        const ALPHABET: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in data.chunks(3) {
            let b0 = u32::from(chunk[0]);
            let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
            let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
            let n = (b0 << 16) | (b1 << 8) | b2;
            out.push(ALPHABET[((n >> 18) & 63) as usize] as char);
            out.push(ALPHABET[((n >> 12) & 63) as usize] as char);
            out.push(if chunk.len() > 1 {
                ALPHABET[((n >> 6) & 63) as usize] as char
            } else {
                '='
            });
            out.push(if chunk.len() > 2 {
                ALPHABET[(n & 63) as usize] as char
            } else {
                '='
            });
        }
        out
    }

    #[test]
    fn base64_decoder_roundtrip() {
        let data = b"hello devin protobuf";
        assert_eq!(
            decode_base64(&base64_encode_for_test(data)).as_deref(),
            Some(data.as_slice())
        );
        let long: Vec<u8> = (0..2048).map(|i| (i % 251) as u8).collect();
        assert_eq!(
            decode_base64(&base64_encode_for_test(&long)).as_deref(),
            Some(long.as_slice())
        );
    }
}
