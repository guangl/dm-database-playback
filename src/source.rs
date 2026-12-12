use crate::{
    bindings::{Bindings, Execution},
    config::{Config, SessionMode, Source},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::process::Stdio;
use tokio::{
    io::{AsyncBufReadExt, BufReader, Lines},
    process::{Child, ChildStdout, Command},
};

fn quote_identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

impl Source {
    fn query(&self) -> Result<String> {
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
            .map(|name| format!("src.{}::VARCHAR", quote_identifier(name)))
            .unwrap_or("NULL".into());
        // DuckDB resolves a missing unqualified name in the outer query. This
        // keeps SQL-only tables readable and projects only the fields we use.
        // Each output field is independently JSON encoded, so tabs/newlines in
        // SQL are escaped. Invalid data (e.g. DuckDB NaN) cannot hide the key
        // or abort decoding of the other fields.
        Ok(format!(
            "SELECT json_object(
                'multiplicity', count(*) OVER (PARTITION BY sort_key),
                'scope', file_scope, 'ep', endpoint, 'sess_id', session_id,
                'trx_id', transaction_id, 'statement', statement_id
             ), key_values, coalesce(to_json(log_tag), 'null'::JSON),
                coalesce(to_json(sql_text), 'null'::JSON)
             FROM (SELECT NULL::VARCHAR AS sess_id, NULL::VARCHAR AS statement,
                          NULL::VARCHAR AS trx_id, NULL::VARCHAR AS trxid,
                          NULL::VARCHAR AS ep, NULL::VARCHAR AS tag) defaults,
             LATERAL (
                SELECT row({order}) AS sort_key, json_array({order}) AS key_values,
                       src.{sql} AS sql_text, tag AS log_tag, {scope} AS file_scope,
                       sess_id::VARCHAR AS session_id, ep::VARCHAR AS endpoint,
                       coalesce(trx_id::VARCHAR, trxid::VARCHAR) AS transaction_id,
                       statement::VARCHAR AS statement_id
                FROM {table} AS src
             ) records
             ORDER BY sort_key"
        ))
    }
}

#[derive(Deserialize)]
struct Input {
    multiplicity: u64,
    statement: Option<String>,
    trx_id: Option<String>,
    #[serde(flatten)]
    session: SourceSession,
}

#[derive(Clone, Default, Hash, Eq, PartialEq, Serialize, Deserialize)]
pub struct SourceSession {
    pub scope: Option<String>,
    pub ep: Option<String>,
    pub sess_id: Option<String>,
}

impl SourceSession {
    pub fn identified(&self) -> bool {
        self.sess_id
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty())
    }
}

#[derive(Serialize)]
pub struct Location {
    pub input_row: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub statement: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trx_id: Option<String>,
    pub sort_key: Value,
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

/// A rejected row is recoverable during a full audit. Transport and query
/// failures return directly from next() and always stop the scan.
pub struct Row {
    pub location: Location,
    pub execution: Result<Execution>,
}

impl Row {
    pub fn require(self, records: u64, progress: &str) -> Result<(Location, Execution)> {
        let execution = self.execution.with_context(|| {
            format!(
                "input row {}, {records} {progress}; location {}",
                self.location.input_row,
                serde_json::json!(self.location)
            )
        })?;
        Ok((self.location, execution))
    }
}

/// A read-only DuckDB query. A record becomes available as soon as its row is read.
pub struct DuckDbRows {
    bindings: Bindings,
    record: u64,
    by_session: bool,
    require_scope: bool,
    child: Child,
    lines: Lines<BufReader<ChildStdout>>,
}

impl DuckDbRows {
    pub fn open(config: &Config) -> Result<Self> {
        let source = &config.source;
        let query = source.query()?;
        let mut child = Command::new("duckdb")
            .args([
                "-readonly",
                "-batch",
                "-list",
                "-noheader",
                "-separator",
                "\t",
                "-init",
            ])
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
            by_session: config.replay.session_mode == SessionMode::Source,
            require_scope: source.file_column.is_some(),
        })
    }

    pub fn empty_lob_values(&self) -> usize {
        self.bindings.empty_lob_values
    }

    pub async fn next(&mut self) -> Result<Option<Row>> {
        while let Some(row) = self.lines.next_line().await? {
            self.record += 1;
            let [metadata, key, tag, sql] = split_row(&row)
                .with_context(|| format!("invalid DuckDB record at input row {}", self.record))?;
            let input: Input = serde_json::from_str(metadata)
                .with_context(|| format!("invalid DuckDB metadata at input row {}", self.record))?;
            let sort_key = serde_json::from_str::<Value>(key);
            let tag = serde_json::from_str::<Option<String>>(tag);
            let valid = self.validate(&input, sort_key.is_ok(), tag.is_ok());
            let location = Location {
                input_row: self.record,
                statement: input.statement,
                trx_id: input.trx_id,
                sort_key: sort_key.unwrap_or(Value::Null),
                session: input.session,
            };
            let untagged = tag
                .as_ref()
                .ok()
                .and_then(|v| v.as_deref())
                .is_none_or(str::is_empty);
            if let Some(execution) = self.process(&location, valid, sql, untagged).transpose() {
                return Ok(Some(Row {
                    location,
                    execution,
                }));
            }
        }
        let status = self.child.wait().await?;
        ensure!(status.success(), "DuckDB query failed ({status})");
        Ok(None)
    }

    fn process(
        &mut self,
        location: &Location,
        valid: Result<()>,
        sql: &str,
        untagged: bool,
    ) -> Result<Option<Execution>> {
        let Ok(sql) = serde_json::from_str::<String>(sql) else {
            valid?;
            anyhow::bail!("invalid or null SQL");
        };
        if untagged && sql.trim_start().starts_with("PARAMS(") {
            // A rejected group still occupies its place in the next batch.
            self.bindings.push(location, valid.map(|_| sql.trim()))?;
            return Ok(None);
        }
        // Even a rejected execution ends its own pending batch during an audit.
        let execution = self.bindings.bind(location, sql);
        valid?;
        execution.map(Some)
    }

    fn validate(&self, input: &Input, valid_key: bool, valid_tag: bool) -> Result<()> {
        ensure!(
            !self.require_scope || input.session.scope.is_some(),
            "NULL source.file_column"
        );
        ensure!(valid_key, "invalid JSON sort key");
        ensure!(input.multiplicity == 1, "duplicate order key");
        ensure!(
            !self.by_session || input.session.identified(),
            "source session_mode requires sess_id"
        );
        ensure!(valid_tag, "tag must be text or NULL");
        Ok(())
    }
}

fn split_row(row: &str) -> Option<[&str; 4]> {
    let mut fields = row.splitn(4, '\t');
    Some([
        fields.next()?,
        fields.next()?,
        fields.next()?,
        fields.next()?,
    ])
}
