use crate::{
    bindings::Execution,
    config::{Config, SessionMode},
    executor::{self, Session},
    report::{Dispatch, Journal},
    source::{DuckDbRows, Location, SourceSession},
};
use anyhow::{Context, Result};
use serde_json::json;
use std::{
    collections::{HashMap, hash_map::Entry},
    future::Future,
    num::NonZeroU64,
    path::Path,
    time::{Duration, Instant},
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

pub async fn run(config: Config, report: Option<&Path>) -> Result<(u64, u64)> {
    let mut journal = Journal::create(report)?;
    journal.event(|| json!({"status":"started"}))?;
    let result = tokio::select! {
        result = replay(&config, &mut journal) => result,
        signal = tokio::signal::ctrl_c() => {
            signal.context("listen for interrupt")?;
            Err(anyhow::anyhow!("interrupted; any dispatched execution without acknowledgement has unknown outcome"))
        }
    };
    match &result {
        Ok((records, executions)) => journal
            .event(|| json!({"status":"completed","records":records,"executions":executions}))?,
        Err(error) => {
            journal.event(|| json!({"status":"incomplete","error":format!("{error:#}")}))?
        }
    }
    result
}

struct Sessions {
    command: Command,
    open: HashMap<SourceSession, Session>,
    timeout: Option<NonZeroU64>,
    mode: SessionMode,
}

impl Sessions {
    async fn get(&mut self, source: &SourceSession) -> Result<&mut Session> {
        let key = match self.mode {
            SessionMode::Single => SourceSession::default(),
            SessionMode::Source => source.clone(),
        };
        Ok(match self.open.entry(key) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let session = bounded(
                    self.timeout,
                    "executor startup",
                    Session::start(&mut self.command),
                )
                .await?;
                entry.insert(session)
            }
        })
    }

    async fn finish(self) -> Result<()> {
        for session in self.open.into_values() {
            bounded(self.timeout, "executor finalization", session.finish()).await?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Progress {
    records: u64,
    executions: u64,
}

impl Progress {
    async fn dispatch(
        &mut self,
        config: &Config,
        session: &mut Session,
        journal: &mut Journal,
        location: &Location,
        execution: Execution,
    ) -> Result<()> {
        let record = self.records + 1;
        let groups = execution.count();
        let prefix = session.prefix(execution.control(), location.auto_commit());
        for (i, frame) in execution.frames(config.executor.interface).enumerate() {
            let group = i + 1;
            let dispatch = Dispatch {
                location,
                record,
                group,
                groups,
                started: Instant::now(),
            };
            dispatch.log(journal, "dispatching")?;
            if let Err(error) = bounded(
                config.replay.statement_timeout_ms,
                "statement",
                session.execute(prefix, &frame),
            )
            .await
            {
                dispatch.log(journal, "unknown")?;
                return Err(error).with_context(|| format!(
                    "incomplete at row {record}, {} acknowledged records, group {group}/{groups}, {} acknowledged executions; outcome unknown at {}",
                    self.records, self.executions, json!(location)));
            }
            self.executions += 1;
            dispatch.log(journal, "acknowledged")?;
        }
        self.records = record;
        Ok(())
    }
}

async fn replay(config: &Config, journal: &mut Journal) -> Result<(u64, u64)> {
    let workspace = tempfile::tempdir()?;
    let mut sessions = Sessions {
        command: executor::command(config, workspace.path())?,
        open: HashMap::new(),
        timeout: config.replay.connect_timeout_ms,
        mode: config.replay.session_mode,
    };
    log::debug!(
        "starting replay with {:?} executor",
        config.executor.interface
    );
    let mut rows = DuckDbRows::open(config)?;
    let mut progress = Progress::default();
    while let Some(row) = rows.next().await.with_context(|| {
        format!(
            "input stopped after {} acknowledged records",
            progress.records
        )
    })? {
        let (location, execution) = row.require(progress.records, "acknowledged")?;
        let session = sessions
            .get(&location.session)
            .await
            .with_context(|| format!("opening session at {}", json!(location)))?;
        progress
            .dispatch(config, session, journal, &location, execution)
            .await?;
    }
    // An empty input still validates the configured driver and target.
    if progress.records == 0 {
        sessions.get(&SourceSession::default()).await?;
    }
    sessions.finish().await.with_context(|| {
        format!(
            "executor finalization failed after {} records",
            progress.records
        )
    })?;
    Ok((progress.records, progress.executions))
}
