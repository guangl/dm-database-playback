use anyhow::{Context, Result, ensure};
use std::process::Stdio;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout, Command},
};

/// Owns one executor connection from READY to the final exit status.
pub struct Session {
    pub inferred_transaction_mode: bool,
    child: Child,
    requests: ChildStdin,
    responses: Lines<BufReader<ChildStdout>>,
}

impl Session {
    pub async fn start(command: &mut Command) -> Result<Self> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("start executor")?;
        let requests = child.stdin.take().expect("piped executor stdin");
        let responses = BufReader::new(child.stdout.take().expect("piped executor stdout")).lines();
        let mut session = Self {
            inferred_transaction_mode: false,
            child,
            requests,
            responses,
        };
        let ready = session.reply().await?;
        let identity = ready
            .strip_prefix("READY ")
            .filter(|name| !name.is_empty())
            .context("invalid driver readiness response")?;
        log::info!("loaded driver: {identity}");
        Ok(session)
    }

    async fn reply(&mut self) -> Result<String> {
        self.responses
            .next_line()
            .await?
            .context("executor exited before acknowledgement (see stderr)")
    }

    pub async fn execute(&mut self, prefix: &str, frame: &str) -> Result<()> {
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
        let status = self.child.wait().await?;
        ensure!(status.success(), "executor exited with {status}");
        Ok(())
    }
}
