mod bindings;
mod check;
mod cli;
mod config;
mod executor;
mod record;
mod replay;
mod report;
mod source;

use std::process::ExitCode;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match cli::run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log::debug!("command failed: {error:#}");
            eprintln!("playback: {error:#}");
            ExitCode::FAILURE
        }
    }
}
