use crate::config::{Executor, Interface};
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path};
use tokio::process::Command;

impl Executor {
    fn runtime(&self, default: &str) -> Command {
        Command::new(self.runtime.as_deref().unwrap_or(Path::new(default)))
    }
    fn runner(&self) -> Result<&Path> {
        self.runner_path
            .as_deref()
            .context("executor.runner_path is required")
    }
    fn driver(&self) -> Result<&Path> {
        self.driver_path
            .as_deref()
            .context("executor.driver_path is required")
    }
}

/// Build argv only. Driver credentials are supplied separately through the environment.
pub fn command(executor: &Executor, workspace: &Path) -> Result<Command> {
    let command = match executor.interface {
        Interface::Python => {
            let mut cmd = executor.runtime(if cfg!(windows) { "python" } else { "python3" });
            cmd.args(["-u", "-c", include_str!("../../executors/python/worker.py")]);
            cmd
        }
        Interface::Nodejs => {
            executor.driver()?;
            let mut cmd = executor.runtime("node");
            cmd.args([
                "--input-type=module",
                "-e",
                include_str!("../../executors/nodejs/worker.mjs"),
            ]);
            cmd
        }
        Interface::Jdbc => {
            let driver = executor.driver()?;
            let source = workspace.join("PlaybackJdbc.java");
            fs::write(
                &source,
                include_str!("../../executors/jdbc/PlaybackJdbc.java"),
            )?;
            let mut cmd = executor.runtime("java");
            cmd.arg("--class-path").arg(driver).arg(source);
            cmd
        }
        Interface::Csharp => {
            executor.driver()?;
            ensure!(
                executor.provider_type.is_some(),
                "executor.provider_type required"
            );
            let mut cmd = executor.runtime("dotnet");
            cmd.arg(executor.runner()?);
            cmd
        }
        Interface::Dpi | Interface::Go => {
            executor.driver()?;
            Command::new(executor.runner()?)
        }
        Interface::Odbc => Command::new(executor.runner()?),
    };
    Ok(command)
}
