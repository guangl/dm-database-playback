//! JSON Lines for offline checks and replay. Build events only when requested.
use crate::{
    bindings::{OmittedValues, UnavailableGroups},
    record::Location,
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{fs::File, io::Write, path::Path, time::Instant};

#[derive(Default)]
pub struct Counts {
    pub records: u64,
    pub executions: u64,
}

pub struct Report(Option<File>);

impl Report {
    pub fn create(path: Option<&Path>, kind: &str) -> Result<Self> {
        let file = path
            .map(File::create_new)
            .transpose()
            .with_context(|| format!("create new {kind} report"))?;
        Ok(Self(file))
    }

    fn event(&mut self, make_event: impl FnOnce() -> Value) -> Result<()> {
        if let Some(file) = &mut self.0 {
            writeln!(file, "{}", make_event()).context("write replay report")?;
        }
        Ok(())
    }

    pub fn input_error(&mut self, location: &Location, error: &anyhow::Error) -> Result<()> {
        self.event(|| {
            json!({
                "status": "input_error",
                "location": location,
                "reason": error.root_cause().to_string(),
                "omitted_lobs": error.downcast_ref::<OmittedValues>().map(|e| &e.0),
                "unavailable_groups": error.downcast_ref::<UnavailableGroups>().map(|e| &e.0),
            })
        })
    }

    pub fn check_finished(&mut self, valid: &Counts, errors: u64, empty_lobs: usize) -> Result<()> {
        self.event(|| {
            json!({
                "status": "check_finished",
                "valid_records": valid.records,
                "valid_executions": valid.executions,
                "input_errors": errors,
                "empty_lob_values": empty_lobs,
            })
        })
    }

    pub fn started(&mut self) -> Result<()> {
        self.event(|| json!({"status": "started"}))
    }

    pub fn finished(&mut self, result: &Result<Counts>) -> Result<()> {
        self.event(|| match result {
            Ok(counts) => json!({
                "status": "completed",
                "records": counts.records,
                "executions": counts.executions,
            }),
            Err(error) => json!({"status": "incomplete", "error": format!("{error:#}")}),
        })
    }

    pub fn dispatch<'a>(
        &'a mut self,
        location: &'a Location,
        record: u64,
        group: usize,
        groups: usize,
    ) -> Result<Dispatch<'a>> {
        let mut dispatch = Dispatch {
            report: self,
            location,
            record,
            group,
            groups,
            started: Instant::now(),
        };
        dispatch.event("dispatching")?;
        Ok(dispatch)
    }
}

/// Both events for a group refer to the same position and clock. If interrupted
/// between them, the last dispatching event identifies the uncertain execution.
pub struct Dispatch<'a> {
    report: &'a mut Report,
    location: &'a Location,
    record: u64,
    group: usize,
    groups: usize,
    started: Instant,
}

impl Dispatch<'_> {
    fn event(&mut self, status: &str) -> Result<()> {
        self.report.event(|| {
            json!({
                "status": status,
                "location": self.location,
                "source_auto_commit": self.location.key.auto_commit(),
                "record": self.record,
                "group": self.group,
                "groups": self.groups,
                "elapsed_ms": self.started.elapsed().as_millis(),
            })
        })
    }

    pub fn acknowledged(mut self) -> Result<()> {
        self.event("acknowledged")
    }

    pub fn unknown(mut self) -> Result<()> {
        self.event("unknown")
    }
}
