#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used)]

use std::process::ExitCode;

use sage_docket::error::DocketError;

/// Exit codes: `0` success, `1` actionable domain/door/validation error,
/// `2` CLI usage or transport error.
#[tokio::main]
async fn main() -> ExitCode {
    match sage_docket::cli::run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => report_error(&error),
    }
}

fn report_error(error: &anyhow::Error) -> ExitCode {
    match error.downcast_ref::<DocketError>() {
        Some(docket_error) => {
            eprintln!("docket: {docket_error}");
            match docket_error {
                DocketError::BadgeUnavailable(_) | DocketError::Io(_) => ExitCode::from(2),
                _ => ExitCode::from(1),
            }
        }
        None => {
            eprintln!("docket: {error:#}");
            ExitCode::from(2)
        }
    }
}
