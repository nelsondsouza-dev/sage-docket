use serde_json::{json, Value};

use super::{handle_jsonrpc, tools_for_caller};
use crate::ops::OP_SPECS;
use crate::store::DocketStore;
use crate::types::{BadgeId, BadgeKind, Caller, DocketDoorGrant, DoorScope};

fn badge(raw: &str) -> BadgeId {
    match BadgeId::parse(raw) {
        Ok(value) => value,
        Err(error) => panic!("invalid test badge {raw:?}: {error}"),
    }
}

fn caller(kind: BadgeKind, doors: Vec<DocketDoorGrant>) -> Caller {
    Caller {
        badge: badge("badge-1"),
        handle: "tester".to_owned(),
        kind,
        session_id: "session-1".to_owned(),
        doors,
        current_stream_seq: 0,
    }
}

fn door(right: &str) -> DocketDoorGrant {
    DocketDoorGrant {
        right: right.to_owned(),
        scope: DoorScope::All,
        max_live: None,
    }
}

fn store() -> DocketStore {
    match DocketStore::open_in_memory() {
        Ok(store) => store,
        Err(error) => panic!("in-memory store opens: {error}"),
    }
}

fn tool_names(caller: &Caller) -> Vec<String> {
    tools_for_caller(caller)
        .iter()
        .filter_map(|tool| tool["name"].as_str().map(ToOwned::to_owned))
        .collect()
}

fn response(store: &DocketStore, caller: &Caller, request: &Value) -> Value {
    match handle_jsonrpc(store, caller, request, 1_800_000_000_000) {
        Some(response) => response,
        None => panic!("expected a JSON-RPC response"),
    }
}

#[test]
fn owner_and_chief_see_all_operations() {
    assert_eq!(OP_SPECS.len(), 34);
    for kind in [BadgeKind::Owner, BadgeKind::Chief] {
        let names = tool_names(&caller(kind, Vec::new()));
        assert_eq!(names.len(), OP_SPECS.len(), "{kind:?}");
        for spec in OP_SPECS {
            assert!(
                names.iter().any(|name| name == spec.name),
                "{kind:?} must see {}: {names:?}",
                spec.name
            );
        }
    }
}

#[test]
fn file_only_caller_sees_only_the_file_operation() {
    let names = tool_names(&caller(BadgeKind::Member, vec![door("file")]));
    assert_eq!(names, vec!["ticket-file".to_owned()]);
}

#[test]
fn read_only_caller_sees_only_read_operations() {
    let names = tool_names(&caller(BadgeKind::Member, vec![door("read")]));
    let expected = vec![
        "project-list",
        "project-show",
        "ticket-show",
        "ticket-list",
        "ticket-history",
        "sprint-list",
        "sprint-show",
        "queue",
        "needs",
        "search",
    ];
    assert_eq!(names, expected);
    for spec in OP_SPECS {
        let visible = names.iter().any(|name| name == spec.name);
        assert_eq!(visible, spec.right == "read", "op {}", spec.name);
    }
}

#[test]
fn caller_without_doors_sees_no_tools() {
    assert!(tool_names(&caller(BadgeKind::Member, Vec::new())).is_empty());
}

#[test]
fn tools_have_the_mcp_shape() {
    let tools = tools_for_caller(&caller(BadgeKind::Owner, Vec::new()));
    for tool in &tools {
        assert!(tool["name"].is_string());
        assert!(tool["description"].is_string());
        assert_eq!(tool["inputSchema"]["type"], json!("object"));
        assert_eq!(tool["inputSchema"]["additionalProperties"], json!(true));
    }
}

#[test]
fn initialize_and_initialized_notification() {
    let store = store();
    let owner = caller(BadgeKind::Owner, Vec::new());
    let response = response(
        &store,
        &owner,
        &json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1" },
            },
        }),
    );
    assert_eq!(response["id"], json!(7));
    assert_eq!(response["result"]["protocolVersion"], json!("2024-11-05"));
    assert_eq!(
        response["result"]["serverInfo"]["name"],
        json!("sage-docket")
    );
    assert!(response["result"]["capabilities"]["tools"].is_object());

    let notification = handle_jsonrpc(
        &store,
        &owner,
        &json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
        }),
        1_800_000_000_000,
    );
    assert!(notification.is_none());
}

#[test]
fn tools_list_is_scoped_to_the_caller() {
    let store = store();
    let owner = caller(BadgeKind::Owner, Vec::new());
    let owner_response = response(
        &store,
        &owner,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/list",
            "params": {},
        }),
    );
    let tools = match owner_response["result"]["tools"].as_array() {
        Some(tools) => tools,
        None => panic!("expected tools array"),
    };
    assert_eq!(tools.len(), OP_SPECS.len());

    let reader = caller(BadgeKind::Member, vec![door("read")]);
    let response = response(
        &store,
        &reader,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {},
        }),
    );
    let tools = match response["result"]["tools"].as_array() {
        Some(tools) => tools,
        None => panic!("expected tools array"),
    };
    assert_eq!(tools.len(), 10);
}

#[test]
fn unknown_method_is_jsonrpc_error() {
    let store = store();
    let owner = caller(BadgeKind::Owner, Vec::new());
    let response = response(
        &store,
        &owner,
        &json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "resources/list",
            "params": {},
        }),
    );
    assert_eq!(response["error"]["code"], json!(-32601));
    assert_eq!(response["id"], json!(9));
}

#[test]
fn tools_call_without_a_name_is_structured_error() {
    let store = store();
    let owner = caller(BadgeKind::Owner, Vec::new());
    let response = response(
        &store,
        &owner,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "arguments": {} },
        }),
    );
    let result = &response["result"];
    assert_eq!(result["isError"], json!(true));
    assert_eq!(result["structuredContent"]["code"], json!("invalid_params"));
    assert!(result["content"][0]["text"].is_string());
    assert_eq!(
        result["content"][0]["text"],
        result["structuredContent"].to_string()
    );
}

#[test]
fn ping_returns_an_empty_result() {
    let store = store();
    let owner = caller(BadgeKind::Owner, Vec::new());
    let response = response(
        &store,
        &owner,
        &json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "ping",
            "params": {},
        }),
    );
    assert_eq!(response["result"], json!({}));
    assert_eq!(response["id"], json!(11));
}

#[test]
fn tools_for_caller_hides_project_create_from_project_and_channel_scopes() {
    let proj_admin = caller(
        BadgeKind::Member,
        vec![DocketDoorGrant {
            right: "administer".to_owned(),
            scope: DoorScope::Project {
                slug: "A".to_owned(),
            },
            max_live: None,
        }],
    );
    let proj_names = tool_names(&proj_admin);
    assert!(!proj_names.iter().any(|n| n == "project-create"));
    assert!(proj_names.iter().any(|n| n == "project-archive"));

    let chan_admin = caller(
        BadgeKind::Member,
        vec![DocketDoorGrant {
            right: "administer".to_owned(),
            scope: DoorScope::Channel {
                slug: "c".to_owned(),
            },
            max_live: None,
        }],
    );
    assert!(tool_names(&chan_admin).is_empty());

    let global_admin = caller(BadgeKind::Member, vec![door("administer")]);
    assert!(tool_names(&global_admin)
        .iter()
        .any(|n| n == "project-create"));
}

#[tokio::test]
async fn proxy_tools_call_rejects_traversal_before_http_dispatch() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = hits.clone();
    let app = axum::Router::new().fallback(move || {
        let hits = hits_clone.clone();
        async move {
            hits.fetch_add(1, Ordering::SeqCst);
            axum::http::StatusCode::OK
        }
    });
    let listener = match tokio::net::TcpListener::bind("127.0.0.1:0").await {
        Ok(l) => l,
        Err(e) => panic!("bind: {e}"),
    };
    let addr = match listener.local_addr() {
        Ok(a) => a,
        Err(e) => panic!("local_addr: {e}"),
    };
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let base = format!("http://{addr}");
    let badge_client = crate::badge_client::BadgeClient::new(base.clone());
    let docket_client = crate::client::DocketClient::new(base).with_session("tok");
    let req = json!({
        "jsonrpc": "2.0",
        "id": 99,
        "method": "tools/call",
        "params": { "name": "../../stream", "arguments": {} }
    });
    let resp = super::handle_proxy_request(&badge_client, &docket_client, "tok", &req).await;
    handle.abort();

    let resp = match resp {
        Some(r) => r,
        None => panic!("expected response"),
    };
    assert_eq!(resp["result"]["isError"], json!(true));
    assert_eq!(
        resp["result"]["structuredContent"]["code"],
        json!("not_found")
    );
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}
