use crate::config::Source;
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
                    .map(|column| quote_identifier(column))
                    .collect::<Vec<_>>()
                    .join(",")
            }
            None => "rowid".into(),
        };
        let table = self
            .table
            .split('.')
            .map(quote_identifier)
            .collect::<Vec<_>>()
            .join(".");
        Ok(format!(
            "SELECT coalesce('S' || hex(encode({sql})), 'NULL') FROM {table} ORDER BY {order}"
        ))
    }
}

/// A read-only DuckDB query. A record becomes available as soon as its row is read.
pub struct DuckDbRows {
    child: Child,
    lines: Lines<BufReader<ChildStdout>>,
}

impl DuckDbRows {
    pub fn open(source: &Source) -> Result<Self> {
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
        Ok(Self { child, lines })
    }

    pub async fn next(&mut self, acknowledged: u64) -> Result<Option<String>> {
        let Some(mut row) = self.lines.next_line().await? else {
            let status = self.child.wait().await?;
            ensure!(
                status.success(),
                "DuckDB query failed after {acknowledged} acknowledged records ({status})"
            );
            return Ok(None);
        };
        let n = acknowledged + 1;
        ensure!(row.starts_with('S'), "invalid or null SQL at row {n}");
        row.remove(0);
        ensure!(
            !row.is_empty()
                && row.len().is_multiple_of(2)
                && row.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid SQL payload at row {n}"
        );
        Ok(Some(row))
    }
}
