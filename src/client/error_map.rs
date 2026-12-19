//! Pure decoding helpers for docket error responses.
//!
//! These functions never touch network state; [`super::DocketClient`] layers
//! secret redaction on top of the strings they return.

use serde_json::Value;

/// Pull the error code (lowercased) and human detail out of a JSON or text body.
pub(super) fn decode_error_fields(parsed: Option<&Value>, body: &str) -> (String, String) {
    match parsed {
        Some(value) => (
            get_str(value, &["code", "error_code", "errorCode", "kind"])
                .unwrap_or_default()
                .to_ascii_lowercase(),
            extract_detail(value, body),
        ),
        None => (detect_code_from_text(body), fallback_detail(body)),
    }
}

/// Read a numeric error field, accepting either a JSON number or numeric string.
pub(super) fn error_usize(parsed: Option<&Value>, keys: &[&str]) -> Option<usize> {
    parsed.and_then(|value| get_usize(value, keys))
}

/// The raw body, trimmed and capped so an error message stays bounded.
pub(super) fn fallback_detail(body: &str) -> String {
    body.trim().chars().take(512).collect()
}

fn detect_code_from_text(body: &str) -> String {
    for token in body.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
        if token.is_empty() {
            continue;
        }
        let lowered = token.to_ascii_lowercase();
        if matches!(
            lowered.as_str(),
            "validation"
                | "validation_error"
                | "validationerror"
                | "door_closed"
                | "doorclosed"
                | "guest_wall"
                | "guestwall"
        ) {
            return lowered;
        }
    }
    String::new()
}

fn extract_detail(root: &Value, body: &str) -> String {
    if let Some(s) = get_str(
        root,
        &["detail", "message", "msg", "description", "reason", "error"],
    ) {
        if !s.trim().is_empty() {
            return s;
        }
    }
    fallback_detail(body)
}

fn lookup<'a>(root: &'a Value, nested: Option<&'a Value>, key: &str) -> Option<&'a Value> {
    root.get(key).or_else(|| nested.and_then(|n| n.get(key)))
}

fn nested_error(root: &Value) -> Option<&Value> {
    match root.get("error") {
        Some(v) if v.is_object() => Some(v),
        _ => None,
    }
}

pub(super) fn get_str(root: &Value, keys: &[&str]) -> Option<String> {
    let nested = nested_error(root);
    for key in keys {
        if let Some(v) = lookup(root, nested, key) {
            if let Some(s) = v.as_str() {
                return Some(s.to_owned());
            }
        }
    }
    None
}

fn get_usize(root: &Value, keys: &[&str]) -> Option<usize> {
    let nested = nested_error(root);
    for key in keys {
        if let Some(v) = lookup(root, nested, key) {
            if let Some(n) = v.as_u64() {
                return usize::try_from(n).ok();
            }
            if let Some(s) = v.as_str() {
                if let Ok(n) = s.trim().parse::<usize>() {
                    return Some(n);
                }
            }
        }
    }
    None
}

pub(super) fn parse_door_from_detail(detail: &str) -> Option<String> {
    let start = detail.find('(')?;
    let rest = &detail[start + 1..];
    let end = rest.find(')')?;
    let door = rest[..end].trim();
    if door.is_empty() {
        None
    } else {
        Some(door.to_owned())
    }
}

pub(super) fn parse_audience_from_detail(detail: &str) -> Option<String> {
    if detail.contains("in_house") {
        Some("in_house".to_owned())
    } else if detail.contains("guest") {
        Some("guest".to_owned())
    } else {
        None
    }
}

pub(super) fn parse_badge_from_detail(detail: &str) -> Option<String> {
    let idx = detail.rfind("badge ")?;
    let rest = &detail[idx + "badge ".len()..];
    let token_end = rest
        .find(|c: char| c.is_whitespace() || c == ',' || c == '.' || c == ')')
        .unwrap_or(rest.len());
    let token = rest[..token_end].trim();
    if token.is_empty() {
        None
    } else {
        Some(token.to_owned())
    }
}

pub(super) fn numbers_in(text: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            cur.push(ch);
        } else if !cur.is_empty() {
            if let Ok(n) = cur.parse::<usize>() {
                out.push(n);
            }
            cur.clear();
        }
    }
    if !cur.is_empty() {
        if let Ok(n) = cur.parse::<usize>() {
            out.push(n);
        }
    }
    out
}
