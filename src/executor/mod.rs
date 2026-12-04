mod environment;
mod launch;
mod session;

use crate::config::Config;
use anyhow::Result;
use std::path::Path;
use tokio::process::Command;

pub use session::Session;

pub fn command(config: &Config, workspace: &Path) -> Result<Command> {
    environment::validate(config)?;
    let mut command = launch::command(&config.executor, workspace)?;
    environment::apply(&mut command, config)?;
    Ok(command)
}
