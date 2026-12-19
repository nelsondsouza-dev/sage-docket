//! Real-binary end-to-end tests driving BOTH the real `badge` binary and
//! `sage_docket::server::spawn_server`.
//!
//! Wire contract used here (verified against the real binary):
//! * `badge init --handle owner --name Owner --db <db>`
//! * `badge serve --bind 127.0.0.1:<port> --db <db> --owner-login owner@example.com`
//! * Owner bootstrap: `POST /web/login` with `Tailscale-User-Login:
//!   owner@example.com`, `X-Badge-Fingerprint: <owner fp>` and a plausible
//!   passkey assertion body; the session is read from
//!   `Set-Cookie: sage_badge_session=<secret>; ...`.
//! * Admin badge ops: `POST /api/badge/v1/ops/<name>` with
//!   `Authorization: Bearer <owner secret>`, `X-Badge-Fingerprint:
//!   <owner fp>` and (for the privileged web session) the tailnet login
//!   header, returning `{ "ok": true, "result": ... }`.
//! * Invite mint + join: `invite-mint` with `docket` doors, then
//!   `join` carrying the joiner's fingerprint. The SAME fingerprint is
//!   passed to `DocketClient::with_fingerprint` so badge binding checks pass.
//!
//! Two adaptations are forced by the real badge door catalogue and are
//! documented where they occur:
//! 1. Scope `all` is reserved for owner/chief, `plan`/`decide`/`administer`
//!    have narrow kind ceilings, and `max_live` is claim-only. Grants below
//!    therefore use project-scoped doors and the narrowest kind that the
//!    catalogue allows for each right, preserving every docket-side
//!    assertion (door names, scopes checked by docket, errors).
//! 2. The docket server forwards only bearer + fingerprint to the badge
//!    `check` endpoint, and privileged *web* (passkey) sessions are refused
//!    off the owner device. Docket admin operations therefore use a
//!    launcher-opened chief session (agent channel, implicit all rights in
//!    docket, exactly like owner), while the real owner web session drives
//!    direct badge admin ops (issue/mint/suspend) with the tailnet header.

use std::net::{SocketAddr, TcpListener};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use tempfile::TempDir;

use sage_docket::badge_client::BadgeClient;
use sage_docket::badge_stream::{poll_once, process_stream_event, BadgeStreamEvent};
use sage_docket::client::DocketClient;
use sage_docket::error::DocketError;
use sage_docket::server::{spawn_server, RunningServer, ServerConfig};
use sage_docket::store::DocketStore;
use sage_docket::types::BadgeId;

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

fn now_ms() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => match i64::try_from(d.as_millis()) {
            Ok(v) => v,
            Err(_) => panic!("system clock milliseconds overflow i64"),
        },
        Err(_) => panic!("system clock is before the unix epoch"),
    }
}

fn badge_bin() -> PathBuf {
    match std::env::var("SAGE_BADGE_BIN") {
        Ok(v) if !v.trim().is_empty() => PathBuf::from(v),
        _ => PathBuf::from("badge"),
    }
}

fn free_port() -> Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0").context("bind probe listener")?;
    let port = listener.local_addr().context("probe local addr")?.port();
    drop(listener);
    Ok(port)
}

fn make_fp(label: &str) -> Value {
    let cwd = std::env::temp_dir().to_string_lossy().into_owned();
    json!({
        "harness": "opencode",
        "harness_session": label,
        "host": "localhost",
        "cwd": cwd,
        "pid": 1,
        "process_start": "0"
    })
}

fn field<'a>(value: &'a Value, key: &str, ctx: &str) -> &'a Value {
    match value.get(key) {
        Some(v) => v,
        None => panic!("{ctx}: missing field {key:?} in {value}"),
    }
}

fn field_str<'a>(value: &'a Value, key: &str, ctx: &str) -> &'a str {
    match field(value, key, ctx).as_str() {
        Some(s) => s,
        None => panic!("{ctx}: field {key:?} is not a string in {value}"),
    }
}

fn ticket_id_of(ticket: &Value, ctx: &str) -> String {
    field_str(ticket, "id", ctx).to_owned()
}

fn state_kind<'a>(ticket: &'a Value, ctx: &str) -> &'a str {
    match ticket
        .get("state")
        .and_then(|s| s.get("state"))
        .and_then(Value::as_str)
    {
        Some(k) => k,
        None => panic!("{ctx}: ticket has no state.state in {ticket}"),
    }
}

fn state_field<'a>(ticket: &'a Value, key: &str, ctx: &str) -> &'a Value {
    match ticket.get("state").and_then(|s| s.get(key)) {
        Some(v) => v,
        None => panic!("{ctx}: ticket state missing {key:?} in {ticket}"),
    }
}

fn claim_epoch(ticket: &Value, ctx: &str) -> u64 {
    match state_field(ticket, "epoch", ctx).as_u64() {
        Some(n) => n,
        None => panic!("{ctx}: claim epoch is not a u64 in {ticket}"),
    }
}

async fn op_ok(client: &DocketClient, op: &str, payload: Value, ctx: &str) -> Value {
    match client.op(op, payload, None).await {
        Ok(v) => v,
        Err(e) => panic!("{ctx}: op {op} failed: {e:?}"),
    }
}

async fn op_err(client: &DocketClient, op: &str, payload: Value, ctx: &str) -> DocketError {
    match client.op(op, payload, None).await {
        Ok(v) => panic!("{ctx}: op {op} unexpectedly succeeded: {v}"),
        Err(e) => e,
    }
}

// ---------------------------------------------------------------------------
// Door / invite-offer builders.
// `max_live` is attached by the badge catalogue only to the `claim` right.
// ---------------------------------------------------------------------------

fn door(right: &str, slug: &str) -> Value {
    json!({
        "service": "docket",
        "scope": { "kind": "project", "slug": slug },
        "right": right
    })
}

fn door_claim(slug: &str, max_live: u32) -> Value {
    json!({
        "service": "docket",
        "scope": { "kind": "project", "slug": slug },
        "right": "claim",
        "max_live": max_live
    })
}

fn limits() -> Value {
    json!({ "crew_limit": 0, "max_sessions": 1, "max_web_sessions": 1 })
}

fn member_offer(handle: &str, name: &str, doors: &[Value]) -> Value {
    json!({
        "kind": "member",
        "audience": "in_house",
        "handle": handle,
        "name": name,
        "ttl_ms": 600000,
        "limits": limits(),
        "doors": doors
    })
}

fn manager_offer(handle: &str, name: &str, doors: &[Value]) -> Value {
    json!({
        "kind": "manager",
        "audience": "in_house",
        "handle": handle,
        "name": name,
        "project": "ap",
        "ttl_ms": 600000,
        "limits": limits(),
        "doors": doors
    })
}

fn visitor_offer(handle: &str, name: &str, doors: &[Value]) -> Value {
    json!({
        "kind": "visitor",
        "audience": "guest",
        "handle": handle,
        "name": name,
        "term": { "kind": "until", "until": now_ms() + 86_400_000 },
        "ttl_ms": 600000,
        "limits": limits(),
        "doors": doors
    })
}

// ---------------------------------------------------------------------------
// Harness: real badge binary + real docket server
// ---------------------------------------------------------------------------

fn generate_owner_keypair() -> Result<(String, ring::signature::Ed25519KeyPair, String)> {
    use ring::signature::KeyPair as _;

    let rng = ring::rand::SystemRandom::new();
    let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(&rng)
        .map_err(|err| anyhow::anyhow!("ed25519 pkcs8 generation failed: {err}"))?;
    let key = ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
        .map_err(|err| anyhow::anyhow!("ed25519 key parse failed: {err}"))?;
    let cred_id = "owner-e2e-cred".to_owned();
    let pub_json = json!({
        "credential_id": cred_id,
        "algorithm": "ed25519",
        "public_key": hex::encode(key.public_key().as_ref()),
    })
    .to_string();
    Ok((cred_id, key, pub_json))
}

async fn owner_passkey_login(
    http: &reqwest::Client,
    badge_url: &str,
    owner_fp_str: &str,
    owner_cred_id: &str,
    owner_key: &ring::signature::Ed25519KeyPair,
) -> Result<String> {
    let challenge_resp = http
        .get(format!("{badge_url}/web/passkey/challenge"))
        .send()
        .await
        .context("passkey challenge request")?;
    if !challenge_resp.status().is_success() {
        let s = challenge_resp.status();
        let body = challenge_resp.text().await.unwrap_or_default();
        bail!("passkey challenge failed: {s} {body}");
    }
    let challenge_val: Value = challenge_resp
        .json()
        .await
        .context("passkey challenge json")?;
    let challenge = challenge_val
        .get("challenge")
        .and_then(Value::as_str)
        .context("passkey challenge missing challenge field")?;
    let signature = hex::encode(owner_key.sign(challenge.as_bytes()).as_ref());
    let login_resp = http
        .post(format!("{badge_url}/web/login"))
        .header("Tailscale-User-Login", "owner@example.com")
        .header("X-Badge-Fingerprint", owner_fp_str)
        .json(&json!({
            "credential_id": owner_cred_id,
            "challenge": challenge,
            "signature": signature,
        }))
        .send()
        .await
        .context("owner web login request")?;
    if !login_resp.status().is_success() {
        let s = login_resp.status();
        let body: String = login_resp.text().await.unwrap_or_default();
        bail!("owner web login failed: {s} {body}");
    }
    let mut owner_cred = String::new();
    if let Some(cookie) = login_resp
        .headers()
        .get("set-cookie")
        .and_then(|v| v.to_str().ok())
    {
        if let Some(pair) = cookie.split(';').next() {
            if let Some((name, value)) = pair.split_once('=') {
                if name.trim() == "sage_badge_session" {
                    owner_cred = value.trim().to_owned();
                }
            }
        }
    }
    if owner_cred.is_empty() {
        bail!("owner web login returned no sage_badge_session cookie");
    }
    let _ = login_resp.text().await;
    Ok(owner_cred)
}

struct BadgeChild(tokio::process::Child);

impl Drop for BadgeChild {
    fn drop(&mut self) {
        let _ = self.0.start_kill();
    }
}

struct JoinedBadge {
    client: DocketClient,
    badge_id: String,
}

struct Harness {
    http: reqwest::Client,
    badge_url: String,
    _badge_guard: BadgeChild,
    owner_cred: String,
    owner_fp: Value,
    owner_badge_id: String,
    chief_cred: String,
    chief_fp: Value,
    store: Arc<DocketStore>,
    server: RunningServer,
    docket_url: String,
    _dir: TempDir,
}

impl Harness {
    async fn start() -> Result<Self> {
        let dir = TempDir::new().context("tempdir")?;
        let badge_db = dir.path().join("badge.sqlite");
        let badge_db_str = badge_db.to_string_lossy().into_owned();
        let bin = badge_bin();
        let bin_str = bin.to_string_lossy().into_owned();

        // 1. Init DB with the real binary.
        let status = std::process::Command::new(&bin)
            .args(["init", "--handle", "owner", "--name", "Owner", "--db"])
            .arg(&badge_db_str)
            .status()
            .with_context(|| format!("badge init spawn failed for {bin_str}"))?;
        if !status.success() {
            bail!("badge init failed with status {status}");
        }

        // 2. Start the real badge server on a free loopback port with an ephemeral Ed25519 owner key.
        let (owner_cred_id, owner_key, owner_pub_json) = generate_owner_keypair()?;
        let port = free_port()?;
        let badge_url = format!("http://127.0.0.1:{port}");
        let child = tokio::process::Command::new(&bin)
            .args(["serve", "--bind", &format!("127.0.0.1:{port}"), "--db"])
            .arg(&badge_db_str)
            .args([
                "--owner-login",
                "owner@example.com",
                "--owner-public-key",
                &owner_pub_json,
            ])
            .kill_on_drop(true)
            .spawn()
            .context("badge serve spawn")?;
        let guard = BadgeChild(child);
        let http = reqwest::Client::new();

        // Poll /health up to 5s.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut healthy = false;
        while Instant::now() < deadline {
            match http.get(format!("{badge_url}/health")).send().await {
                Ok(resp) if resp.status().is_success() => {
                    healthy = true;
                    break;
                }
                _ => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
        if !healthy {
            bail!("badge server did not become healthy at {badge_url}");
        }

        // 3. Owner bootstrap via /web/passkey/challenge + signed /web/login.
        let owner_fp = make_fp("owner-e2e");
        let owner_fp_str = owner_fp.to_string();
        let owner_cred =
            owner_passkey_login(&http, &badge_url, &owner_fp_str, &owner_cred_id, &owner_key)
                .await?;

        // Partial harness values needed by the owner_op helper logic below;
        // construct the direct-call context inline instead of a full Harness.
        let owner_badge_id = {
            let (status, value) = badge_post(BadgePost {
                http: &http,
                badge_url: &badge_url,
                path: "/api/badge/v1/ops/whoami",
                body: json!({}),
                bearer: Some(owner_cred.as_str()),
                fingerprint: Some(owner_fp_str.as_str()),
                tailscale: true,
                launcher_secret: None,
            })
            .await?;
            if status != 200 {
                bail!("whoami failed: {status} {value}");
            }
            let result = result_of(&value, "whoami")?;
            field_str(field(&result, "badge", "whoami"), "id", "whoami").to_owned()
        };

        // Issue a chief badge (docket admin identity, see module docs).
        let chief_id = {
            let value = owner_op(
                &http,
                &badge_url,
                &owner_cred,
                owner_fp_str.as_str(),
                "badge-issue",
                json!({
                    "kind": "chief",
                    "handle": "chiefx",
                    "name": "Chief E2E",
                    "note": "e2e chief"
                }),
            )
            .await?;
            field_str(field(&value, "badge", "badge-issue"), "id", "badge-issue").to_owned()
        };

        // Register a launcher that may open agent sessions for non-owner kinds.
        let launcher_secret = {
            let value = owner_op(
                &http,
                &badge_url,
                &owner_cred,
                owner_fp_str.as_str(),
                "launcher-register",
                json!({
                    "name": "e2e-launcher",
                    "allowed_kinds": ["chief", "member", "manager", "worker", "reviewer", "visitor", "session"]
                }),
            )
            .await?;
            field_str(&value, "credential", "launcher-register").to_owned()
        };

        // Open the chief agent session. Its binding is the chief fingerprint.
        let chief_fp = make_fp("chief-e2e");
        let chief_fp_str = chief_fp.to_string();
        let chief_cred = {
            let (status, value) = badge_post(BadgePost {
                http: &http,
                badge_url: &badge_url,
                path: "/api/badge/v1/ops/session-open",
                body: json!({
                    "badge_id": chief_id,
                    "renew_length_ms": 3600000,
                    "target_fingerprint": chief_fp
                }),
                bearer: None,
                fingerprint: Some(chief_fp_str.as_str()),
                tailscale: false,
                launcher_secret: Some(launcher_secret.as_str()),
            })
            .await?;
            if status != 200 {
                bail!("session-open chief failed: {status} {value}");
            }
            field_str(
                &result_of(&value, "session-open")?,
                "credential",
                "session-open",
            )
            .to_owned()
        };

        // 4. Start the real docket server against the real badge office.
        let store = Arc::new(DocketStore::open_in_memory()?);
        let bind_addr: SocketAddr = "127.0.0.1:0".parse()?;
        let config = ServerConfig {
            bind_addr,
            badge_client: BadgeClient::new(badge_url.clone()).with_fingerprint(chief_fp.clone()),
            stream_secret: Some(chief_cred.clone()),
            clock: Arc::new(now_ms),
        };
        let server = spawn_server(store.clone(), config).await?;
        let docket_url = format!("http://{}", server.addr);

        Ok(Self {
            http,
            badge_url,
            _badge_guard: guard,
            owner_cred,
            owner_fp,
            owner_badge_id,
            chief_cred,
            chief_fp,
            store,
            server,
            docket_url,
            _dir: dir,
        })
    }

    async fn stop(&mut self) {
        self.server.shutdown().await;
    }

    fn admin(&self) -> DocketClient {
        DocketClient::new(self.docket_url.clone())
            .with_session(self.chief_cred.clone())
            .with_fingerprint(self.chief_fp.clone())
    }

    async fn owner_op(&self, name: &str, body: Value) -> Result<Value> {
        let owner_fp_str = self.owner_fp.to_string();
        owner_op(
            &self.http,
            &self.badge_url,
            &self.owner_cred,
            owner_fp_str.as_str(),
            name,
            body,
        )
        .await
    }

    fn worker_offer(&self, handle: &str, name: &str, doors: &[Value]) -> Value {
        json!({
            "kind": "worker",
            "audience": "in_house",
            "handle": handle,
            "name": name,
            "project": "ap",
            "manager": self.owner_badge_id,
            "term": { "kind": "until", "until": now_ms() + 30 * 86_400_000 },
            "ttl_ms": 600000,
            "limits": limits(),
            "doors": doors
        })
    }

    fn reviewer_offer(&self, handle: &str, name: &str, doors: &[Value]) -> Value {
        json!({
            "kind": "reviewer",
            "audience": "in_house",
            "handle": handle,
            "name": name,
            "project": "ap",
            "manager": self.owner_badge_id,
            "term": { "kind": "until", "until": now_ms() + 30 * 86_400_000 },
            "ttl_ms": 600000,
            "limits": limits(),
            "doors": doors
        })
    }

    async fn mint(&self, offer: Value) -> Result<String> {
        let value = self.owner_op("invite-mint", offer).await?;
        Ok(field_str(&value, "code", "invite-mint").to_owned())
    }

    async fn join(&self, code: &str, label: &str) -> Result<JoinedBadge> {
        let fp = make_fp(label);
        let fp_str = fp.to_string();
        let (status, value) = badge_post(BadgePost {
            http: &self.http,
            badge_url: &self.badge_url,
            path: "/api/badge/v1/ops/join",
            body: json!({ "code": code }),
            bearer: None,
            fingerprint: Some(fp_str.as_str()),
            tailscale: false,
            launcher_secret: None,
        })
        .await?;
        if status != 200 {
            bail!("join {label} failed: {status} {value}");
        }
        let result = result_of(&value, "join")?;
        let credential = field_str(&result, "credential", "join").to_owned();
        let badge_id = field_str(field(&result, "badge", "join"), "id", "join").to_owned();
        let client = DocketClient::new(self.docket_url.clone())
            .with_session(credential)
            .with_fingerprint(fp);
        Ok(JoinedBadge { client, badge_id })
    }

    async fn mint_and_join(&self, offer: Value, label: &str) -> Result<JoinedBadge> {
        let code = self.mint(offer).await?;
        self.join(code.as_str(), label).await
    }
}

fn result_of(value: &Value, ctx: &str) -> Result<Value> {
    if value.get("ok") != Some(&Value::Bool(true)) {
        bail!("{ctx}: badge response not ok: {value}");
    }
    match value.get("result") {
        Some(r) => Ok(r.clone()),
        None => bail!("{ctx}: badge response missing result: {value}"),
    }
}

struct BadgePost<'a> {
    http: &'a reqwest::Client,
    badge_url: &'a str,
    path: &'a str,
    body: Value,
    bearer: Option<&'a str>,
    fingerprint: Option<&'a str>,
    tailscale: bool,
    launcher_secret: Option<&'a str>,
}

async fn badge_post(request: BadgePost<'_>) -> Result<(u16, Value)> {
    let mut req = request
        .http
        .post(format!("{}{}", request.badge_url, request.path))
        .json(&request.body);
    if let Some(secret) = request.bearer {
        req = req.bearer_auth(secret);
    }
    if let Some(fp) = request.fingerprint {
        req = req.header("X-Badge-Fingerprint", fp);
    }
    if request.tailscale {
        req = req.header("Tailscale-User-Login", "owner@example.com");
    }
    if let Some(secret) = request.launcher_secret {
        req = req.header("X-Launcher-Secret", secret);
    }
    let resp = req.send().await.context("badge http request")?;
    let status = resp.status().as_u16();
    let text = resp.text().await.context("badge http body")?;
    let value: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(_) => json!({ "raw": text }),
    };
    Ok((status, value))
}

async fn owner_op(
    http: &reqwest::Client,
    badge_url: &str,
    owner_cred: &str,
    owner_fp_str: &str,
    name: &str,
    body: Value,
) -> Result<Value> {
    let path = format!("/api/badge/v1/ops/{name}");
    let (status, value) = badge_post(BadgePost {
        http,
        badge_url,
        path: path.as_str(),
        body,
        bearer: Some(owner_cred),
        fingerprint: Some(owner_fp_str),
        tailscale: true,
        launcher_secret: None,
    })
    .await?;
    if status != 200 {
        bail!("badge op {name} failed: {status} {value}");
    }
    result_of(&value, name)
}

// ---------------------------------------------------------------------------
// Scenario 1: fail closed when badge is unreachable
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fail_closed_when_badge_unreachable() -> Result<()> {
    let closed = free_port()?;
    let closed_url = format!("http://127.0.0.1:{closed}");
    let store = Arc::new(DocketStore::open_in_memory()?);
    let bind_addr: SocketAddr = "127.0.0.1:0".parse()?;
    let config = ServerConfig {
        bind_addr,
        badge_client: BadgeClient::new(closed_url),
        stream_secret: None,
        clock: Arc::new(now_ms),
    };
    let mut server = spawn_server(store, config).await?;
    let base = format!("http://{}", server.addr);

    // Via DocketClient: even a garbage domain payload must surface
    // BadgeUnavailable, proving the badge check runs before payload parse.
    let client = DocketClient::new(base.clone()).with_session("closed-port-secret");
    let err = op_err(
        &client,
        "ticket-file",
        json!({ "project": 12345, "title": ["not", "a", "string"], "commit": "maybe" }),
        "fail-closed client op",
    )
    .await;
    assert!(
        matches!(err, DocketError::BadgeUnavailable(_)),
        "expected BadgeUnavailable, got {err:?}"
    );

    // Raw malformed JSON body: still 503 badge_unavailable, never a parse error.
    let resp = reqwest::Client::new()
        .post(format!("{base}/api/docket/v1/ops/ticket-file"))
        .bearer_auth("closed-port-secret")
        .header("content-type", "application/json")
        .body("not json{{")
        .send()
        .await?;
    assert_eq!(resp.status().as_u16(), 503);
    let text = resp.text().await?;
    let value: Value = serde_json::from_str(&text)?;
    assert_eq!(value["code"], json!("badge_unavailable"), "body: {value}");
    assert!(
        !value.to_string().contains("invalid JSON"),
        "payload was parsed before badge check: {value}"
    );
    assert!(
        !value.to_string().contains("closed-port-secret"),
        "secret leaked: {value}"
    );

    server.shutdown().await;
    Ok(())
}

// ---------------------------------------------------------------------------
// Scenario 2: auth, field doors, project scope, max_live
// ---------------------------------------------------------------------------

#[tokio::test]
async fn auth_field_doors_project_scope_and_max_live() -> Result<()> {
    let mut harness = Harness::start().await?;
    let admin = harness.admin();

    // Unauthenticated op fails Unauthorized before anything else.
    let anon = DocketClient::new(harness.docket_url.clone());
    let err = op_err(&anon, "project-list", json!({}), "unauthenticated").await;
    assert!(
        matches!(err, DocketError::Unauthorized(_)),
        "expected Unauthorized, got {err:?}"
    );

    // Admin (chief, implicit administer) creates AP and OTHER.
    let ap = op_ok(
        &admin,
        "project-create",
        json!({ "key": "AP", "slug": "ap", "title": "Alpha", "audience": "in_house" }),
        "create AP",
    )
    .await;
    assert_eq!(field_str(&ap, "key", "create AP"), "AP");
    op_ok(
        &admin,
        "project-create",
        json!({ "key": "OTHER", "slug": "other", "title": "Other", "audience": "in_house" }),
        "create OTHER",
    )
    .await;

    // Member with `file` on AP and `read` on AP. (Badge catalogue reserves
    // scope `all` for owner/chief, so read is project-scoped; docket
    // assertions below are unchanged.)
    let member = harness
        .mint_and_join(
            member_offer(
                "membera",
                "Member A",
                &[door("file", "AP"), door("read", "AP")],
            ),
            "member-a",
        )
        .await?;

    // commit:false files AP-1 into Backlog.
    let filed = op_ok(
        &member.client,
        "ticket-file",
        json!({ "project": "AP", "title": "member backlog task", "commit": false }),
        "member file backlog",
    )
    .await;
    let ap1 = ticket_id_of(&filed, "member file backlog");
    assert_eq!(state_kind(&filed, "member file backlog"), "backlog");

    // commit:true requires `decide`, which the member does not hold.
    let err = op_err(
        &member.client,
        "ticket-file",
        json!({ "project": "AP", "title": "member ready task", "commit": true }),
        "member file commit",
    )
    .await;
    match err {
        DocketError::DoorClosed { door, .. } => {
            assert_eq!(door, "docket:decide");
        }
        other => panic!("expected DoorClosed docket:decide, got {other:?}"),
    }

    // Planner scoped to AP. The badge catalogue allows `plan` only for
    // manager (plus owner/chief), hence kind=manager.
    let planner = harness
        .mint_and_join(
            manager_offer(
                "managera",
                "Manager A",
                &[door("plan", "AP"), door("read", "AP")],
            ),
            "manager-a",
        )
        .await?;

    // Admin files a Ready ticket in OTHER.
    let other_ticket = op_ok(
        &admin,
        "ticket-file",
        json!({ "project": "OTHER", "title": "other ready task", "commit": true }),
        "admin file OTHER",
    )
    .await;
    let other_id = ticket_id_of(&other_ticket, "admin file OTHER");
    assert_eq!(state_kind(&other_ticket, "admin file OTHER"), "ready");

    // Positive control: plan on AP works.
    let planned = op_ok(
        &planner.client,
        "ticket-plan",
        json!({ "id": ap1, "plan": "sequence the work" }),
        "planner plan AP-1",
    )
    .await;
    assert_eq!(planned["plan"], json!("sequence the work"));

    // Plan scoped to AP is refused on OTHER-1.
    let err = op_err(
        &planner.client,
        "ticket-plan",
        json!({ "id": other_id, "plan": "should not land" }),
        "planner plan OTHER",
    )
    .await;
    match err {
        DocketError::DoorClosed { door, .. } => assert_eq!(door, "docket:plan"),
        other => panic!("expected DoorClosed docket:plan, got {other:?}"),
    }

    // Worker with claim(max_live=1) on AP.
    let worker = harness
        .mint_and_join(
            harness.worker_offer(
                "workera",
                "Worker A",
                &[door_claim("AP", 1), door("read", "AP")],
            ),
            "worker-a",
        )
        .await?;

    let first = op_ok(
        &admin,
        "ticket-file",
        json!({ "project": "AP", "title": "claimable one", "commit": true }),
        "admin file claimable one",
    )
    .await;
    let first_id = ticket_id_of(&first, "claimable one");
    let second = op_ok(
        &admin,
        "ticket-file",
        json!({ "project": "AP", "title": "claimable two", "commit": true }),
        "admin file claimable two",
    )
    .await;
    let second_id = ticket_id_of(&second, "claimable two");

    let claimed = op_ok(
        &worker.client,
        "claim",
        json!({ "id": first_id, "lease_ms": 600000 }),
        "worker claim first",
    )
    .await;
    assert_eq!(state_kind(&claimed, "worker claim first"), "claimed");
    let epoch = claim_epoch(&claimed, "worker claim first");

    // Second live claim exceeds max_live=1.
    let err = op_err(
        &worker.client,
        "claim",
        json!({ "id": second_id, "lease_ms": 600000 }),
        "worker claim second",
    )
    .await;
    assert!(
        matches!(err, DocketError::Conflict(_)),
        "expected Conflict for max_live, got {err:?}"
    );

    // Renewing the live first claim succeeds.
    let renewed = op_ok(
        &worker.client,
        "renew",
        json!({ "id": first_id, "epoch": epoch, "lease_ms": 600000 }),
        "worker renew first",
    )
    .await;
    assert_eq!(state_kind(&renewed, "worker renew first"), "claimed");
    assert_eq!(claim_epoch(&renewed, "worker renew first"), epoch);

    harness.stop().await;
    Ok(())
}

// ---------------------------------------------------------------------------
// Scenario 3: guest wall, no self-review, dependency unblock
// ---------------------------------------------------------------------------

#[tokio::test]
async fn guest_wall_and_no_self_review_and_dep_unblock() -> Result<()> {
    let mut harness = Harness::start().await?;
    let admin = harness.admin();

    op_ok(
        &admin,
        "project-create",
        json!({ "key": "AP", "slug": "ap", "title": "Alpha", "audience": "in_house" }),
        "create AP",
    )
    .await;
    op_ok(
        &admin,
        "project-create",
        json!({ "key": "PUB", "slug": "pub", "title": "Public", "audience": "guest" }),
        "create PUB",
    )
    .await;

    // AP-1 Ready, AP-2 Blocked{waiting:1} on AP-1.
    let blocker = op_ok(
        &admin,
        "ticket-file",
        json!({ "project": "AP", "title": "blocker task", "commit": true }),
        "file AP-1",
    )
    .await;
    let ap1 = ticket_id_of(&blocker, "file AP-1");
    assert_eq!(state_kind(&blocker, "file AP-1"), "ready");

    let blocked = op_ok(
        &admin,
        "ticket-file",
        json!({
            "project": "AP",
            "title": "blocked task",
            "commit": true,
            "blockers": [ap1]
        }),
        "file AP-2 blocked",
    )
    .await;
    let ap2 = ticket_id_of(&blocked, "file AP-2 blocked");
    assert_eq!(state_kind(&blocked, "file AP-2 blocked"), "blocked");
    match state_field(&blocked, "waiting", "file AP-2 blocked").as_u64() {
        Some(1) => {}
        other => panic!("expected waiting=1, got {other:?} in {blocked}"),
    }

    // Real Visitor badge. The badge catalogue only allows guest badges to
    // hold doors on guest scopes (`guest`, `guest-*`) and denies `file` to
    // visitors, so the visitor's grant is a badge-valid guest-scope read.
    // The docket guest wall (checked before any door) still applies in
    // full, which is what is asserted here. A public in-house member
    // holding PUB doors demonstrates file/show on the Guest project below.
    let visitor = harness
        .mint_and_join(
            visitor_offer("visitorg", "Visitor G", &[door("read", "guest-pub")]),
            "visitor-g",
        )
        .await?;

    let err = op_err(
        &visitor.client,
        "ticket-show",
        json!({ "id": ap1 }),
        "visitor show AP-1",
    )
    .await;
    match err {
        DocketError::GuestWall { audience, badge } => {
            assert_eq!(audience, "in_house");
            assert_eq!(badge, visitor.badge_id);
        }
        other => panic!("expected GuestWall, got {other:?}"),
    }

    let err = op_err(
        &visitor.client,
        "ticket-file",
        json!({ "project": "AP", "title": "visitor intrudes", "commit": false }),
        "visitor file AP",
    )
    .await;
    assert!(
        matches!(err, DocketError::GuestWall { .. }),
        "expected GuestWall on AP file, got {err:?}"
    );

    // The visitor's badge-valid `guest-pub` scope cannot spell a docket
    // ProjectKey (`PUB`), so a PUB show is refused at the read door rather
    // than succeeding; the GuestWall itself (guest project) passes.
    let pub_seed = op_ok(
        &admin,
        "ticket-file",
        json!({ "project": "PUB", "title": "public seed", "commit": false }),
        "admin file PUB seed",
    )
    .await;
    let pub_seed_id = ticket_id_of(&pub_seed, "admin file PUB seed");
    let err = op_err(
        &visitor.client,
        "ticket-show",
        json!({ "id": pub_seed_id }),
        "visitor show PUB",
    )
    .await;
    match err {
        DocketError::DoorClosed { door, .. } => assert_eq!(door, "docket:read"),
        other => panic!("expected DoorClosed docket:read for visitor PUB show, got {other:?}"),
    }

    // A badge that can hold PUB doors (in-house member) files and shows in
    // the Guest project PUB.
    let public_member = harness
        .mint_and_join(
            member_offer(
                "publica",
                "Public A",
                &[door("file", "PUB"), door("read", "PUB")],
            ),
            "public-a",
        )
        .await?;
    let pub_filed = op_ok(
        &public_member.client,
        "ticket-file",
        json!({ "project": "PUB", "title": "public contribution", "commit": false }),
        "public member file PUB",
    )
    .await;
    let pub_id = ticket_id_of(&pub_filed, "public member file PUB");
    assert_eq!(state_kind(&pub_filed, "public member file PUB"), "backlog");
    let pub_shown = op_ok(
        &public_member.client,
        "ticket-show",
        json!({ "id": pub_id }),
        "public member show PUB",
    )
    .await;
    assert_eq!(ticket_id_of(&pub_shown, "public member show PUB"), pub_id);

    // Submitter: a member holding claim+review on AP claims and submits
    // AP-1. (Kind worker cannot hold `review` in the badge catalogue, so
    // the no-self-review path is exercised with a member claimer; a
    // worker-kind badge without review is refused at the door below.)
    let submitter = harness
        .mint_and_join(
            member_offer(
                "submitter",
                "Submitter S",
                &[
                    door_claim("AP", 5),
                    door("review", "AP"),
                    door("read", "AP"),
                    door("file", "AP"),
                ],
            ),
            "submitter-s",
        )
        .await?;

    let claimed = op_ok(
        &submitter.client,
        "claim",
        json!({ "id": ap1, "lease_ms": 600000 }),
        "submitter claim AP-1",
    )
    .await;
    let epoch = claim_epoch(&claimed, "submitter claim AP-1");
    let submitted = op_ok(
        &submitter.client,
        "submit",
        json!({ "id": ap1, "epoch": epoch }),
        "submitter submit AP-1",
    )
    .await;
    assert_eq!(state_kind(&submitted, "submitter submit AP-1"), "review");
    match state_field(&submitted, "submitter", "submit AP-1").as_str() {
        Some(s) if s == submitter.badge_id.as_str() => {}
        other => panic!("expected submitter {}, got {other:?}", submitter.badge_id),
    }

    // Same badge tries to accept its own submission: no_self_review.
    let err = op_err(
        &submitter.client,
        "accept",
        json!({ "id": ap1 }),
        "submitter self accept",
    )
    .await;
    match err {
        DocketError::Forbidden(msg) => {
            assert!(
                msg.contains("no_self_review"),
                "expected no_self_review, got {msg}"
            );
        }
        other => panic!("expected Forbidden no_self_review, got {other:?}"),
    }

    // Separate reviewer accepts: AP-1 -> Done and AP-2 atomically -> Ready.
    let reviewer = harness
        .mint_and_join(
            harness.reviewer_offer(
                "reviewx",
                "Reviewer X",
                &[door("review", "AP"), door("read", "AP")],
            ),
            "reviewer-x",
        )
        .await?;
    let accepted = op_ok(
        &reviewer.client,
        "accept",
        json!({ "id": ap1 }),
        "reviewer accept AP-1",
    )
    .await;
    assert_eq!(state_kind(&accepted, "reviewer accept AP-1"), "done");

    let ap2_after = op_ok(
        &admin,
        "ticket-show",
        json!({ "id": ap2 }),
        "admin show AP-2 after accept",
    )
    .await;
    assert_eq!(state_kind(&ap2_after, "show AP-2 after"), "ready");

    harness.stop().await;
    Ok(())
}

// ---------------------------------------------------------------------------
// Scenario 4: fencing epochs, cascade promote, cycle, sprint close
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fencing_epochs_cascade_cycle_and_sprint_close() -> Result<()> {
    let mut harness = Harness::start().await?;
    let admin = harness.admin();

    op_ok(
        &admin,
        "project-create",
        json!({ "key": "AP", "slug": "ap", "title": "Alpha", "audience": "in_house" }),
        "create AP",
    )
    .await;

    let claimer = harness
        .mint_and_join(
            member_offer(
                "claimerx",
                "Claimer X",
                &[door_claim("AP", 5), door("read", "AP"), door("file", "AP")],
            ),
            "claimer-x",
        )
        .await?;

    // --- Fencing: claim -> release -> reclaim increases epoch; stale fails.
    let fenced = op_ok(
        &admin,
        "ticket-file",
        json!({ "project": "AP", "title": "fenced task", "commit": true }),
        "file fenced",
    )
    .await;
    let fenced_id = ticket_id_of(&fenced, "file fenced");

    let first_claim = op_ok(
        &claimer.client,
        "claim",
        json!({ "id": fenced_id, "lease_ms": 600000 }),
        "claim first",
    )
    .await;
    let epoch1 = claim_epoch(&first_claim, "claim first");

    let released = op_ok(
        &claimer.client,
        "release",
        json!({ "id": fenced_id, "epoch": epoch1 }),
        "release first",
    )
    .await;
    assert_eq!(state_kind(&released, "release first"), "ready");

    let second_claim = op_ok(
        &claimer.client,
        "claim",
        json!({ "id": fenced_id, "lease_ms": 600000 }),
        "reclaim second",
    )
    .await;
    let epoch2 = claim_epoch(&second_claim, "reclaim second");
    assert!(epoch2 > epoch1, "epoch must increase: {epoch1} -> {epoch2}");

    let err = op_err(
        &claimer.client,
        "renew",
        json!({ "id": fenced_id, "epoch": epoch1, "lease_ms": 600000 }),
        "stale renew",
    )
    .await;
    assert!(
        matches!(err, DocketError::Conflict(_)),
        "expected Conflict on stale renew, got {err:?}"
    );

    let err = op_err(
        &claimer.client,
        "submit",
        json!({ "id": fenced_id, "epoch": epoch1 }),
        "stale submit",
    )
    .await;
    assert!(
        matches!(err, DocketError::Conflict(_)),
        "expected Conflict on stale submit, got {err:?}"
    );

    // --- Promote cascade: parent + backlog child + grandchild.
    let parent = op_ok(
        &admin,
        "ticket-file",
        json!({ "project": "AP", "title": "parent task", "commit": false }),
        "file parent",
    )
    .await;
    let parent_id = ticket_id_of(&parent, "file parent");
    let child = op_ok(
        &admin,
        "ticket-file",
        json!({ "project": "AP", "title": "child task", "commit": false }),
        "file child",
    )
    .await;
    let child_id = ticket_id_of(&child, "file child");
    let grandchild = op_ok(
        &admin,
        "ticket-file",
        json!({ "project": "AP", "title": "grandchild task", "commit": false }),
        "file grandchild",
    )
    .await;
    let grandchild_id = ticket_id_of(&grandchild, "file grandchild");

    op_ok(
        &admin,
        "ticket-link",
        json!({ "from": child_id, "to": parent_id, "kind": "parent" }),
        "link child->parent",
    )
    .await;
    op_ok(
        &admin,
        "ticket-link",
        json!({ "from": grandchild_id, "to": child_id, "kind": "parent" }),
        "link grandchild->child",
    )
    .await;

    let promoted = op_ok(
        &admin,
        "promote",
        json!({ "id": parent_id }),
        "promote parent",
    )
    .await;
    match promoted.get("tickets").and_then(Value::as_array) {
        Some(tickets) => assert_eq!(
            tickets.len(),
            3,
            "cascade must promote 3 tickets: {promoted}"
        ),
        None => panic!("promote response missing tickets array: {promoted}"),
    }
    for id in [
        parent_id.as_str(),
        child_id.as_str(),
        grandchild_id.as_str(),
    ] {
        let shown = op_ok(&admin, "ticket-show", json!({ "id": id }), "show promoted").await;
        assert_eq!(state_kind(&shown, "show promoted"), "ready", "ticket {id}");
    }

    // --- dep-add cycle returns Conflict.
    let cx = op_ok(
        &admin,
        "ticket-file",
        json!({ "project": "AP", "title": "cycle x", "commit": true }),
        "file cycle x",
    )
    .await;
    let cx_id = ticket_id_of(&cx, "file cycle x");
    let cy = op_ok(
        &admin,
        "ticket-file",
        json!({ "project": "AP", "title": "cycle y", "commit": true }),
        "file cycle y",
    )
    .await;
    let cy_id = ticket_id_of(&cy, "file cycle y");

    op_ok(
        &admin,
        "dep-add",
        json!({ "blocker": cx_id, "blocked": cy_id }),
        "dep-add x->y",
    )
    .await;
    let err = op_err(
        &admin,
        "dep-add",
        json!({ "blocker": cy_id, "blocked": cx_id }),
        "dep-add cycle",
    )
    .await;
    assert!(
        matches!(err, DocketError::Conflict(_)),
        "expected Conflict on cycle, got {err:?}"
    );

    // --- Sprint lifecycle: plan -> start -> close clears non-terminal sprint.
    let planned_sprint = op_ok(
        &admin,
        "sprint-plan",
        json!({ "project": "AP", "name": "S1", "goal": "ship it" }),
        "sprint-plan",
    )
    .await;
    assert_eq!(field_str(&planned_sprint, "life", "sprint-plan"), "planned");
    let sprint_id = field_str(&planned_sprint, "id", "sprint-plan").to_owned();

    let started = op_ok(
        &admin,
        "sprint-start",
        json!({ "project": "AP", "name": "S1" }),
        "sprint-start",
    )
    .await;
    assert_eq!(field_str(&started, "life", "sprint-start"), "active");

    // Non-terminal ticket in the sprint.
    let sprint_ticket = op_ok(
        &admin,
        "ticket-file",
        json!({
            "project": "AP",
            "title": "sprint open task",
            "commit": true,
            "sprint": sprint_id
        }),
        "file sprint open",
    )
    .await;
    let sprint_ticket_id = ticket_id_of(&sprint_ticket, "file sprint open");
    assert_eq!(
        field(&sprint_ticket, "sprint", "file sprint open"),
        &json!(sprint_id),
    );

    // Done ticket in the sprint keeps its sprint after close.
    let done_ticket = op_ok(
        &admin,
        "ticket-file",
        json!({
            "project": "AP",
            "title": "sprint done task",
            "commit": true,
            "sprint": sprint_id
        }),
        "file sprint done",
    )
    .await;
    let done_id = ticket_id_of(&done_ticket, "file sprint done");
    let done_claim = op_ok(
        &claimer.client,
        "claim",
        json!({ "id": done_id, "lease_ms": 600000 }),
        "claim sprint done",
    )
    .await;
    let done_epoch = claim_epoch(&done_claim, "claim sprint done");
    op_ok(
        &claimer.client,
        "submit",
        json!({ "id": done_id, "epoch": done_epoch }),
        "submit sprint done",
    )
    .await;
    let reviewer = harness
        .mint_and_join(
            harness.reviewer_offer(
                "reviewy",
                "Reviewer Y",
                &[door("review", "AP"), door("read", "AP")],
            ),
            "reviewer-y",
        )
        .await?;
    op_ok(
        &reviewer.client,
        "accept",
        json!({ "id": done_id }),
        "accept sprint done",
    )
    .await;

    let closed = op_ok(
        &admin,
        "sprint-close",
        json!({ "project": "AP", "name": "S1" }),
        "sprint-close",
    )
    .await;
    assert_eq!(field_str(&closed, "life", "sprint-close"), "closed");

    let open_after = op_ok(
        &admin,
        "ticket-show",
        json!({ "id": sprint_ticket_id }),
        "show sprint open after close",
    )
    .await;
    assert_eq!(
        field(&open_after, "sprint", "show sprint open after close"),
        &Value::Null,
        "sprint must be cleared on non-terminal ticket: {open_after}"
    );

    let done_after = op_ok(
        &admin,
        "ticket-show",
        json!({ "id": done_id }),
        "show sprint done after close",
    )
    .await;
    assert_eq!(
        field(&done_after, "sprint", "show sprint done after close"),
        &json!(sprint_id),
        "Done ticket must retain sprint: {done_after}"
    );

    // ticket.sprint_closed event written for the cleared ticket only.
    let history = op_ok(
        &admin,
        "ticket-history",
        json!({ "id": sprint_ticket_id, "limit": 50 }),
        "history sprint open",
    )
    .await;
    match history.get("events").and_then(Value::as_array) {
        Some(events) => {
            let found = events
                .iter()
                .any(|e| e.get("kind").and_then(Value::as_str) == Some("ticket.sprint_closed"));
            assert!(found, "missing ticket.sprint_closed event: {history}");
        }
        None => panic!("history missing events array: {history}"),
    }

    harness.stop().await;
    Ok(())
}

// ---------------------------------------------------------------------------
// Scenario 5: live badge-stream revocation + sequence guard
// ---------------------------------------------------------------------------

#[tokio::test]
async fn live_badge_stream_revocation_and_sequence_guard() -> Result<()> {
    let mut harness = Harness::start().await?;
    let admin = harness.admin();

    op_ok(
        &admin,
        "project-create",
        json!({ "key": "AP", "slug": "ap", "title": "Alpha", "audience": "in_house" }),
        "create AP",
    )
    .await;

    // --- Live revocation: real badge-suspend frees the claim via the stream.
    let live_ticket = op_ok(
        &admin,
        "ticket-file",
        json!({ "project": "AP", "title": "live revoke task", "commit": true }),
        "file live ticket",
    )
    .await;
    let live_id = ticket_id_of(&live_ticket, "file live ticket");

    let worker = harness
        .mint_and_join(
            harness.worker_offer(
                "liveworker",
                "Live Worker",
                &[door_claim("AP", 2), door("read", "AP")],
            ),
            "live-worker",
        )
        .await?;

    let claimed = op_ok(
        &worker.client,
        "claim",
        json!({ "id": live_id, "lease_ms": 600000 }),
        "worker claim live",
    )
    .await;
    assert_eq!(state_kind(&claimed, "worker claim live"), "claimed");
    let live_epoch = claim_epoch(&claimed, "worker claim live");

    // Owner suspends the worker through the real badge server.
    harness
        .owner_op(
            "badge-suspend",
            json!({ "badge_id": worker.badge_id, "reason": "e2e revocation" }),
        )
        .await?;

    // Settle the stream explicitly once, then rely on the server poller.
    let system = BadgeId::parse("system")?;
    let poll_client =
        BadgeClient::new(harness.badge_url.clone()).with_fingerprint(harness.chief_fp.clone());
    match poll_once(
        &poll_client,
        harness.store.as_ref(),
        &system,
        harness.chief_cred.as_str(),
        now_ms(),
    )
    .await
    {
        Ok(_) => {}
        Err(e) => panic!("manual badge_stream poll failed: {e:?}"),
    }

    let deadline = Instant::now() + Duration::from_secs(5);
    let final_ticket = loop {
        let shown = op_ok(&admin, "ticket-show", json!({ "id": live_id }), "show live").await;
        if state_kind(&shown, "show live") == "ready" {
            break shown;
        }
        if Instant::now() >= deadline {
            panic!("ticket {live_id} was not revoked back to Ready: {shown}");
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    assert_eq!(state_kind(&final_ticket, "show live after revoke"), "ready");
    match state_field(&final_ticket, "last_epoch", "show live after revoke").as_u64() {
        Some(n) if n == live_epoch => {}
        other => panic!("expected last_epoch {live_epoch}, got {other:?}"),
    }

    // --- ConsumerFreesOnlyEarlierClaims: seq <= claim seq never frees,
    // seq > claim seq frees.
    let guard_ticket = op_ok(
        &admin,
        "ticket-file",
        json!({ "project": "AP", "title": "sequence guard task", "commit": true }),
        "file guard ticket",
    )
    .await;
    let guard_id = ticket_id_of(&guard_ticket, "file guard ticket");

    let worker2 = harness
        .mint_and_join(
            harness.worker_offer(
                "guardworker",
                "Guard Worker",
                &[door_claim("AP", 2), door("read", "AP")],
            ),
            "guard-worker",
        )
        .await?;

    let claimed2 = op_ok(
        &worker2.client,
        "claim",
        json!({ "id": guard_id, "lease_ms": 600000 }),
        "worker2 claim guard",
    )
    .await;
    assert_eq!(state_kind(&claimed2, "worker2 claim guard"), "claimed");
    let seq_at_claim = match state_field(&claimed2, "badge_stream_seq", "worker2 claim").as_i64() {
        Some(n) => n,
        None => panic!("claim missing badge_stream_seq: {claimed2}"),
    };
    let worker2_badge = BadgeId::parse(worker2.badge_id.as_str())?;

    // Older-or-equal event (seq == S) must NOT free the claim.
    let stale = BadgeStreamEvent {
        seq: seq_at_claim,
        at: now_ms(),
        kind: "badge.suspended".to_owned(),
        badge: worker2_badge.clone(),
        payload: json!({}),
    };
    let revoked = process_stream_event(harness.store.as_ref(), &system, &stale, now_ms())?;
    assert_eq!(revoked, 0, "seq <= S must not free a claim recorded at S");
    let still = op_ok(
        &admin,
        "ticket-show",
        json!({ "id": guard_id }),
        "show guard stale",
    )
    .await;
    assert_eq!(state_kind(&still, "show guard stale"), "claimed");

    // A strictly later event (seq == S+1) DOES free it.
    let later = BadgeStreamEvent {
        seq: seq_at_claim + 1,
        at: now_ms(),
        kind: "badge.suspended".to_owned(),
        badge: worker2_badge,
        payload: json!({}),
    };
    let revoked = process_stream_event(harness.store.as_ref(), &system, &later, now_ms())?;
    assert_eq!(revoked, 1, "seq > S must free a claim recorded at S");
    let freed = op_ok(
        &admin,
        "ticket-show",
        json!({ "id": guard_id }),
        "show guard freed",
    )
    .await;
    assert_eq!(state_kind(&freed, "show guard freed"), "ready");

    harness.stop().await;
    Ok(())
}
