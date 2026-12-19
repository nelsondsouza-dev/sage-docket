mod error_map;

use serde_json::Value;

use crate::error::{DocketError, Result};
use crate::types::TicketEvent;

use error_map::{
    decode_error_fields, error_usize, fallback_detail, get_str, numbers_in,
    parse_audience_from_detail, parse_badge_from_detail, parse_door_from_detail,
};

#[derive(Debug, Clone)]
pub struct DocketClient {
    pub base_url: String,
    pub http: reqwest::Client,
    pub session_secret: Option<String>,
    pub fingerprint: Option<Value>,
}

impl DocketClient {
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            http: reqwest::Client::new(),
            session_secret: None,
            fingerprint: None,
        }
    }

    pub fn with_session(mut self, secret: impl Into<String>) -> Self {
        self.session_secret = Some(secret.into());
        self
    }

    pub fn with_fingerprint(mut self, fp: Value) -> Self {
        self.fingerprint = Some(fp);
        self
    }

    pub async fn op(
        &self,
        op_name: &str,
        payload: Value,
        command_id: Option<&str>,
    ) -> Result<Value> {
        if !is_safe_op_name(op_name) {
            return Err(DocketError::Validation(format!(
                "invalid operation name: {op_name}"
            )));
        }
        let path = format!("/api/docket/v1/ops/{op_name}");
        let mut builder = self.builder(reqwest::Method::POST, &path);
        if let Some(cid) = command_id {
            if !cid.is_empty() {
                if let Ok(value) = reqwest::header::HeaderValue::try_from(cid) {
                    builder = builder.header("Idempotency-Key", value);
                }
            }
        }
        let builder = builder.json(&payload);
        self.execute_value(builder).await
    }

    pub async fn ops(&self) -> Result<Value> {
        let builder = self.builder(reqwest::Method::GET, "/api/docket/v1/ops");
        self.execute_value(builder).await
    }

    pub async fn stream(&self, after_seq: i64, limit: usize) -> Result<Vec<TicketEvent>> {
        let builder = self
            .builder(reqwest::Method::GET, "/api/docket/v1/stream")
            .query(&[
                ("after", after_seq.to_string()),
                ("limit", limit.to_string()),
            ]);
        let text = self.execute_text(builder).await?;
        self.decode_stream_text(&text)
    }

    pub async fn health(&self) -> Result<Value> {
        let builder = self.builder(reqwest::Method::GET, "/health");
        self.execute_value(builder).await
    }

    fn builder(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let mut builder = self
            .http
            .request(method, format!("{}{}", self.base_url, path));
        if let Some(secret) = self.session_secret.as_deref() {
            if !secret.is_empty() {
                if let Ok(value) =
                    reqwest::header::HeaderValue::try_from(format!("Bearer {secret}").as_str())
                {
                    builder = builder.header(reqwest::header::AUTHORIZATION, value);
                }
            }
        }
        if let Some(fp) = self.fingerprint.as_ref() {
            if let Ok(serialized) = serde_json::to_string(fp) {
                if let Ok(value) = reqwest::header::HeaderValue::try_from(serialized.as_str()) {
                    builder = builder.header("X-Badge-Fingerprint", value);
                }
            }
        }
        builder
    }

    async fn execute_value(&self, builder: reqwest::RequestBuilder) -> Result<Value> {
        let text = self.execute_text(builder).await?;
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        match serde_json::from_str::<Value>(&text) {
            Ok(v) => Ok(v),
            Err(err) => {
                let message = self.redact(&format!("invalid JSON response: {err}"));
                Err(DocketError::BadRequest(message))
            }
        }
    }

    async fn execute_text(&self, builder: reqwest::RequestBuilder) -> Result<String> {
        let response = match builder.send().await {
            Ok(resp) => resp,
            Err(err) => {
                return Err(DocketError::BadgeUnavailable(
                    self.redact(&format!("request failed: {err}")),
                ));
            }
        };
        let status = response.status();
        let text = match response.text().await {
            Ok(t) => t,
            Err(err) => {
                return Err(DocketError::BadgeUnavailable(
                    self.redact(&format!("request failed: {err}")),
                ));
            }
        };
        if !status.is_success() {
            return Err(self.error_from(status, &text));
        }
        Ok(text)
    }

    fn decode_stream_text(&self, text: &str) -> Result<Vec<TicketEvent>> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        match serde_json::from_str::<Value>(trimmed) {
            Ok(value) => self.decode_stream_value(value),
            Err(_) => self.decode_ndjson(trimmed),
        }
    }

    fn decode_stream_value(&self, value: Value) -> Result<Vec<TicketEvent>> {
        if value.is_array() {
            return serde_json::from_value(value).map_err(|err| {
                DocketError::BadRequest(self.redact(&format!("invalid stream event: {err}")))
            });
        }
        for key in ["events", "items", "data", "stream"] {
            if let Some(inner) = value.get(key) {
                if inner.is_array() {
                    let inner = inner.clone();
                    return serde_json::from_value(inner).map_err(|err| {
                        DocketError::BadRequest(
                            self.redact(&format!("invalid stream event: {err}")),
                        )
                    });
                }
            }
        }
        Err(DocketError::BadRequest(
            "invalid stream response: expected a JSON array of events".to_owned(),
        ))
    }

    fn decode_ndjson(&self, text: &str) -> Result<Vec<TicketEvent>> {
        let mut events = Vec::new();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let event: TicketEvent = serde_json::from_str(line).map_err(|err| {
                DocketError::BadRequest(
                    self.redact(&format!("invalid stream response JSON: {err}")),
                )
            })?;
            events.push(event);
        }
        Ok(events)
    }

    fn redact(&self, text: &str) -> String {
        match self.session_secret.as_deref() {
            Some(secret) if !secret.is_empty() => text.replace(secret, "***"),
            _ => text.to_owned(),
        }
    }

    fn error_from(&self, status: reqwest::StatusCode, body: &str) -> DocketError {
        let code_u16 = status.as_u16();
        let parsed: Option<Value> = serde_json::from_str(body).ok();
        let (code, detail) = decode_error_fields(parsed.as_ref(), body);
        let detail = self.redact(&detail);
        match code_u16 {
            400 => self.bad_request_error(&code, &detail, body),
            401 => DocketError::Unauthorized(self.detail_or_fallback(&detail, body, code_u16)),
            403 => self.forbidden_error(&code, &detail, body, parsed.as_ref()),
            404 => DocketError::NotFound(self.detail_or_fallback(&detail, body, code_u16)),
            409 => DocketError::Conflict(self.detail_or_fallback(&detail, body, code_u16)),
            413 => too_large_error(&detail, body, parsed.as_ref()),
            503 => DocketError::BadgeUnavailable(self.detail_or_fallback(&detail, body, code_u16)),
            _ if status.is_server_error() => DocketError::BadgeUnavailable(self.redact(&format!(
                "HTTP {code_u16}: {}",
                self.detail_or_fallback(&detail, body, code_u16)
            ))),
            _ => DocketError::BadRequest(self.redact(&format!(
                "HTTP {code_u16}: {}",
                self.detail_or_fallback(&detail, body, code_u16)
            ))),
        }
    }

    fn detail_or_fallback(&self, detail: &str, body: &str, status: u16) -> String {
        if !detail.trim().is_empty() {
            self.redact(detail)
        } else {
            let fallback = fallback_detail(body);
            if fallback.trim().is_empty() {
                format!("HTTP {status}")
            } else {
                self.redact(&fallback)
            }
        }
    }

    fn error_field(&self, parsed: Option<&Value>, keys: &[&str]) -> Option<String> {
        parsed
            .and_then(|value| get_str(value, keys))
            .map(|s| self.redact(&s))
    }

    fn bad_request_error(&self, code: &str, detail: &str, body: &str) -> DocketError {
        let message = self.detail_or_fallback(detail, body, 400);
        if code.contains("validation") || detail.to_ascii_lowercase().contains("validation") {
            DocketError::Validation(message)
        } else {
            DocketError::BadRequest(message)
        }
    }

    fn forbidden_error(
        &self,
        code: &str,
        detail: &str,
        body: &str,
        parsed: Option<&Value>,
    ) -> DocketError {
        if code == "door_closed" {
            let door = self
                .error_field(parsed, &["door", "door_name", "right", "scope"])
                .filter(|s| !s.trim().is_empty())
                .or_else(|| parse_door_from_detail(detail))
                .unwrap_or_else(|| "docket:unknown".to_owned());
            DocketError::DoorClosed {
                door,
                detail: self.detail_or_fallback(detail, body, 403),
            }
        } else if code == "guest_wall" {
            let audience = self
                .error_field(parsed, &["audience"])
                .filter(|s| !s.trim().is_empty())
                .or_else(|| parse_audience_from_detail(detail))
                .unwrap_or_else(|| "unknown".to_owned());
            let badge = self
                .error_field(parsed, &["badge", "badge_id", "visitor", "visitor_badge"])
                .filter(|s| !s.trim().is_empty())
                .or_else(|| parse_badge_from_detail(detail))
                .unwrap_or_else(|| "unknown".to_owned());
            DocketError::GuestWall { audience, badge }
        } else {
            DocketError::Forbidden(self.detail_or_fallback(detail, body, 403))
        }
    }
}

fn is_safe_op_name(op_name: &str) -> bool {
    !op_name.is_empty()
        && !op_name.contains('/')
        && !op_name.contains('\\')
        && !op_name.contains("..")
        && !op_name.contains('?')
        && !op_name.contains('#')
        && !op_name
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
}

fn too_large_error(detail: &str, body: &str, parsed: Option<&Value>) -> DocketError {
    let mut limit = error_usize(parsed, &["limit", "max_bytes", "max", "limit_bytes"]);
    let mut actual = error_usize(
        parsed,
        &[
            "actual",
            "actual_bytes",
            "got",
            "size",
            "received",
            "length",
        ],
    );
    if limit.is_none() || actual.is_none() {
        let nums = numbers_in(detail);
        if limit.is_none() {
            limit = nums.first().copied();
        }
        if actual.is_none() {
            actual = nums.get(1).copied().or_else(|| nums.first().copied());
        }
    }
    DocketError::TooLarge {
        limit: limit.unwrap_or(0),
        actual: actual.unwrap_or(body.len()),
    }
}

#[cfg(test)]
#[path = "../client_tests.rs"]
mod tests;
