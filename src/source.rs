//! Turn ordered log rows into validated executions for both check and replay.
mod duckdb;

use crate::{
    bindings::{Bindings, Execution},
    config::{SessionMode, Source},
    record::Location,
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
    require_scope: bool,
    mode: SessionMode,
}

impl Input {
    pub fn open(source: &Source, mode: SessionMode) -> Result<Self> {
        Ok(Self {
            rows: DuckDbRows::open(source)?,
            bindings: Bindings::new(source.omitted_lob),
            require_scope: source.file_column.is_some(),
            mode,
        })
    }

    pub fn empty_lob_values(&self) -> usize {
        self.bindings.empty_lob_values
    }

    fn validate(&self, row: &duckdb::Row) -> Result<()> {
        let session = &row.location.session;
        ensure!(
            !self.require_scope || session.scope.is_some(),
            "NULL source.file_column"
        );
        ensure!(row.valid_key, "invalid JSON sort key");
        ensure!(row.multiplicity == 1, "duplicate order key");
        ensure!(
            self.mode != SessionMode::Source || session.identified(),
            "source session_mode requires sess_id"
        );
        ensure!(row.tag.is_ok(), "tag must be text or NULL");
        Ok(())
    }

    fn resolve(
        &mut self,
        location: &Location,
        valid: Result<()>,
        sql: Option<String>,
        untagged: bool,
    ) -> Result<Option<Execution>> {
        let Some(sql) = sql else {
            valid?;
            anyhow::bail!("invalid or null SQL");
        };
        if untagged && sql.trim_start().starts_with("PARAMS(") {
            // A rejected group still occupies its place in the next batch.
            self.bindings.push(location, valid.map(|_| sql.trim()))?;
            return Ok(None);
        }
        // A rejected execution also ends its batch during a full audit.
        let execution = self.bindings.bind(location, sql);
        valid?;
        execution.map(Some)
    }

    pub async fn next(&mut self) -> Result<Option<ResolvedRow>> {
        while let Some(row) = self.rows.next().await? {
            let valid = self.validate(&row);
            let untagged = row.tag.ok().flatten().is_none_or(|tag| tag.is_empty());
            let location = row.location;
            if let Some(execution) = self
                .resolve(&location, valid, row.sql, untagged)
                .transpose()
            {
                return Ok(Some(ResolvedRow {
                    location,
                    execution,
                }));
            }
        }
        Ok(None)
    }
}
