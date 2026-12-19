use std::path::Path;

use clap::Parser;
use tempfile::TempDir;

use super::{parse_external, Cli, Command};

fn parse(args: &[&str]) -> Cli {
    match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(error) => panic!("cli parses: {error}"),
    }
}

fn temp_dir() -> TempDir {
    match TempDir::new() {
        Ok(dir) => dir,
        Err(error) => panic!("tempdir: {error}"),
    }
}

fn temp_path(dir: &TempDir, name: &str) -> String {
    dir.path().join(name).to_string_lossy().into_owned()
}

#[test]
fn parses_serve_command() {
    let dir = temp_dir();
    let db = temp_path(&dir, "docket.db");
    let cli = parse(&[
        "docket",
        "serve",
        "--bind",
        "127.0.0.1:4296",
        "--db",
        db.as_str(),
        "--stream-secret",
        "stream-secret",
    ]);
    assert_eq!(cli.url, "http://127.0.0.1:4296");
    assert_eq!(cli.badge_url, "http://127.0.0.1:4295");
    match cli.command {
        Command::Serve(args) => {
            assert_eq!(args.bind.to_string(), "127.0.0.1:4296");
            assert_eq!(args.db.as_deref(), Some(Path::new(db.as_str())));
            assert_eq!(args.stream_secret.as_deref(), Some("stream-secret"));
            assert!(args.stream_session_file.is_none());
        }
        other => panic!("expected serve, got {other:?}"),
    }
}

#[test]
fn parses_ops_command() {
    let cli = parse(&["docket", "ops"]);
    assert!(matches!(cli.command, Command::Ops));
}

#[test]
fn parses_op_command() {
    let dir = temp_dir();
    let session = temp_path(&dir, "session");
    let cli = parse(&[
        "docket",
        "--url",
        "http://127.0.0.1:5000",
        "op",
        "ticket-show",
        "--json",
        "{\"ticket\":\"DOC-1\"}",
        "--command-id",
        "cmd-1",
        "--session-file",
        session.as_str(),
    ]);
    assert_eq!(cli.url, "http://127.0.0.1:5000");
    match cli.command {
        Command::Op(args) => {
            assert_eq!(args.name, "ticket-show");
            assert_eq!(args.json, "{\"ticket\":\"DOC-1\"}");
            assert_eq!(args.command_id.as_deref(), Some("cmd-1"));
            assert_eq!(
                args.session_file.as_deref(),
                Some(Path::new(session.as_str()))
            );
        }
        other => panic!("expected op, got {other:?}"),
    }
}

#[test]
fn parses_mcp_command() {
    let dir = temp_dir();
    let session = temp_path(&dir, "session");
    let cli = parse(&[
        "docket",
        "--badge-url",
        "http://127.0.0.1:5001",
        "mcp",
        "--session-file",
        session.as_str(),
    ]);
    assert_eq!(cli.badge_url, "http://127.0.0.1:5001");
    match cli.command {
        Command::Mcp(args) => {
            assert_eq!(
                args.session_file.as_deref(),
                Some(Path::new(session.as_str()))
            );
        }
        other => panic!("expected mcp, got {other:?}"),
    }
}

#[test]
fn parses_external_operation_fallback() {
    let cli = parse(&[
        "docket",
        "ticket-show",
        "--json",
        "{\"ticket\":\"DOC-2\"}",
        "--command-id",
        "cmd-2",
    ]);
    match cli.command {
        Command::External(args) => {
            assert_eq!(args.first().map(String::as_str), Some("ticket-show"));
            let parsed = match parse_external(args) {
                Ok(parsed) => parsed,
                Err(error) => panic!("external args parse: {error}"),
            };
            assert_eq!(parsed.name, "ticket-show");
            assert_eq!(parsed.json, "{\"ticket\":\"DOC-2\"}");
            assert_eq!(parsed.command_id.as_deref(), Some("cmd-2"));
            assert!(parsed.session_file.is_none());
        }
        other => panic!("expected external fallback, got {other:?}"),
    }
}

#[test]
fn external_fallback_accepts_equals_flags() {
    let dir = temp_dir();
    let session = temp_path(&dir, "session");
    let parsed = match parse_external(vec![
        "ticket-show".to_owned(),
        "--json={\"ticket\":\"DOC-3\"}".to_owned(),
        format!("--session-file={session}"),
        "--command-id=cmd-3".to_owned(),
    ]) {
        Ok(parsed) => parsed,
        Err(error) => panic!("external args parse: {error}"),
    };
    assert_eq!(parsed.name, "ticket-show");
    assert_eq!(parsed.json, "{\"ticket\":\"DOC-3\"}");
    assert_eq!(parsed.command_id.as_deref(), Some("cmd-3"));
    assert_eq!(
        parsed.session_file.as_deref(),
        Some(Path::new(session.as_str()))
    );
}

#[test]
fn external_fallback_rejects_unknown_arguments() {
    let result = parse_external(vec!["ticket-show".to_owned(), "--bogus".to_owned()]);
    assert!(result.is_err());
}
