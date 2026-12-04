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
            .map(|name| {
                format!(
                    "coalesce(src.{}::VARCHAR, error('NULL source.file_column'))",
                    quote_identifier(name)
                )
            })
            .unwrap_or("NULL".into());
        // DuckDB resolves a missing unqualified name in the outer query. This
        // keeps SQL-only tables readable and projects only the fields we use.
        Ok(format!(
            "SELECT payload FROM (SELECT NULL::VARCHAR AS sess_id, NULL::VARCHAR AS statement, NULL::VARCHAR AS trx_id, NULL::VARCHAR AS ep, NULL::VARCHAR AS tag) defaults,
             LATERAL (SELECT row({order}) AS sort_key,
                json_object('sql', src.{sql}, 'tag', tag, 'sess_id', sess_id::VARCHAR, 'trx_id', trx_id::VARCHAR, 'ep', ep::VARCHAR,
                            'statement', statement::VARCHAR, 'scope', {scope}) AS payload FROM {table} AS src) records
             ORDER BY sort_key"
        ))
    }
}

/// A read-only DuckDB query. A record becomes available as soon as its row is read.
pub struct DuckDbRows {
    bindings: Bindings,
    record: u64,
    interface: Interface,
    child: Child,
    lines: Lines<BufReader<ChildStdout>>,
}

impl DuckDbRows {
    pub fn open(source: &Source, interface: Interface) -> Result<Self> {
        let query = source.query()?;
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
            bindings: Bindings::default(),
            record: 0,
            interface,
        })
    }

    pub async fn next(&mut self, acknowledged: u64) -> Result<Option<Execution>> {
        loop {
            let Some(row) = self.lines.next_line().await? else {
                let status = self.child.wait().await?;
                ensure!(
                    status.success(),
                    "DuckDB query failed after {acknowledged} acknowledged records ({status})"
                );
                return Ok(None);
            };
            self.record += 1;
            let record: Record = serde_json::from_str(&row).context("invalid DuckDB record")?;
            if let Some(execution) = self
                .bindings
                .execution(record, self.interface)
                .with_context(|| {
                    format!("input row {}, {acknowledged} acknowledged", self.record)
                })?
            {
                return Ok(Some(execution));
            }
        }
    }
}
