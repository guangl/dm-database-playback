//! Turn ordered log rows into validated executions for both check and replay.
mod duckdb;

use crate::{
    bindings::{Bindings, Execution},
    config::{SessionMode, Source},
    record::{Location, Record},
};
use anyhow::{Context, Result, ensure};
use duckdb::DuckDbRows;
use serde_json::json;

/// A full check can report individual row errors and continue. Query and
/// stream failures propagate directly from Input::next and stop the scan.
pub struct ResolvedRow {
    pub location: Location,
    pub execution: Result<Execution>,
}

impl ResolvedRow {
    pub fn require(self, count: u64, progress: &str) -> Result<(Location, Execution)> {
        let execution = self.execution.with_context(|| {
            format!(
                "input row {}, {count} {progress}; location {}",
                self.location.input_row,
                json!(self.location)
            )
        })?;
        Ok((self.location, execution))
    }
}

pub struct Input {
    rows: DuckDbRows,
    bindings: Bindings,
    input_row: u64,
    require_scope: bool,
    mode: SessionMode,
}

impl Input {
    pub fn open(source: &Source, mode: SessionMode) -> Result<Self> {
        Ok(Self {
            rows: DuckDbRows::open(source)?,
            bindings: Bindings::new(source.omitted_lob),
            input_row: 0,
            require_scope: source.file_column.is_some(),
            mode,
        })
    }

    pub fn empty_lob_values(&self) -> usize {
        self.bindings.empty_lob_values
    }

    fn resolve(&mut self, record: Record, multiplicity: u64) -> Result<Option<Execution>> {
        let session = &record.key.session;
        ensure!(
            !self.require_scope || session.scope.is_some(),
            "NULL source.file_column"
        );
        ensure!(multiplicity == 1, "duplicate order key");
        ensure!(
            self.mode != SessionMode::Source || session.identified(),
            "source session_mode requires sess_id"
        );
        self.bindings.execution(record, self.input_row)
    }

    pub async fn next(&mut self) -> Result<Option<ResolvedRow>> {
        while let Some(row) = self.rows.next().await? {
            self.input_row += 1;
            let location = Location {
                input_row: self.input_row,
                sort_key: row.key,
                key: row.record.key.clone(),
            };
            // PARAMS updates the pending batch without yielding an execution.
            if let Some(execution) = self.resolve(row.record, row.multiplicity).transpose() {
                return Ok(Some(ResolvedRow {
                    location,
                    execution,
                }));
            }
        }
        Ok(None)
    }
}
