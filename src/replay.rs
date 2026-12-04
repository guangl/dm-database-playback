use crate::{config::Config, executor};
use anyhow::{Context, Result, ensure};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
};

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn reply(r: &mut impl BufRead) -> Result<String> {
    let mut s = String::new();
    ensure!(
        r.read_line(&mut s)? > 0,
        "executor exited before acknowledgement (see stderr)"
    );
    Ok(s.trim_end_matches(['\n', '\r']).into())
}

pub fn run(config: Config) -> Result<()> {
    let query = config.source.query()?;
    let temp = tempfile::tempdir()?;
    let mut command = executor::command(&config, temp.path())?;
    let mut source = Process(
        Command::new("duckdb")
            .args(["-readonly", "-batch", "-list", "-noheader", "-init"])
            .arg(if cfg!(windows) { "NUL" } else { "/dev/null" })
            .arg(&config.source.database)
            .arg("-c")
            .arg(query)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .context("start duckdb CLI")?,
    );
    let mut records = BufReader::new(source.0.stdout.take().unwrap()).lines();
    let mut record = records.next().transpose()?;
    if record.is_none() {
        ensure!(source.0.wait()?.success(), "DuckDB query failed");
    }
    let mut worker = Process(
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("start executor")?,
    );
    let mut responses = BufReader::new(worker.0.stdout.take().unwrap());
    let mut requests = worker.0.stdin.take().unwrap();
    let ready = reply(&mut responses)?;
    let identity = ready
        .strip_prefix("READY ")
        .filter(|s| !s.is_empty())
        .context("invalid driver readiness response")?;
    eprintln!("loaded driver: {identity}");
    let mut count = 0u64;
    while let Some(row) = record {
        let n = count + 1;
        let sql = row
            .strip_prefix('S')
            .context(format!("invalid or null SQL at row {n}"))?;
        ensure!(
            !sql.is_empty() && sql.len() % 2 == 0 && sql.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid SQL payload at row {n}"
        );
        writeln!(requests, "{sql}").with_context(|| format!("sending row {n}"))?;
        requests.flush()?;
        ensure!(
            reply(&mut responses)
                .with_context(|| format!("incomplete at row {n}, {count} acknowledged"))?
                == "OK",
            "invalid acknowledgement at row {n}"
        );
        count = n;
        record = records.next().transpose()?;
    }
    ensure!(
        source.0.wait()?.success(),
        "source failed after {count} acknowledged records"
    );
    drop(requests);
    ensure!(
        worker.0.wait()?.success(),
        "executor finalization failed after {count} records"
    );
    println!("completed: {count} records");
    Ok(())
}
