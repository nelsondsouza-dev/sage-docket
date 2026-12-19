//! `docket` command-line interface (ADR-0053).
//!
//! The CLI is a thin transport adapter over the same operation table used by
//! HTTP and MCP. `docket op <name>` (and the external-subcommand fallback
//! `docket <name>`) call [`crate::client::DocketClient`]; `docket serve` owns
//! a local store and `docket mcp` runs the stdio MCP front-end.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use clap::{Args, Parser, Subcommand};
use serde_json::Value;

use crate::badge_client::BadgeClient;
use crate::client::DocketClient;
use crate::mcp;
use crate::ops::OP_SPECS;
use crate::server::{self, ClockFn, ServerConfig};
use crate::store::DocketStore;

const DEFAULT_DOCKET_URL: &str = "http://127.0.0.1:4296";
const DEFAULT_BADGE_URL: &str = "http://127.0.0.1:4295";

#[derive(Debug, Parser)]
#[command(
    name = "docket",
    about = "Sage Docket work tracker CLI (ADR-0053)",
    version,
    subcommand_required = true
)]
pub struct Cli {
    /// Base URL of the docket HTTP server.
    #[arg(
        long,
        global = true,
        env = "SAGE_DOCKET_URL",
        default_value = DEFAULT_DOCKET_URL
    )]
    pub url: String,
    /// Base URL of the badge office.
    #[arg(
        long,
        global = true,
        env = "SAGE_BADGE_URL",
        default_value = DEFAULT_BADGE_URL
    )]
    pub badge_url: String,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run the HTTP docket server until Ctrl-C.
    Serve(ServeArgs),
    /// List the canonical operation table.
    Ops,
    /// Invoke one operation over HTTP.
    Op(OpArgs),
    /// Run the stdio MCP server.
    Mcp(McpArgs),
    /// `docket <op-name>` is treated as `docket op <op-name>`.
    #[command(external_subcommand)]
    External(Vec<String>),
}

#[derive(Debug, Args)]
pub struct ServeArgs {
    #[arg(long, default_value = "127.0.0.1:4296")]
    pub bind: std::net::SocketAddr,
    #[arg(long, env = "SAGE_DOCKET_DB")]
    pub db: Option<PathBuf>,
    /// Read the badge stream bearer secret from this session file.
    #[arg(long)]
    pub stream_session_file: Option<PathBuf>,
    /// Badge stream bearer secret (prefer `--stream-session-file`).
    #[arg(long, env = "SAGE_DOCKET_STREAM_SECRET")]
    pub stream_secret: Option<String>,
}

#[derive(Debug, Args)]
pub struct OpArgs {
    /// Operation name from `docket ops`.
    pub name: String,
    #[arg(long, default_value = "{}")]
    pub json: String,
    #[arg(long)]
    pub command_id: Option<String>,
    #[arg(long, env = "SAGE_DOCKET_SESSION_FILE")]
    pub session_file: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct McpArgs {
    #[arg(long, env = "SAGE_DOCKET_SESSION_FILE")]
    pub session_file: Option<PathBuf>,
}

pub async fn run() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Serve(args) => serve(cli.badge_url, args).await,
        Command::Ops => {
            list_ops();
            Ok(())
        }
        Command::Op(args) => run_op(&cli.url, args).await,
        Command::Mcp(args) => run_mcp(&cli.badge_url, &cli.url, args).await,
        Command::External(args) => {
            let args = parse_external(args)?;
            run_op(&cli.url, args).await
        }
    }
}

async fn serve(badge_url: String, args: ServeArgs) -> Result<()> {
    let db_path = resolve_db_path(args.db);
    if let Some(parent) = db_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).with_context(|| {
                format!("create docket database directory {}", parent.display())
            })?;
        }
    }
    let store = Arc::new(DocketStore::open(&db_path)?);
    let stream_secret = resolve_stream_secret(args.stream_secret, args.stream_session_file)?;
    let clock: ClockFn = Arc::new(|| chrono::Utc::now().timestamp_millis());
    let config = ServerConfig {
        bind_addr: args.bind,
        badge_client: BadgeClient::new(badge_url),
        stream_secret,
        clock,
    };
    let mut running = server::spawn_server(store, config).await?;
    println!("docket server listening on http://{}", running.addr);
    tokio::signal::ctrl_c().await?;
    running.shutdown().await;
    Ok(())
}

fn list_ops() {
    for spec in OP_SPECS {
        println!("{:<22} {:<12} {}", spec.name, spec.right, spec.summary);
    }
}

async fn run_op(url: &str, args: OpArgs) -> Result<()> {
    let payload: Value = serde_json::from_str(&args.json).context("parse --json payload")?;
    let mut client = DocketClient::new(url.to_string());
    if let Some(path) = resolve_session_file(args.session_file) {
        client = client.with_session(read_session_secret(&path)?);
    }
    let value = client
        .op(&args.name, payload, args.command_id.as_deref())
        .await?;
    print_value(&value)
}

async fn run_mcp(badge_url: &str, docket_url: &str, args: McpArgs) -> Result<()> {
    let path = resolve_session_file(args.session_file)
        .ok_or_else(|| anyhow!("mcp requires --session-file (or SAGE_DOCKET_SESSION_FILE)"))?;
    let bearer_secret = read_session_secret(&path)?;
    mcp::run_stdio_mcp(
        BadgeClient::new(badge_url.to_string()),
        docket_url.to_string(),
        bearer_secret,
    )
    .await
}

fn parse_external(args: Vec<String>) -> Result<OpArgs> {
    let mut iter = args.into_iter();
    let name = iter
        .next()
        .ok_or_else(|| anyhow!("missing operation name after 'docket'"))?;
    let mut json_payload = "{}".to_string();
    let mut command_id = None;
    let mut session_file = None;
    while let Some(arg) = iter.next() {
        if let Some(value) = arg.strip_prefix("--json=") {
            json_payload = value.to_string();
        } else if let Some(value) = arg.strip_prefix("--command-id=") {
            command_id = Some(value.to_string());
        } else if let Some(value) = arg.strip_prefix("--session-file=") {
            session_file = Some(PathBuf::from(value));
        } else {
            match arg.as_str() {
                "--json" => {
                    json_payload = iter
                        .next()
                        .ok_or_else(|| anyhow!("--json requires a payload"))?;
                }
                "--command-id" => {
                    command_id = Some(
                        iter.next()
                            .ok_or_else(|| anyhow!("--command-id requires a value"))?,
                    );
                }
                "--session-file" => {
                    session_file = Some(PathBuf::from(
                        iter.next()
                            .ok_or_else(|| anyhow!("--session-file requires a path"))?,
                    ));
                }
                other => bail!("unknown argument '{other}' for operation '{name}'"),
            }
        }
    }
    Ok(OpArgs {
        name,
        json: json_payload,
        command_id,
        session_file,
    })
}

fn print_value(value: &Value) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn read_session_secret(path: &Path) -> Result<String> {
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("read session file {}", path.display()))?;
    let credential = raw.trim();
    if credential.is_empty() {
        bail!("session file {} is empty", path.display());
    }
    Ok(credential.to_owned())
}

fn resolve_stream_secret(
    stream_secret: Option<String>,
    stream_session_file: Option<PathBuf>,
) -> Result<Option<String>> {
    if let Some(secret) = stream_secret {
        let secret = secret.trim();
        if !secret.is_empty() {
            return Ok(Some(secret.to_owned()));
        }
    }
    match stream_session_file {
        Some(path) => Ok(Some(read_session_secret(&path)?)),
        None => Ok(None),
    }
}

fn resolve_session_file(explicit: Option<PathBuf>) -> Option<PathBuf> {
    explicit.or_else(|| env_path("SAGE_BADGE_SESSION_FILE"))
}

fn env_path(key: &str) -> Option<PathBuf> {
    match std::env::var_os(key) {
        Some(value) if !value.is_empty() => Some(PathBuf::from(value)),
        _ => None,
    }
}

fn resolve_db_path(db: Option<PathBuf>) -> PathBuf {
    match db {
        Some(path) if !path.as_os_str().is_empty() => path,
        _ => default_db_path(),
    }
}

fn default_db_path() -> PathBuf {
    if let Some(path) = std::env::var_os("SAGE_DOCKET_DB") {
        if !path.is_empty() {
            return PathBuf::from(path);
        }
    }
    match dirs::home_dir() {
        Some(home) => home.join(".sage").join("docket").join("docket.db"),
        None => PathBuf::from(".sage/docket/docket.db"),
    }
}

#[cfg(test)]
#[path = "cli_tests.rs"]
mod tests;
