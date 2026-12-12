//! The DuckDB subprocess owns ordering and supplies one JSON envelope per input row.
use crate::{config::Source, record::Record};
use anyhow::{Context, Result, ensure};
use std::process::Stdio;
use tokio::{
    io::{AsyncBufReadExt, BufReader, Lines},
    process::{Child, ChildStdout, Command},
};

fn quote_identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn query(source: &Source) -> Result<String> {
    let sql = quote_identifier(source.sql_column.as_deref().unwrap_or("sql"));
    let order = match &source.order_by {
        Some(columns) => {
            ensure!(!columns.is_empty(), "order_by needs a deterministic key");
            columns
                .iter()
                .map(|column| format!("src.{}", quote_identifier(column)))
                .collect::<Vec<_>>()
                .join(",")
        }
        None => "src.rowid".into(),
    };
    let table = source
        .table
        .split('.')
        .map(quote_identifier)
        .collect::<Vec<_>>()
        .join(".");
    let scope = source
        .file_column
        .as_deref()
        .map(|name| format!("src.{}::VARCHAR", quote_identifier(name)))
        .unwrap_or_else(|| "NULL".into());

    // Missing unqualified columns resolve against the outer defaults, so a table
    // with only SQL is valid. The window count flags even the first tied row.
    Ok(format!(
        "SELECT json_object('record', payload, 'key', key_values,
                            'multiplicity', count(*) OVER (PARTITION BY sort_key))
         FROM (SELECT NULL::VARCHAR AS sess_id, NULL::VARCHAR AS statement,
                      NULL::VARCHAR AS trx_id, NULL::VARCHAR AS trxid,
                      NULL::VARCHAR AS ep, NULL::VARCHAR AS tag) defaults,
         LATERAL (
             SELECT row({order}) AS sort_key, json_array({order}) AS key_values,
                    json_object('sql', src.{sql}, 'tag', tag, 'sess_id', sess_id::VARCHAR,
                                'trx_id', coalesce(trx_id::VARCHAR, trxid::VARCHAR),
                                'ep', ep::VARCHAR, 'statement', statement::VARCHAR,
                                'scope', {scope}) AS payload
             FROM {table} AS src
         ) records
         ORDER BY sort_key"
    ))
}

#[derive(serde::Deserialize)]
pub(super) struct Row {
    pub record: Record,
    pub key: serde_json::Value,
    pub multiplicity: u64,
}

pub(super) struct DuckDbRows {
    child: Child,
    lines: Lines<BufReader<ChildStdout>>,
}

impl DuckDbRows {
    pub fn open(source: &Source) -> Result<Self> {
        let mut child = Command::new("duckdb")
            .args(["-readonly", "-batch", "-list", "-noheader", "-init"])
            .arg(if cfg!(windows) { "NUL" } else { "/dev/null" })
            .arg(&source.database)
            .arg("-c")
            .arg(query(source)?)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("start duckdb CLI")?;
        let lines = BufReader::new(child.stdout.take().expect("piped DuckDB stdout")).lines();
        Ok(Self { child, lines })
    }

    pub async fn next(&mut self) -> Result<Option<Row>> {
        if let Some(line) = self.lines.next_line().await? {
            let row = serde_json::from_str(&line).context("invalid DuckDB record")?;
            return Ok(Some(row));
        }
        let status = self.child.wait().await?;
        ensure!(status.success(), "DuckDB query failed ({status})");
        Ok(None)
    }
}
