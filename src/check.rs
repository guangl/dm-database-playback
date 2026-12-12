//! Offline validation never opens an executor or reads target credentials.
use crate::{
    config::Config,
    report::Journal,
    source::{DuckDbRows, Location, SourceSession},
};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::{collections::HashSet, path::Path};

#[derive(Default)]
struct Stats {
    records: u64,
    executions: u64,
    errors: u64,
    sessions: HashSet<SourceSession>,
    unidentified: u64,
    automatic: u64,
    manual: u64,
    unspecified: u64,
}

impl Stats {
    fn count(&mut self, location: Location, groups: usize) {
        match location.auto_commit() {
            Some(true) => self.automatic += 1,
            Some(false) => self.manual += 1,
            None => self.unspecified += 1,
        }
        if location.session.identified() {
            self.sessions.insert(location.session);
        } else {
            self.unidentified += 1;
        }
        self.records += 1;
        self.executions += groups as u64;
    }

    fn progress(&self) -> String {
        format!(
            "check stopped after {} records, {} executions, {} identified source sessions",
            self.records,
            self.executions,
            self.sessions.len()
        )
    }
}

pub async fn run(config: &Config, report: Option<&Path>) -> Result<()> {
    let mut rows = DuckDbRows::open(config)?;
    let mut journal = Journal::create(report)?;
    let mut stats = Stats::default();
    while let Some(row) = rows.next().await.with_context(|| stats.progress())? {
        if report.is_some()
            && let Err(error) = &row.execution
        {
            stats.errors += 1;
            journal.input_error(&row.location, error)?;
            continue;
        }
        let (location, execution) = row
            .require(stats.records, "checked")
            .with_context(|| stats.progress())?;
        stats.count(location, execution.count());
    }
    let Stats {
        records,
        executions,
        errors,
        sessions,
        unidentified,
        automatic,
        manual,
        unspecified,
    } = stats;
    let empty = rows.empty_lob_values();
    journal.event(|| {
        json!({
            "status": "check_finished",
            "valid_records": records,
            "valid_executions": executions,
            "input_errors": errors,
            "empty_lob_values": empty
        })
    })?;
    ensure!(
        errors == 0,
        "input check found {errors} errors; {records} valid records, {executions} valid executions (see report)"
    );
    println!(
        "checked: {records} records, {executions} executions, {} identified source sessions, {unidentified} records without session id; session mode: {:?}; transaction records: {automatic} auto-commit, {manual} manual, {unspecified} unspecified; {empty} omitted LOB values bound empty",
        sessions.len(),
        config.replay.session_mode
    );
    Ok(())
}
