use crate::error::{DocketError, Result};

use super::{MAX_LABELS, MAX_LEASE_MS, MAX_TEXT_BYTES, MAX_TITLE_BYTES, MIN_LEASE_MS};

pub fn validate_title(title: &str) -> Result<()> {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return Err(DocketError::Validation("title cannot be empty".into()));
    }
    if title.len() > MAX_TITLE_BYTES {
        return Err(DocketError::TooLarge {
            limit: MAX_TITLE_BYTES,
            actual: title.len(),
        });
    }
    Ok(())
}

pub fn validate_text(field: &str, text: &str) -> Result<()> {
    if text.len() > MAX_TEXT_BYTES {
        return Err(DocketError::TooLarge {
            limit: MAX_TEXT_BYTES,
            actual: text.len(),
        });
    }
    let _ = field;
    Ok(())
}

pub fn validate_slug(slug: &str) -> Result<()> {
    if slug.is_empty()
        || slug.len() > 64
        || !slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        return Err(DocketError::Validation(format!("invalid slug: {slug:?}")));
    }
    Ok(())
}

pub fn validate_lease_ms(lease_ms: i64) -> Result<i64> {
    if !(MIN_LEASE_MS..=MAX_LEASE_MS).contains(&lease_ms) {
        return Err(DocketError::Validation(format!(
            "lease_ms must be in {MIN_LEASE_MS}..={MAX_LEASE_MS}, got {lease_ms}"
        )));
    }
    Ok(lease_ms)
}

pub fn normalize_labels(labels: Vec<String>) -> Result<Vec<String>> {
    if labels.len() > MAX_LABELS {
        return Err(DocketError::Validation(format!(
            "at most {MAX_LABELS} labels allowed, got {}",
            labels.len()
        )));
    }
    let mut out = Vec::with_capacity(labels.len());
    for label in labels {
        let trimmed = label.trim().to_ascii_lowercase();
        if trimmed.is_empty() || trimmed.len() > 40 {
            return Err(DocketError::Validation(format!("invalid label: {label:?}")));
        }
        if !out.contains(&trimmed) {
            out.push(trimmed);
        }
    }
    out.sort();
    Ok(out)
}
