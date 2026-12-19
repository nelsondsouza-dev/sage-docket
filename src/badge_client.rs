use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::header::HeaderValue;
use serde_json::{json, Value};

use crate::badge_cache::CheckCache;
use crate::badge_stream::BadgeStreamEvent;
use crate::error::{DocketError, Result};
use crate::types::{BadgeId, BadgeKind, Caller, DocketDoorGrant, DoorScope};

const UNAUTHORIZED_CODES: &[&str] = &[
    "session_not_live",
    "missing_credential",
    "invalid_credential",
    "bad_credential",
    "unknown_session",
];

#[derive(Debug, Clone)]
pub struct BadgeClient {
    pub base_url: String,
    pub http: reqwest::Client,
    pub fingerprint: Option<Value>,
    cache: Arc<Mutex<CheckCache>>,
}

impl BadgeClient {
    pub fn new(base_url: impl Into<String>) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .connect_timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            http,
            fingerprint: None,
            cache: Arc::new(Mutex::new(CheckCache::default())),
        }
    }

    pub fn with_fingerprint(mut self, fingerprint: impl Into<Option<Value>>) -> Self {
        self.fingerprint = fingerprint.into();
        self
    }

    fn lock_cache(&self) -> std::sync::MutexGuard<'_, CheckCache> {
        self.cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[cfg(test)]
    pub(crate) fn with_cache_ttl(self, ttl: Duration) -> Self {
        self.lock_cache().set_ttl(ttl);
        self
    }

    pub fn invalidate_badge(&self, badge_id: &str) {
        self.lock_cache().invalidate_badge(badge_id);
    }

    pub fn invalidate_all(&self) {
        self.lock_cache().invalidate_all();
    }

    pub async fn check(&self, bearer_secret: &str) -> Result<Caller> {
        let key = CheckCache::key(&self.base_url, self.fingerprint.as_ref(), bearer_secret);
        if let Some(cached) = self.lock_cache().get(&key, Instant::now()) {
            return Ok(cached);
        }
        let url = format!("{}/api/badge/v1/check", self.base());
        let req = self.apply_auth(
            self.http.post(url).json(&json!({ "service": "docket" })),
            bearer_secret,
        );
        let value = match self.send_json(req, bearer_secret, "check").await {
            Ok(value) => value,
            Err(err) => {
                self.lock_cache().invalidate_key(&key);
                return Err(err);
            }
        };
        match parse_caller(&value, bearer_secret) {
            Ok(caller) => {
                self.lock_cache()
                    .insert(key, caller.clone(), Instant::now());
                Ok(caller)
            }
            Err(err) => {
                self.lock_cache().invalidate_key(&key);
                Err(err)
            }
        }
    }

    pub async fn check_with_stream(&self, bearer_secret: &str) -> Result<Caller> {
        let mut caller = self.check(bearer_secret).await?;
        if let Ok((_, next_seq)) = self.stream(bearer_secret, 0, 1).await {
            caller.current_stream_seq = next_seq;
        }
        Ok(caller)
    }

    pub async fn stream(
        &self,
        bearer_secret: &str,
        after_seq: i64,
        limit: usize,
    ) -> Result<(Vec<BadgeStreamEvent>, i64)> {
        let url = format!("{}/api/badge/v1/stream", self.base());
        let req = self.apply_auth(
            self.http.get(url).query(&[
                ("after", after_seq.to_string()),
                ("limit", limit.to_string()),
            ]),
            bearer_secret,
        );
        let value = self.send_json(req, bearer_secret, "stream").await?;
        let value = unwrap_envelope(&value);
        let mut events = Vec::new();
        let arr: &[Value] = value
            .get("events")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .or_else(|| value.as_array().map(Vec::as_slice))
            .unwrap_or(&[]);
        for item in arr {
            events.push(parse_stream_event(item, bearer_secret)?);
        }
        let next_seq = value
            .get("next_seq")
            .and_then(Value::as_i64)
            .unwrap_or_else(|| events.iter().map(|e| e.seq).fold(after_seq, i64::max));
        Ok((events, next_seq))
    }

    fn base(&self) -> String {
        self.base_url.trim_end_matches('/').to_owned()
    }

    fn apply_auth(
        &self,
        req: reqwest::RequestBuilder,
        bearer_secret: &str,
    ) -> reqwest::RequestBuilder {
        let req = req.bearer_auth(bearer_secret);
        match &self.fingerprint {
            Some(Value::String(s)) => self.with_fp_header(req, s),
            Some(other) => self.with_fp_header(req, &other.to_string()),
            None => req,
        }
    }

    fn with_fp_header(&self, req: reqwest::RequestBuilder, fp: &str) -> reqwest::RequestBuilder {
        match HeaderValue::from_str(fp) {
            Ok(v) => req.header("X-Badge-Fingerprint", v),
            Err(_) => req,
        }
    }

    async fn send_json(
        &self,
        req: reqwest::RequestBuilder,
        bearer_secret: &str,
        what: &str,
    ) -> Result<Value> {
        let resp = req.send().await.map_err(|e| {
            DocketError::BadgeUnavailable(sanitize(
                format!("badge {what} request failed: {e}"),
                bearer_secret,
            ))
        })?;
        let status = resp.status();
        let text = resp.text().await.map_err(|e| {
            DocketError::BadgeUnavailable(sanitize(
                format!("badge {what} response read failed: {e}"),
                bearer_secret,
            ))
        })?;
        if status.is_success() {
            let value: Value = serde_json::from_str(&text).map_err(|e| {
                DocketError::BadgeUnavailable(sanitize(
                    format!("invalid badge {what} response: {e}"),
                    bearer_secret,
                ))
            })?;
            if value.get("ok") == Some(&Value::Bool(false)) {
                return Err(refusal_error(status.as_u16(), &value, bearer_secret));
            }
            Ok(value)
        } else {
            Err(error_for_status(status.as_u16(), &text, bearer_secret))
        }
    }
}

fn sanitize(msg: String, secret: &str) -> String {
    if secret.is_empty() {
        msg
    } else {
        msg.replace(secret, "[redacted]")
    }
}

fn error_for_status(status: u16, text: &str, secret: &str) -> DocketError {
    match serde_json::from_str::<Value>(text) {
        Ok(v) => refusal_error(status, &v, secret),
        Err(_) => {
            if status == 401 {
                DocketError::Unauthorized(sanitize(
                    "badge office rejected credential (401)".into(),
                    secret,
                ))
            } else if status == 403 {
                DocketError::Forbidden(sanitize(
                    "badge office forbade request (403)".into(),
                    secret,
                ))
            } else {
                DocketError::BadgeUnavailable(sanitize(
                    format!("badge office returned HTTP {status}"),
                    secret,
                ))
            }
        }
    }
}

fn refusal_error(status: u16, value: &Value, secret: &str) -> DocketError {
    let refusal = value.get("refusal").unwrap_or(value);
    let code = refusal
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let cause = refusal.get("cause").and_then(Value::as_str).unwrap_or("");
    let fix = refusal.get("fix").and_then(Value::as_str).unwrap_or("");
    let mut parts: Vec<String> = Vec::new();
    if !code.is_empty() {
        parts.push(code.clone());
    }
    if !cause.is_empty() {
        parts.push(cause.to_owned());
    }
    if !fix.is_empty() {
        parts.push(format!("fix: {fix}"));
    }
    let detail = if parts.is_empty() {
        format!("badge office refused request (HTTP {status})")
    } else {
        parts.join(": ")
    };
    let detail = sanitize(detail, secret);
    if UNAUTHORIZED_CODES.contains(&code.as_str()) || status == 401 {
        DocketError::Unauthorized(detail)
    } else if status >= 500 {
        DocketError::BadgeUnavailable(detail)
    } else if status == 403 || !code.is_empty() {
        DocketError::Forbidden(detail)
    } else {
        DocketError::BadgeUnavailable(detail)
    }
}

fn unwrap_envelope(value: &Value) -> Value {
    if let Some(result) = value.get("result") {
        if value.get("ok").is_some() || value.get("events").is_none() {
            return result.clone();
        }
    }
    value.clone()
}

fn get_str<'a>(obj: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| obj.get(*k).and_then(Value::as_str))
}

fn malformed(what: &str) -> DocketError {
    DocketError::BadgeUnavailable(format!("malformed badge response: missing {what}"))
}

fn parse_badge_kind(raw: &str) -> Result<BadgeKind> {
    Ok(match raw {
        "owner" => BadgeKind::Owner,
        "chief" => BadgeKind::Chief,
        "manager" => BadgeKind::Manager,
        "member" => BadgeKind::Member,
        "session" => BadgeKind::Session,
        "worker" => BadgeKind::Worker,
        "reviewer" => BadgeKind::Reviewer,
        "visitor" => BadgeKind::Visitor,
        other => {
            return Err(DocketError::BadgeUnavailable(format!(
                "unknown badge kind: {other}"
            )));
        }
    })
}

fn parse_scope(door: &Value) -> Option<DoorScope> {
    let scope = door.get("scope")?;
    let slug_of = |obj: &Value| {
        get_str(
            obj,
            &["slug", "project_slug", "project", "channel_slug", "channel"],
        )
        .map(ToOwned::to_owned)
    };
    match scope {
        Value::String(s) => match s.as_str() {
            "all" => Some(DoorScope::All),
            "project" => slug_of(door).map(|slug| DoorScope::Project { slug }),
            "channel" => slug_of(door).map(|slug| DoorScope::Channel { slug }),
            _ => None,
        },
        Value::Object(_) => {
            let kind = get_str(scope, &["kind", "type"]).unwrap_or("");
            match kind {
                "all" => Some(DoorScope::All),
                "project" => slug_of(scope)
                    .or_else(|| slug_of(door))
                    .map(|slug| DoorScope::Project { slug }),
                "channel" => slug_of(scope)
                    .or_else(|| slug_of(door))
                    .map(|slug| DoorScope::Channel { slug }),
                _ => None,
            }
        }
        _ => None,
    }
}

fn parse_caller(value: &Value, secret: &str) -> Result<Caller> {
    let root = unwrap_envelope(value);
    let badge_obj = root.get("badge").ok_or_else(|| malformed("badge"))?;
    let (badge_id_raw, handle, kind_raw) = match badge_obj {
        Value::String(s) => (s.clone(), String::new(), "visitor".to_owned()),
        Value::Object(_) => (
            get_str(badge_obj, &["id", "badge", "badge_id"])
                .ok_or_else(|| malformed("badge.id"))?
                .to_owned(),
            get_str(badge_obj, &["handle", "name", "display_name"])
                .unwrap_or("")
                .to_owned(),
            get_str(badge_obj, &["kind"])
                .ok_or_else(|| malformed("badge.kind"))?
                .to_owned(),
        ),
        _ => return Err(malformed("badge")),
    };
    let _ = secret;
    let badge = BadgeId::parse(&badge_id_raw).map_err(|_| malformed("badge.id"))?;
    let kind = parse_badge_kind(&kind_raw)?;
    let session_id = match root.get("session") {
        Some(Value::String(s)) => s.clone(),
        Some(obj) => get_str(obj, &["id", "session_id"]).unwrap_or("").to_owned(),
        None => get_str(&root, &["session_id"]).unwrap_or("").to_owned(),
    };
    let mut doors = Vec::new();
    if let Some(arr) = root.get("doors").and_then(Value::as_array) {
        for door in arr {
            if get_str(door, &["service"]) != Some("docket") {
                continue;
            }
            let Some(right) = get_str(door, &["right"]) else {
                continue;
            };
            let Some(scope) = parse_scope(door) else {
                continue;
            };
            let max_live = door
                .get("max_live")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok());
            doors.push(DocketDoorGrant {
                right: right.to_owned(),
                scope,
                max_live,
            });
        }
    }
    Ok(Caller {
        badge,
        handle,
        kind,
        session_id,
        doors,
        current_stream_seq: 0,
    })
}

fn parse_stream_event(item: &Value, _secret: &str) -> Result<BadgeStreamEvent> {
    let seq = item.get("seq").and_then(Value::as_i64).unwrap_or(0);
    let at = item
        .get("at")
        .or_else(|| item.get("ts"))
        .or_else(|| item.get("timestamp"))
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
        })
        .unwrap_or(0);
    let kind = get_str(item, &["kind"]).unwrap_or("").to_owned();
    let badge_raw = match item.get("badge") {
        Some(Value::String(s)) => Some(s.clone()),
        Some(obj) => get_str(obj, &["id", "badge", "badge_id"]).map(ToOwned::to_owned),
        None => None,
    }
    .ok_or_else(|| malformed("event.badge"))?;
    let badge = BadgeId::parse(&badge_raw).map_err(|_| malformed("event.badge"))?;
    let payload = item.get("payload").cloned().unwrap_or(Value::Null);
    Ok(BadgeStreamEvent {
        seq,
        at,
        kind,
        badge,
        payload,
    })
}

#[cfg(test)]
#[path = "badge_client_tests.rs"]
mod tests;
