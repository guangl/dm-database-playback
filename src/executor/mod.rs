//! Prepare one command per run and keep a connection for each logical session.
mod environment;
mod launch;
mod session;

use crate::{
    config::{Config, Replay, SessionMode},
    record::SourceSession,
};
use anyhow::{Context, Result};
use session::Session;
use std::{
    collections::{HashMap, hash_map::Entry},
    future::Future,
    num::NonZeroU64,
    time::Duration,
};
use tokio::process::Command;

async fn bounded<T>(
    limit: Option<NonZeroU64>,
    operation: &str,
    work: impl Future<Output = Result<T>>,
) -> Result<T> {
    match limit {
        Some(ms) => tokio::time::timeout(Duration::from_millis(ms.get()), work)
            .await
            .with_context(|| format!("{operation} timed out after {ms} ms"))?,
        None => work.await,
    }
}

pub struct Sessions<'a> {
    settings: &'a Replay,
    command: Command,
    connections: HashMap<SourceSession, Session>,
    // Keep the embedded Java source alive until every JVM has exited.
    _workspace: tempfile::TempDir,
}

impl<'a> Sessions<'a> {
    pub fn prepare(config: &'a Config) -> Result<Self> {
        environment::validate(config)?;
        let workspace = tempfile::tempdir()?;
        let mut command = launch::command(&config.executor, workspace.path())?;
        environment::apply(&mut command, config)?;
        Ok(Self {
            settings: &config.replay,
            command,
            connections: HashMap::new(),
            _workspace: workspace,
        })
    }

    pub async fn get(&mut self, source: &SourceSession) -> Result<&mut Session> {
        let key = match self.settings.session_mode {
            SessionMode::Single => SourceSession::default(),
            SessionMode::Source => source.clone(),
        };
        match self.connections.entry(key) {
            Entry::Occupied(entry) => Ok(entry.into_mut()),
            Entry::Vacant(entry) => {
                let session = bounded(
                    self.settings.connect_timeout_ms,
                    "executor startup",
                    Session::start(&mut self.command, self.settings.statement_timeout_ms),
                )
                .await?;
                Ok(entry.insert(session))
            }
        }
    }

    pub async fn finish(self) -> Result<()> {
        for session in self.connections.into_values() {
            bounded(
                self.settings.connect_timeout_ms,
                "executor finalization",
                session.finish(),
            )
            .await?;
        }
        Ok(())
    }
}
