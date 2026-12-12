use crate::bindings::Control;
use anyhow::{Context, Result, ensure};
use std::{num::NonZeroU64, process::Stdio};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
};

/// Owns one executor connection from READY to the final exit status.
pub struct Session {
    tracked: bool,
    statement_timeout_ms: Option<NonZeroU64>,
    child: Child,
    requests: ChildStdin,
    responses: BufReader<ChildStdout>,
}

impl Session {
    pub async fn start(
        command: &mut Command,
        statement_timeout_ms: Option<NonZeroU64>,
    ) -> Result<Self> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("start executor")?;
        let requests = child.stdin.take().expect("piped executor stdin");
        let responses = BufReader::new(child.stdout.take().expect("piped executor stdout"));
        let mut session = Self {
            tracked: false,
            statement_timeout_ms,
            child,
            requests,
            responses,
        };
        let ready = session.reply().await?;
        let identity = ready
            .strip_prefix("READY ")
            .filter(|name| !name.trim().is_empty())
            .context("invalid driver readiness response")?;
        log::info!("loaded driver: {identity}");
        Ok(session)
    }

    async fn reply(&mut self) -> Result<String> {
        let mut line = String::new();
        self.responses.read_line(&mut line).await?;
        ensure!(
            !line.is_empty(),
            "executor exited before acknowledgement (see stderr)"
        );
        ensure!(line.ends_with('\n'), "truncated executor response");
        line.pop();
        if line.ends_with('\r') {
            line.pop();
        }
        Ok(line)
    }

    pub fn prefix(&mut self, control: Control, auto_commit: Option<bool>) -> &'static str {
        self.tracked |= auto_commit.is_some();
        // A completion or savepoint may itself be logged with trx_id=0.
        // Never enable auto-commit before executing it on the existing session.
        match control {
            Control::Commit if self.tracked => "C:",
            Control::Rollback if self.tracked => "R:",
            Control::Savepoint if auto_commit == Some(false) => "M:",
            Control::Statement => match auto_commit {
                Some(true) => "A:",
                Some(false) => "M:",
                None => "",
            },
            _ => "",
        }
    }

    pub async fn execute(&mut self, prefix: &str, frame: &str) -> Result<()> {
        super::bounded(
            self.statement_timeout_ms,
            "statement",
            self.exchange(prefix, frame),
        )
        .await
    }

    async fn exchange(&mut self, prefix: &str, frame: &str) -> Result<()> {
        self.requests.write_all(prefix.as_bytes()).await?;
        self.requests.write_all(frame.as_bytes()).await?;
        self.requests.write_all(b"\n").await?;
        self.requests.flush().await?;
        ensure!(
            self.reply().await? == "OK",
            "invalid executor acknowledgement"
        );
        Ok(())
    }

    pub async fn finish(mut self) -> Result<()> {
        drop(self.requests);
        ensure!(
            self.responses.fill_buf().await?.is_empty(),
            "unexpected executor output after last acknowledgement"
        );
        let status = self.child.wait().await?;
        ensure!(status.success(), "executor exited with {status}");
        Ok(())
    }
}
