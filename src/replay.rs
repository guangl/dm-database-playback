//! Ordered replay. Advance execution counts only on OK and records only after
//! every group in the batch has been acknowledged.
use crate::{
    config::Config,
    executor::Sessions,
    record::SourceSession,
    report::{Counts, Report},
    source::Input,
};
use anyhow::{Context, Result};
use serde_json::json;
use std::path::Path;

pub async fn run(config: &Config, path: Option<&Path>) -> Result<Counts> {
    let mut report = Report::create(path, "replay")?;
    report.started()?;
    let result = tokio::select! {
        result = replay(config, &mut report) => result,
        result = interrupt() => result,
    };
    report.finished(&result)?;
    result
}

async fn interrupt() -> Result<Counts> {
    tokio::signal::ctrl_c()
        .await
        .context("listen for interrupt")?;
    anyhow::bail!(
        "interrupted; any dispatched execution without acknowledgement has unknown outcome"
    )
}

async fn replay(config: &Config, report: &mut Report) -> Result<Counts> {
    let mut sessions = Sessions::prepare(config)?;
    let interface = config.executor.interface;
    log::debug!("starting replay with {interface:?} executor");
    let mut input = Input::open(&config.source, config.replay.session_mode)?;
    let mut counts = Counts::default();
    while let Some(row) = input.next().await.with_context(|| {
        format!(
            "reading input after {} acknowledged records",
            counts.records
        )
    })? {
        let (location, execution) = row.require(counts.records, "acknowledged")?;
        let session = sessions
            .get(&location.key.session)
            .await
            .with_context(|| format!("opening session at {}", json!(location)))?;
        let prefix = session.mode_prefix(&execution, location.key.auto_commit());
        let record = counts.records + 1;
        let groups = execution.group_count();
        for (index, frame) in execution.frames(interface).enumerate() {
            let group = index + 1;
            let event = report.dispatch(&location, record, group, groups)?;
            if let Err(error) = session.execute(prefix, &frame).await {
                event.unknown()?;
                return Err(error).with_context(|| format!(
                    "incomplete at row {record}, {} acknowledged records, group {group}/{groups}, {} acknowledged executions; outcome unknown at {}",
                    counts.records, counts.executions, json!(location)
                ));
            }
            counts.executions += 1;
            event.acknowledged()?;
        }
        counts.records = record;
    }
    // An empty input still verifies that the selected driver can connect.
    if counts.records == 0 {
        sessions.get(&SourceSession::default()).await?;
    }
    sessions.finish().await.with_context(|| {
        format!(
            "executor finalization failed after {} records",
            counts.records
        )
    })?;
    Ok(counts)
}
