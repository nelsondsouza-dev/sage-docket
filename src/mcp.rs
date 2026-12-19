//! Stdio MCP server (JSON-RPC 2.0, line-delimited).
//!
//! Tool availability is derived directly from [`crate::ops::OP_SPECS`] and the
//! caller's live doors, so the advertised MCP surface can never drift from the
//! HTTP/CLI operation table or from a revoked door. Authorization is still
//! enforced by [`crate::ops::dispatch`] on every call.
//!
//! Two transports share this module:
//! * [`handle_jsonrpc`] is the pure, synchronous handler used when the caller
//!   has direct access to a [`DocketStore`] (for example an embedded MCP host).
//! * [`run_stdio_mcp`] is the stdio front-end which re-checks the badge office
//!   on every `tools/list` and forwards `tools/call` through [`DocketClient`]
//!   so the HTTP server remains the single writer and door enforcer.

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::badge_client::BadgeClient;
use crate::client::DocketClient;
use crate::error::DocketError;
use crate::ops;
use crate::store::DocketStore;
use crate::types::Caller;

const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";

/// Build the MCP `tools/list` entries available to `caller`.
///
/// Only operations whose right the caller actually holds are advertised. The
/// list intentionally omits operations for every other door so a live door
/// revocation (or a narrow field-level grant) removes tools immediately.
pub fn tools_for_caller(caller: &Caller) -> Vec<Value> {
    ops::OP_SPECS
        .iter()
        .filter(|spec| {
            if spec.name == "project-create" {
                caller.has_global_right(spec.right)
            } else {
                caller.has_right(spec.right)
            }
        })
        .map(|spec| {
            json!({
                "name": spec.name,
                "description": spec.summary,
                "inputSchema": {
                    "type": "object",
                    "additionalProperties": true,
                },
            })
        })
        .collect()
}

/// Handle one JSON-RPC 2.0 request against a local store.
///
/// Returns `None` for notifications (which receive no response), notably
/// `notifications/initialized`.
pub fn handle_jsonrpc(
    store: &DocketStore,
    caller: &Caller,
    request: &Value,
    now: i64,
) -> Option<Value> {
    let object = request.as_object()?;
    let method = object.get("method").and_then(Value::as_str).unwrap_or("");
    if method.is_empty() {
        let id = object.get("id").cloned().unwrap_or(Value::Null);
        return Some(json_rpc_error(
            &id,
            -32600,
            "invalid request: missing method",
        ));
    }
    if method.starts_with("notifications/") {
        return None;
    }
    let id = object.get("id").cloned().unwrap_or(Value::Null);
    let params = object.get("params").cloned().unwrap_or_else(|| json!({}));
    let response = match method {
        "initialize" => Some(json_rpc_result(&id, &initialize_result(&params))),
        "ping" => Some(json_rpc_result(&id, &json!({}))),
        "tools/list" => Some(json_rpc_result(&id, &tools_list_result(caller))),
        "tools/call" => Some(json_rpc_result(
            &id,
            &match parse_tool_call(&params, request) {
                Some((name, arguments, command_id)) => {
                    let result =
                        ops::dispatch(store, caller, &name, &arguments, command_id.as_deref(), now);
                    match result {
                        Ok(value) => tool_success(&value),
                        Err(error) => tool_error(&error),
                    }
                }
                None => invalid_tool_call("tools/call requires a tool name"),
            },
        )),
        _ => {
            return Some(json_rpc_error(
                &id,
                -32601,
                &format!("method not found: {method}"),
            ));
        }
    };
    response
}

fn initialize_result(params: &Value) -> Value {
    let protocol_version = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .filter(|version| !version.is_empty())
        .unwrap_or(DEFAULT_PROTOCOL_VERSION);
    json!({
        "protocolVersion": protocol_version,
        "capabilities": {
            "tools": { "listChanged": false },
        },
        "serverInfo": {
            "name": "sage-docket",
            "version": env!("CARGO_PKG_VERSION"),
        },
    })
}

fn tools_list_result(caller: &Caller) -> Value {
    json!({ "tools": tools_for_caller(caller) })
}

fn parse_tool_call(params: &Value, request: &Value) -> Option<(String, Value, Option<String>)> {
    let name = params
        .get("name")
        .or_else(|| params.get("tool"))
        .or_else(|| request.get("name"))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())?
        .to_owned();
    let mut arguments = params
        .get("arguments")
        .or_else(|| params.get("input"))
        .or_else(|| params.get("args"))
        .or_else(|| params.get("payload"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let mut command_id = params
        .get("command_id")
        .or_else(|| params.get("commandId"))
        .or_else(|| params.get("idempotency_key"))
        .or_else(|| params.get("idempotencyKey"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    // Some MCP clients embed the idempotency key inside the arguments object;
    // lift it out so it reaches dispatch as the dedicated parameter instead of
    // leaking into the operation payload.
    if let Some(object) = arguments.as_object_mut() {
        for key in [
            "command_id",
            "commandId",
            "idempotency_key",
            "idempotencyKey",
        ] {
            if let Some(Value::String(value)) = object.remove(key) {
                if command_id.is_none() {
                    command_id = Some(value);
                }
                break;
            }
        }
    }
    Some((name, arguments, command_id))
}

fn tool_success(result: &Value) -> Value {
    let text = result.to_string();
    json!({
        "content": [{
            "type": "text",
            "text": text,
        }],
        "structuredContent": result,
        "isError": false,
    })
}

fn tool_error(error: &DocketError) -> Value {
    let refusal = json!({
        "code": error.code(),
        "cause": error.to_string(),
        "fix": "resolve the reported error and retry",
    });
    let text = refusal.to_string();
    json!({
        "content": [{
            "type": "text",
            "text": text,
        }],
        "structuredContent": refusal,
        "isError": true,
    })
}

fn invalid_tool_call(cause: &str) -> Value {
    let refusal = json!({
        "code": "invalid_params",
        "cause": cause,
        "fix": "supply params.name with an operation name from tools/list",
    });
    let text = refusal.to_string();
    json!({
        "content": [{
            "type": "text",
            "text": text,
        }],
        "structuredContent": refusal,
        "isError": true,
    })
}

fn json_rpc_result(id: &Value, result: &Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn json_rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
}

/// Serve MCP over stdin/stdout while proxying operations over HTTP.
///
/// The badge office is consulted for `tools/list` so revoked doors disappear
/// immediately, and again before each `tools/call`, failing closed when the
/// badge office is unreachable. The actual operation is forwarded through
/// [`DocketClient`] using the caller's session bearer secret.
pub async fn run_stdio_mcp(
    badge_client: BadgeClient,
    docket_url: String,
    bearer_secret: String,
) -> anyhow::Result<()> {
    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut lines = BufReader::new(stdin).lines();
    let docket_client = DocketClient::new(docket_url).with_session(bearer_secret.clone());

    while let Some(line) = lines.next_line().await? {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Value>(line) {
            Ok(request) => {
                handle_proxy_request(&badge_client, &docket_client, &bearer_secret, &request).await
            }
            Err(_) => Some(json_rpc_error(
                &Value::Null,
                -32700,
                "parse error: invalid JSON",
            )),
        };
        if let Some(response) = response {
            write_response(&mut stdout, &response).await?;
        }
    }
    Ok(())
}

async fn handle_proxy_request(
    badge_client: &BadgeClient,
    docket_client: &DocketClient,
    bearer_secret: &str,
    request: &Value,
) -> Option<Value> {
    let object = request.as_object()?;
    let method = object.get("method").and_then(Value::as_str).unwrap_or("");
    if method.is_empty() {
        let id = object.get("id").cloned().unwrap_or(Value::Null);
        return Some(json_rpc_error(
            &id,
            -32600,
            "invalid request: missing method",
        ));
    }
    if method.starts_with("notifications/") {
        return None;
    }
    let id = object.get("id").cloned().unwrap_or(Value::Null);
    let params = object.get("params").cloned().unwrap_or_else(|| json!({}));
    match method {
        "initialize" => Some(json_rpc_result(&id, &initialize_result(&params))),
        "ping" => Some(json_rpc_result(&id, &json!({}))),
        "tools/list" => Some(match badge_client.check(bearer_secret).await {
            Ok(caller) => json_rpc_result(&id, &tools_list_result(&caller)),
            Err(error) => json_rpc_error(&id, -32000, &format!("badge check failed: {error}")),
        }),
        "tools/call" => {
            let tool_result = match parse_tool_call(&params, request) {
                None => invalid_tool_call("tools/call requires a tool name"),
                Some((name, arguments, command_id)) => {
                    if ops::find_op(&name).is_none() {
                        tool_error(&DocketError::NotFound(format!("unknown operation: {name}")))
                    } else {
                        match badge_client.check(bearer_secret).await {
                            Err(error) => tool_error(&error),
                            Ok(_caller) => {
                                match docket_client
                                    .op(&name, arguments, command_id.as_deref())
                                    .await
                                {
                                    Ok(value) => tool_success(&value),
                                    Err(error) => tool_error(&error),
                                }
                            }
                        }
                    }
                }
            };
            Some(json_rpc_result(&id, &tool_result))
        }
        _ => Some(json_rpc_error(
            &id,
            -32601,
            &format!("method not found: {method}"),
        )),
    }
}

async fn write_response(
    stdout: &mut (impl tokio::io::AsyncWrite + Unpin),
    response: &Value,
) -> anyhow::Result<()> {
    let rendered = serde_json::to_string(response)?;
    stdout.write_all(rendered.as_bytes()).await?;
    stdout.write_all(b"\n").await?;
    stdout.flush().await?;
    Ok(())
}

#[cfg(test)]
#[path = "mcp_tests.rs"]
mod tests;
