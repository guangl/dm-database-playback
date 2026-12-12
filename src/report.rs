//! Append-only JSON Lines reports. A disabled report must not serialize rows.
use crate::{
    bindings::{OmittedValues, UnavailableGroups},
    source::Location,
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{fs::File, io::Write, path::Path, time::Instant};

pub struct Journal(Option<File>);

impl Journal {
    pub fn create(path: Option<&Path>) -> Result<Self> {
        Ok(Self(
            path.map(File::create_new)
                .transpose()
                .context("create new report")?,
        ))
    }

    pub fn event(&mut self, event: impl FnOnce() -> Value) -> Result<()> {
        if let Some(file) = &mut self.0 {
            writeln!(file, "{}", event()).context("write replay report")?;
        }
        Ok(())
    }

    pub fn input_error(&mut self, location: &Location, error: &anyhow::Error) -> Result<()> {
        self.event(|| {
            json!({
                "status": "input_error",
                "location": location,
                "reason": error.to_string(),
                "omitted_lobs": error.downcast_ref::<OmittedValues>().map(|e| &e.0),
                "unavailable_groups": error.downcast_ref::<UnavailableGroups>().map(|e| &e.0),
            })
        })
    }
}

pub struct Dispatch<'a> {
    pub location: &'a Location,
    pub record: u64,
    pub group: usize,
    pub groups: usize,
    pub started: Instant,
}

impl Dispatch<'_> {
    pub fn log(&self, journal: &mut Journal, status: &str) -> Result<()> {
        journal.event(|| {
            json!({
                "status": status,
                "location": self.location,
                "source_auto_commit": self.location.auto_commit(),
                "record": self.record,
                "group": self.group,
                "groups": self.groups,
                "elapsed_ms": self.started.elapsed().as_millis()
            })
        })
    }
}
