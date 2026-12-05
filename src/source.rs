use crate::{
    bindings::{Bindings, Execution, Record},
    config::{Interface, Source},
};
use anyhow::{Context, Result, ensure};
use std::process::Stdio;
use tokio::{
    io::{AsyncBufReadExt, BufReader, Lines},
    process::{Child, ChildStdout, Command},
};

fn quote_identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

impl Source {
    fn query(&self, check: bool) -> Result<String> {
        let sql = quote_identifier(self.sql_column.as_deref().unwrap_or("sql"));
        let order = match &self.order_by {
            Some(cols) => {
                ensure!(!cols.is_empty(), "order_by needs a deterministic key");
                cols.iter()
                    .map(|column| format!("src.{}", quote_identifier(column)))
                    .collect::<Vec<_>>()
                    .join(",")
            }
            None => "src.rowid".into(),
        };
        let table = self
            .table
            .split('.')
            .map(quote_identifier)
            .collect::<Vec<_>>()
            .join(".");
        let scope = self
            .file_column
            .as_deref()
            .map(|name| {
                format!(
                    "coalesce(src.{}::VARCHAR, error('NULL source.file_column'))",
                    quote_identifier(name)
                )
            })
            .unwrap_or("NULL".into());
        // DuckDB resolves a missing unqualified name in the outer query. This
        // keeps SQL-only tables readable and projects only the fields we use.
        let multiplicity = if check {
            "count(*) over (partition by sort_key)"
        } else {
            "1"
        };
        Ok(format!(
            "SELECT json_object('record', payload, 'key', key_values, 'multiplicity', {multiplicity}) FROM (SELECT NULL::VARCHAR AS sess_id, NULL::VARCHAR AS statement, NULL::VARCHAR AS trx_id, NULL::VARCHAR AS trxid, NULL::VARCHAR AS ep, NULL::VARCHAR AS tag) defaults,
             LATERAL (SELECT row({order}) AS sort_key, json_array({order}) AS key_values,
                json_object('sql', src.{sql}, 'tag', tag, 'sess_id', sess_id::VARCHAR, 'trx_id', coalesce(trx_id::VARCHAR,trxid::VARCHAR), 'ep', ep::VARCHAR,
                            'statement', statement::VARCHAR, 'scope', {scope}) AS payload FROM {table} AS src) records
             ORDER BY sort_key"
        ))
    }
}

#[derive(serde::Deserialize)]
struct Input {
    record: Record,
    key: serde_json::Value,
    multiplicity: u64,
}

#[derive(Clone, Default, Hash, Eq, PartialEq, serde::Serialize)]
pub struct SourceSession {
    pub scope: Option<String>,
    pub ep: Option<String>,
    pub sess_id: Option<String>,
}

#[derive(serde::Serialize)]
pub struct Location {
    pub input_row: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub statement: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trx_id: Option<String>,
    pub sort_key: serde_json::Value,
    #[serde(flatten)]
    pub session: SourceSession,
}

impl Location {
    pub fn auto_commit(&self) -> Option<bool> {
        self.trx_id
            .as_deref()?
            .trim()
            .parse::<i128>()
            .ok()
            .map(|id| id == 0)
    }
}

/// A read-only DuckDB query. A record becomes available as soon as its row is read.
pub struct DuckDbRows {
    bindings: Bindings,
    record: u64,
    by_session: bool,
    progress_label: &'static str,
    interface: Interface,
    child: Child,
    lines: Lines<BufReader<ChildStdout>>,
}

impl DuckDbRows {
    pub fn open(
        source: &Source,
        interface: Interface,
        check: bool,
        by_session: bool,
    ) -> Result<Self> {
        let query = source.query(check)?;
        let mut child = Command::new("duckdb")
            .args(["-readonly", "-batch", "-list", "-noheader", "-init"])
            .arg(if cfg!(windows) { "NUL" } else { "/dev/null" })
            .arg(&source.database)
            .arg("-c")
            .arg(query)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("start duckdb CLI")?;
        let lines = BufReader::new(child.stdout.take().expect("piped DuckDB stdout")).lines();
        Ok(Self {
            child,
            lines,
            bindings: Bindings::new(source.omitted_lob),
            record: 0,
            by_session,
            progress_label: if check { "checked" } else { "acknowledged" },
            interface,
        })
    }

    pub fn empty_lob_values(&self) -> usize {
        self.bindings.empty_lob_values
    }

    pub async fn next(&mut self, acknowledged: u64) -> Result<Option<(Location, Execution)>> {
        self.next_reporting(acknowledged, |_, error| Err(error))
            .await
    }

    pub async fn next_reporting(
        &mut self,
        acknowledged: u64,
        mut issue: impl FnMut(&Location, anyhow::Error) -> Result<()>,
    ) -> Result<Option<(Location, Execution)>> {
        loop {
            let Some(row) = self.lines.next_line().await? else {
                let status = self.child.wait().await?;
                ensure!(
                    status.success(),
                    "DuckDB query failed after {acknowledged} {} records ({status})",
                    self.progress_label
                );
                return Ok(None);
            };
            self.record += 1;
            let input: Input = serde_json::from_str(&row).context("invalid DuckDB record")?;
            let location = Location {
                input_row: self.record,
                statement: input.record.statement().map(str::to_owned),
                trx_id: input.record.trx_id().map(str::to_owned),
                sort_key: input.key,
                session: input.record.session(),
            };
            let validate = || -> Result<_> {
                ensure!(input.multiplicity == 1, "duplicate order key");
                ensure!(
                    !self.by_session
                        || location
                            .session
                            .sess_id
                            .as_ref()
                            .is_some_and(|s| !s.trim().is_empty()),
                    "source session_mode requires sess_id"
                );
                self.bindings
                    .execution(input.record, self.interface, self.record)
            };
            match validate().with_context(|| {
                format!(
                    "input row {}, {acknowledged} {}; location {}",
                    self.record,
                    self.progress_label,
                    serde_json::json!(location)
                )
            }) {
                Ok(Some(execution)) => return Ok(Some((location, execution))),
                Ok(None) => {}
                Err(error) => issue(&location, error)?,
            }
        }
    }
}
