//! Offline validation. Never start an executor or render a driver request.
use crate::{
    config::Config,
    record::{Location, SourceSession},
    report::{Counts, Report},
    source::Input,
};
use anyhow::{Context, Result, ensure};
use std::{collections::HashSet, path::Path};

#[derive(Default)]
struct Summary {
    valid: Counts,
    sessions: HashSet<SourceSession>,
    unidentified: u64,
    automatic: u64,
    manual: u64,
    unspecified: u64,
    errors: u64,
}

impl Summary {
    fn observe(&mut self, location: Location, groups: usize) {
        match location.key.auto_commit() {
            Some(true) => self.automatic += 1,
            Some(false) => self.manual += 1,
            None => self.unspecified += 1,
        }
        if location.key.session.identified() {
            self.sessions.insert(location.key.session);
        } else {
            self.unidentified += 1;
        }
        self.valid.records += 1;
        self.valid.executions += groups as u64;
    }

    fn stopped(&self) -> String {
        format!(
            "check stopped after {} records, {} executions, {} identified source sessions",
            self.valid.records,
            self.valid.executions,
            self.sessions.len()
        )
    }
}

pub async fn run(config: &Config, path: Option<&Path>) -> Result<()> {
    let mode = config.replay.session_mode;
    let mut input = Input::open(&config.source, mode)?;
    let mut report = Report::create(path, "check")?;
    let mut summary = Summary::default();
    while let Some(row) = input.next().await.with_context(|| summary.stopped())? {
        if let Err(error) = &row.execution
            && path.is_some()
        {
            report.input_error(&row.location, error)?;
            summary.errors += 1;
            continue;
        }
        let (location, execution) = row
            .require(summary.valid.records, "checked")
            .with_context(|| summary.stopped())?;
        summary.observe(location, execution.group_count());
    }
    let empty_lobs = input.empty_lob_values();
    report.check_finished(&summary.valid, summary.errors, empty_lobs)?;
    let Counts {
        records,
        executions,
    } = summary.valid;
    ensure!(
        summary.errors == 0,
        "input check found {} errors; {records} valid records, {executions} valid executions (see report)",
        summary.errors
    );
    println!(
        "checked: {records} records, {executions} executions, {} identified source sessions, {} records without session id; session mode: {mode:?}; transaction records: {} auto-commit, {} manual, {} unspecified; {empty_lobs} omitted LOB values bound empty",
        summary.sessions.len(),
        summary.unidentified,
        summary.automatic,
        summary.manual,
        summary.unspecified,
    );
    Ok(())
}
