//! Bearer extraction, badge-office authentication, and error responses.

use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::badge_client::BadgeClient;
use crate::error::{DocketError, Result};
use crate::store::DocketStore;

use super::ServerConfig;

pub(super) fn bearer_token_or_unauthorized(headers: &HeaderMap) -> Result<String> {
    match bearer_token(headers) {
        Some(value) => Ok(value.to_owned()),
        None => Err(DocketError::Unauthorized(
            "missing or empty bearer token".into(),
        )),
    }
}

pub(super) fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let mut parts = raw.splitn(2, ' ');
    let scheme = parts.next()?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let token = parts.next()?.trim();
    if token.is_empty() {
        None
    } else {
        Some(token)
    }
}

pub(super) fn badge_for(config: &ServerConfig, headers: &HeaderMap) -> BadgeClient {
    let fingerprint = headers
        .get("x-badge-fingerprint")
        .and_then(|value| value.to_str().ok())
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok());
    match fingerprint {
        Some(value) => config.badge_client.clone().with_fingerprint(value),
        None => config.badge_client.clone(),
    }
}

pub(super) fn header_command_id(headers: &HeaderMap) -> Option<String> {
    headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

pub(super) fn payload_command_id(payload: &Value) -> Option<String> {
    payload
        .get("command_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

pub(super) fn parse_payload(body: &[u8]) -> Result<Value> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({}));
    }
    serde_json::from_slice::<Value>(body)
        .map_err(|err| DocketError::BadRequest(format!("invalid JSON body: {err}")))
}

pub(super) fn clock_now(config: &ServerConfig) -> i64 {
    (config.clock)()
}

pub(super) fn stream_watermark(store: &DocketStore) -> Result<i64> {
    Ok(store
        .get_meta("badge_stream_seq")?
        .and_then(|raw| raw.trim().parse::<i64>().ok())
        .unwrap_or(0))
}

fn sanitize(text: &str, token: &str) -> String {
    if token.is_empty() {
        text.to_owned()
    } else {
        text.replace(token, "[redacted]")
    }
}

pub(super) fn error_json(err: &DocketError, token: &str) -> Value {
    let mut value = json!({
        "code": err.code(),
        "message": sanitize(&err.to_string(), token),
    });
    match err {
        DocketError::DoorClosed { door, detail } => {
            value["door"] = json!(sanitize(door, token));
            value["detail"] = json!(sanitize(detail, token));
        }
        DocketError::GuestWall { audience, badge } => {
            value["audience"] = json!(sanitize(audience, token));
            value["badge"] = json!(sanitize(badge, token));
        }
        DocketError::TooLarge { limit, actual } => {
            value["limit"] = json!(limit);
            value["actual"] = json!(actual);
        }
        _ => {}
    }
    value
}

pub(super) fn error_response(err: &DocketError, token: &str) -> Response {
    let status =
        StatusCode::from_u16(err.status_code()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, Json(error_json(err, token))).into_response()
}
