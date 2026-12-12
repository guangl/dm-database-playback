//! Read the ordered DuckDB result. Malformed user fields are row errors, while
//! a broken envelope or a failed query is a stream error.
use crate::{
    config::Source,
    record::{Location, SourceSession},
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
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
struct Metadata {
    multiplicity: u64,
    statement: Option<String>,
    trx_id: Option<String>,
    #[serde(flatten)]
    session: SourceSession,
}

pub(super) struct Row {
    pub location: Location,
    pub multiplicity: u64,
    pub valid_key: bool,
    pub tag: serde_json::Result<Option<String>>,
    pub sql: Option<String>,
}

impl Row {
    fn decode(line: &str, input_row: u64) -> Result<Self> {
        let [metadata, key, tag, sql] = split_row(line)
            .with_context(|| format!("invalid DuckDB record at input row {input_row}"))?;
        let meta: Metadata = serde_json::from_str(metadata)
            .with_context(|| format!("invalid DuckDB metadata at input row {input_row}"))?;
        let sort_key = serde_json::from_str(key);
        Ok(Self {
            valid_key: sort_key.is_ok(),
            location: Location {
                input_row,
                statement: meta.statement,
                trx_id: meta.trx_id,
                sort_key: sort_key.unwrap_or(Value::Null),
                session: meta.session,
            },
            multiplicity: meta.multiplicity,
            tag: serde_json::from_str(tag),
            sql: serde_json::from_str(sql).ok(),
        })
    }
}

pub(super) struct DuckDbRows {
    child: Child,
    lines: Lines<BufReader<ChildStdout>>,
    input_row: u64,
}

impl DuckDbRows {
    pub fn open(source: &Source) -> Result<Self> {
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
            input_row: 0,
        })
    }

    pub async fn next(&mut self) -> Result<Option<Row>> {
        if let Some(line) = self.lines.next_line().await? {
            self.input_row += 1;
            return Row::decode(&line, self.input_row).map(Some);
        }
        let status = self.child.wait().await?;
        ensure!(status.success(), "DuckDB query failed ({status})");
        Ok(None)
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
