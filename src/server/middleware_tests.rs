use std::sync::Arc;

use axum::http::{HeaderValue, StatusCode};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::host_allowed;
use crate::badge_client::BadgeClient;
use crate::server::{spawn_server, RunningServer, ServerConfig};
use crate::store::DocketStore;

async fn start_health_server() -> RunningServer {
    let store = Arc::new(match DocketStore::open_in_memory() {
        Ok(s) => s,
        Err(e) => panic!("open store: {e}"),
    });
    let cfg = ServerConfig {
        bind_addr: match "127.0.0.1:0".parse() {
            Ok(a) => a,
            Err(e) => panic!("parse addr: {e}"),
        },
        badge_client: BadgeClient::new("http://127.0.0.1:1"),
        stream_secret: None,
        clock: Arc::new(|| 1_700_000_000_000),
    };
    match spawn_server(store, cfg).await {
        Ok(s) => s,
        Err(e) => panic!("spawn server: {e}"),
    }
}

async fn raw_http_status(addr: std::net::SocketAddr, host_bytes: &[u8]) -> String {
    let mut stream = match TcpStream::connect(addr).await {
        Ok(s) => s,
        Err(e) => panic!("connect {addr}: {e}"),
    };
    let mut req = b"GET /health HTTP/1.1\r\nHost: ".to_vec();
    req.extend_from_slice(host_bytes);
    req.extend_from_slice(b"\r\nConnection: close\r\n\r\n");
    if let Err(e) = stream.write_all(&req).await {
        panic!("write request: {e}");
    }
    let mut buf = Vec::new();
    if let Err(e) = stream.read_to_end(&mut buf).await {
        panic!("read response: {e}");
    }
    String::from_utf8_lossy(&buf)
        .lines()
        .next()
        .unwrap_or("")
        .to_owned()
}

#[test]
fn host_allowed_enforces_cgnat_range_strictly() {
    assert!(host_allowed("100.64.0.1"));
    assert!(host_allowed("100.127.255.254:8080"));
    assert!(!host_allowed("100.63.0.1"));
    assert!(!host_allowed("100.128.0.1"));
    assert!(!host_allowed("100.999.1.1"));
    assert!(!host_allowed("100.64.0.1.2"));
}

#[tokio::test]
async fn middleware_rejects_non_utf8_and_out_of_range_hosts() {
    let mut server = start_health_server().await;
    let addr = server.addr;

    // Raw TCP non-UTF-8 Host header must be rejected (403 from middleware or 400 from HTTP parser, never 200).
    let raw_non_utf8 = raw_http_status(addr, b"\xff\xfe").await;
    assert!(
        raw_non_utf8.starts_with("HTTP/1.1 403 "),
        "expected 403 for non-UTF-8 Host, got: {raw_non_utf8}"
    );

    let client = reqwest::Client::new();
    let base = format!("http://{addr}/health");
    for bad_host in ["100.999.1.1", "100.63.0.1", "100.128.0.1"] {
        let hv = match HeaderValue::from_str(bad_host) {
            Ok(v) => v,
            Err(e) => panic!("header value: {e}"),
        };
        let resp = match client.get(&base).header("host", hv).send().await {
            Ok(r) => r,
            Err(e) => panic!("send bad host {bad_host}: {e}"),
        };
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "host={bad_host}");
    }

    for good_host in ["100.64.0.1", "100.127.255.254:8080"] {
        let resp = match client.get(&base).header("host", good_host).send().await {
            Ok(r) => r,
            Err(e) => panic!("send good host {good_host}: {e}"),
        };
        assert_eq!(resp.status(), StatusCode::OK, "host={good_host}");
    }

    server.shutdown().await;
}
