use crate::{
    config::{Config, SessionMode},
    executor::{self, Session},
    source::{DuckDbRows, SourceSession},
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    future::Future,
    io::Write,
    num::NonZeroU64,
    path::Path,
    time::{Duration, Instant},
};

fn rows(config: &Config, check: bool) -> Result<DuckDbRows> {
    DuckDbRows::open(
        &config.source,
        config.executor.interface,
        check,
        config.replay.session_mode == SessionMode::Source,
    )
}

pub async fn check(config: &Config, report: Option<&Path>) -> Result<()> {
    let mut rows = rows(config, true)?;
    let mut sessions = HashSet::new();
    let (mut automatic, mut manual, mut unspecified) = (0_u64, 0_u64, 0_u64);
    let (mut records, mut executions, mut unidentified) = (0, 0, 0);
    let mut journal = Journal(
        report
            .map(File::create_new)
            .transpose()
            .context("create new check report")?,
    );
    let mut errors = 0_u64;
    loop {
        let mut report_error = |location: &crate::source::Location, error: anyhow::Error| {
            if report.is_none() {
                return Err(error);
            }
            errors += 1;
            let slots = error
                .downcast_ref::<crate::bindings::OmittedValues>()
                .map(|e| &e.0);
            let groups = error
                .downcast_ref::<crate::bindings::UnavailableGroups>()
                .map(|e| &e.0);
            journal.event(|| {
                json!({
                    "status": "input_error",
                    "location": location,
                    "reason": error.root_cause().to_string(),
                    "omitted_lobs": slots,
                    "unavailable_groups": groups,
                })
            })
        };
        let next = rows.next_reporting(records, &mut report_error).await.with_context(|| format!(
            "check stopped after {records} records, {executions} executions, {} identified source sessions", sessions.len()))?;
        let Some((location, record)) = next else {
            break;
        };
        match location.auto_commit() {
            Some(true) => automatic += 1,
            Some(false) => manual += 1,
            None => unspecified += 1,
        }
        if location
            .session
            .sess_id
            .as_ref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            sessions.insert(location.session);
        } else {
            unidentified += 1;
        }
        records += 1;
        executions += record.frames().len();
    }
    journal.event(||json!({"status":"check_finished","valid_records":records,"valid_executions":executions,"input_errors":errors,"empty_lob_values":rows.empty_lob_values()}))?;
    anyhow::ensure!(
        errors == 0,
        "input check found {errors} errors; {records} valid records, {executions} valid executions (see report)"
    );
    println!(
        "checked: {records} records, {executions} executions, {} identified source sessions, {unidentified} records without session id; session mode: {:?}; transaction records: {automatic} auto-commit, {manual} manual, {unspecified} unspecified; {} omitted LOB values bound empty",
        sessions.len(),
        config.replay.session_mode,
        rows.empty_lob_values()
    );
    Ok(())
}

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

struct Journal(Option<File>);
impl Journal {
    fn event(&mut self, event: impl FnOnce() -> Value) -> Result<()> {
        if let Some(file) = &mut self.0 {
            writeln!(file, "{}", event()).context("write replay report")?;
        }
        Ok(())
    }
}

pub async fn run(config: Config, report: Option<&Path>) -> Result<(u64, u64)> {
    let mut journal = Journal(
        report
            .map(File::create_new)
            .transpose()
            .context("create new replay report")?,
    );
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

async fn replay(config: &Config, journal: &mut Journal) -> Result<(u64, u64)> {
    let workspace = tempfile::tempdir()?;
    let mut command = executor::command(config, workspace.path())?;
    let connect_timeout = config.replay.connect_timeout_ms;
    log::debug!(
        "starting replay with {:?} executor",
        config.executor.interface
    );
    let mut rows = rows(config, false)?;
    let (mut count, mut executions) = (0, 0);
    let mut next = rows.next(count).await?;
    let mut sessions = HashMap::new();
    let single = config.replay.session_mode == SessionMode::Single;
    if single || next.is_none() {
        sessions.insert(
            SourceSession::default(),
            bounded(
                connect_timeout,
                "executor startup",
                Session::start(&mut command),
            )
            .await?,
        );
    }
    while let Some((location, record)) = next {
        let key = if single {
            SourceSession::default()
        } else {
            location.session.clone()
        };
        let session = match sessions.entry(key) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => entry.insert(
                bounded(
                    connect_timeout,
                    "executor startup",
                    Session::start(&mut command),
                )
                .await
                .with_context(|| format!("opening session at {}", json!(location)))?,
            ),
        };
        let row = count + 1;
        let frames = record.frames();
        let groups = frames.len();
        let auto_commit = location.auto_commit();
        let prefix = record.mode_prefix(auto_commit, session.inferred_transaction_mode);
        session.inferred_transaction_mode |= auto_commit.is_some();
        for (i, frame) in frames.enumerate() {
            let group = i + 1;
            let started = Instant::now();
            let event = |status: &str| json!({"status":status,"location":location,"source_auto_commit":auto_commit,"record":row,"group":group,"groups":groups,"elapsed_ms":started.elapsed().as_millis()});
            journal.event(|| event("dispatching"))?;
            if let Err(error) = bounded(
                config.replay.statement_timeout_ms,
                "statement",
                session.execute(prefix, &frame),
            )
            .await
            {
                journal.event(|| event("unknown"))?;
                return Err(error).with_context(|| format!("incomplete at row {row}, {count} acknowledged records, group {group}/{groups}, {executions} acknowledged executions; outcome unknown at {}",json!(location)));
            }
            executions += 1;
            journal.event(|| event("acknowledged"))?;
        }
        count = row;
        next = rows.next(count).await?;
    }
    for (_, session) in sessions {
        bounded(
            config.replay.connect_timeout_ms,
            "executor finalization",
            session.finish(),
        )
        .await
        .with_context(|| format!("executor finalization failed after {count} records"))?;
    }
    Ok((count, executions))
}
