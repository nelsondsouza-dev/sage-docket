//! Security headers and the loopback/tailnet host allowlist.

use std::net::Ipv4Addr;

use axum::extract::Request;
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

pub(super) async fn security_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("x-frame-options", HeaderValue::from_static("DENY"));
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    headers.insert(
        "content-security-policy",
        HeaderValue::from_static("default-src 'self'; script-src 'none'"),
    );
    response
}

pub(super) async fn require_allowed_host(request: Request, next: Next) -> Response {
    // Real HTTP/1.1 requests always carry `Host`; in-process callers (axum
    // `oneshot`) may instead encode the authority in the request URI, or in
    // neither place. Fall back to the URI authority, and only refuse when a
    // host is actually presented and is not on the allowlist.
    let host_headers: Vec<&HeaderValue> = request.headers().get_all(header::HOST).iter().collect();
    let allowed = if !host_headers.is_empty() {
        host_headers.len() == 1 && host_headers[0].to_str().map(host_allowed).unwrap_or(false)
    } else {
        let uri_host = request
            .uri()
            .authority()
            .map(axum::http::uri::Authority::as_str)
            .or_else(|| request.uri().host());
        uri_host.map(host_allowed).unwrap_or(true)
    };
    if !allowed {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "code": "forbidden",
                "message": "host is not an allowed loopback or tailnet address",
            })),
        )
            .into_response();
    }
    next.run(request).await
}

pub(super) fn host_allowed(host: &str) -> bool {
    let host = host.trim();
    if host.is_empty() {
        return false;
    }

    let hostname = if host.starts_with('[') {
        match host.find(']') {
            Some(end) => &host[..=end],
            None => return false,
        }
    } else {
        match host.rsplit_once(':') {
            Some((name, port))
                if !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()) =>
            {
                name
            }
            _ => host,
        }
    };

    if hostname.eq_ignore_ascii_case("localhost") || hostname == "127.0.0.1" || hostname == "[::1]"
    {
        return true;
    }

    let lowered = hostname.to_ascii_lowercase();
    if lowered.ends_with(".ts.net") {
        return true;
    }

    match hostname.parse::<Ipv4Addr>() {
        Ok(ip) => {
            let octets = ip.octets();
            octets[0] == 100 && (64..=127).contains(&octets[1])
        }
        Err(_) => false,
    }
}

#[cfg(test)]
#[path = "middleware_tests.rs"]
mod tests;
