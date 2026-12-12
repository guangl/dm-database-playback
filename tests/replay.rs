mod common;
use common::{fixture, replay};
use std::{fs, process::Command};

#[path = "replay/check.rs"]
mod check;
#[cfg(unix)]
#[path = "replay/protocol.rs"]
mod protocol;
#[path = "replay/transactions.rs"]
mod transactions;

#[test]
fn preserves_order_duplicates_and_multiline_sql() {
    let dir = fixture(
        "create table events(seq int, sql varchar);
        insert into events values (3,'insert into t values (''达梦'')'),
        (1,'create table t (v text)'), (2,'insert into t values (''达梦'')'),
        (4,'create table summary as\nselect count(*) as n from t');",
    );
    let out = replay(dir.path());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        "completed: 4 records"
    );
    assert!(Command::new(if cfg!(windows) { "python" } else { "python3" }).args(["-c","import sqlite3,sys; assert sqlite3.connect(sys.argv[1]).execute('select n from summary').fetchone()==(2,)"])
        .arg(dir.path().join("out.db")).status().unwrap().success());
}

#[test]
fn execution_failure_reports_acknowledged_rows_and_stops() {
    let dir = fixture(
        "create table events as select * from (values (1,'create table t(x)'),(2,'invalid sql'),(3,'drop table t')) a(seq,sql)",
    );
    let out = replay(dir.path());
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("row 2, 1 acknowledged"));
    assert!(
        Command::new(if cfg!(windows) { "python" } else { "python3" })
            .args([
                "-c",
                "import sqlite3,sys; sqlite3.connect(sys.argv[1]).execute('select * from t')"
            ])
            .arg(dir.path().join("out.db"))
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn empty_source_completes_and_missing_table_fails() {
    let dir = fixture("create table events(seq int,sql varchar)");
    let out = replay(dir.path());
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "completed: 0 records"
    );
    replace_config(dir.path(), "events", "absent");
    assert!(String::from_utf8_lossy(&replay(dir.path()).stderr).contains("DuckDB query failed"));
}

#[test]
fn logger_keeps_status_and_sql_on_separate_channels() {
    let dir = fixture("create table events as select 1 seq, 'select 20261204' sql");
    let out = Command::new(env!("CARGO_BIN_EXE_playback"))
        .arg("--config")
        .arg(dir.path().join("run.toml"))
        .env("RUST_LOG", "playback=debug")
        .env("PLAYBACK_TEST_TARGET", r#"{"database":":memory:"}"#)
        .output()
        .unwrap();
    assert!(out.status.success());
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(log.contains("starting replay with Python executor") && log.contains("loaded driver"));
    assert!(!log.contains("20261204") && !log.contains(":memory:"));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "completed: 1 records"
    );
}

#[test]
fn parquet_bindings_follow_session_statement_and_execution_order() {
    let dir = fixture(
        r#"
        create table events as select 'tx' as trx_id, * from (values
        (1,'a','s', 'DDL','create table t(k,n,v,b,z)'),
        (2,'a','s', NULL,$$PARAMS(SEQNO, TYPE, DATA)={(1, VARCHAR, 'O''Brien, ) 中文'), (0, INTEGER, 37), (2,BLOB,0x00FF), (3, VARCHAR, NULL)}$$),
        (3,'b','s', NULL,$$PARAMS(SEQNO, TYPE, DATA)={(0,DEC,1.25),(1,VARCHAR,''),(2,BLOB,0x),(3,VARCHAR,'NULL')}$$),
        (4,'a','s','INS','insert into t values(:1,:1,:2,:3,:4) /* ? */'),
        (5,'b','s','INS','insert into t values(:1,:1,:2,:3,:4)'),
        (6,'a','s','INS','insert into t values(:1,:1,:2,:3,:4)'),
        (7,'a','s', NULL,$$PARAMS(SEQNO, TYPE, DATA)={(0,INTEGER,9)}$$),
        (8,'a','s','INS','insert into t(k,v) values(?, ''?:1'') -- :8')
        ) r(seq,sess_id,statement,tag,sql);
    "#,
    );
    let db = dir.path().join("input.duckdb");
    assert!(Command::new("duckdb").current_dir(dir.path()).arg(&db)
        .args(["-c","copy events to 'records.parquet' (format parquet); drop table events; create table events as from read_parquet('records.parquet')"])
        .status().unwrap().success());
    let out = replay(dir.path());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        "completed: 5 records"
    );
    assert!(Command::new(if cfg!(windows) { "python" } else { "python3" }).args(["-c",
        "import sqlite3,sys; rows=sqlite3.connect(sys.argv[1]).execute('select * from t order by rowid').fetchall(); a=(37,37,\"O'Brien, ) 中文\",bytes([0,255]),None); assert rows==[a,(1.25,1.25,'',b'','NULL'),a,(9,None,'?:1',None,None)],rows"])
        .arg(dir.path().join("out.db")).status().unwrap().success());
}

#[test]
fn missing_file_local_binding_stops_before_executing_the_row() {
    let dir = fixture(
        r#"
        create table events as select 123 as trx_id, * from (values
        (1,'one','s','t', 'create table result(n)'),
        (2,'one','s','t', 'PARAMS(SEQNO, TYPE, DATA)={(0, INT, 5)}'),
        (3,'one','s','t', 'insert into result values(?)'),
        (4,'two','s','t', 'insert into result values(?)')
        ) r(seq,source_log,sess_id,statement,sql)
    "#,
    );
    replace_config(dir.path(), "[source]", "[source]\nfile_column='source_log'");
    let out = replay(dir.path());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        err.contains("input row 4, 2 acknowledged") && err.contains("missing PARAMS"),
        "{err}"
    );
}

#[test]
fn interleaved_transactions_and_endpoints_use_their_own_bindings() {
    let dir = fixture(
        r#"
        create table events as select 'session' sess_id, 'stmt' statement, * from (values
        (1,0,10,'create table observed(v integer)'),
        (2,0,10,'PARAMS(SEQNO, TYPE, DATA)={(0, INTEGER, 110)}'),
        (3,0,20,'PARAMS(SEQNO, TYPE, DATA)={(0, INTEGER, 120)}'),
        (4,1,10,'PARAMS(SEQNO, TYPE, DATA)={(0, INTEGER, 210)}'),
        (5,0,10,'insert into observed values(?)'),
        (6,1,10,'insert into observed values(?)'),
        (7,0,20,'insert into observed values(?)'),
        (8,0,10,'insert into observed values(?)'),
        (9,0,10,'commit'),(10,0,30,'insert into observed values(?)')
        ) t(seq,ep,trx_id,sql)
    "#,
    );
    let out = replay(dir.path());
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("input row 10, 6 acknowledged") && err.contains("missing PARAMS"),
        "{err}"
    );
    let result = Command::new(if cfg!(windows) { "python" } else { "python3" })
        .args(["-c", "import sqlite3,sys; print(sqlite3.connect(sys.argv[1]).execute('select v from observed order by rowid').fetchall())"])
        .arg(dir.path().join("out.db")).output().unwrap();
    assert!(result.status.success());
    assert_eq!(
        String::from_utf8(result.stdout).unwrap().trim(),
        "[(110,), (210,), (120,), (110,)]"
    );
}

#[test]
fn requires_transaction_id_for_parameterized_input() {
    for sql in ["PARAMS(SEQNO, TYPE, DATA)={(0, INT, 42)}", "select ?"] {
        let dir = fixture(&format!(
            "create table events as select 1 seq, 's' sess_id, 'stmt' statement, '{sql}' sql"
        ));
        let out = replay(dir.path());
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("binding key needs trx_id"));
        assert!(!dir.path().join("out.db").exists());
    }
}

fn observed_values(dir: &std::path::Path) -> String {
    let out = Command::new(if cfg!(windows) { "python" } else { "python3" })
        .args(["-c", "import sqlite3,sys; print([v for v, in sqlite3.connect(sys.argv[1]).execute('select v from observed order by rowid')])"])
        .arg(dir.join("out.db")).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

#[test]
fn one_execution_record_applies_each_pending_group_once_in_log_order() {
    let dir = fixture(
        r#"create table events as select 0 ep, 's' sess_id, 'stmt' statement, * from (values
        (1,10,'create table observed(v int)'),
        (2,10,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,7)}'),
        (3,20,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,100)}'),
        (4,10,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,9)}'),
        (5,10,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,7)}'),
        (6,10,'insert into observed values(?)'),
        (7,10,'insert into observed values(?)'),
        (8,20,'insert into observed values(?)'),
        (9,10,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,11)}'),
        (10,10,'insert into observed values(?)'),
        (11,10,'insert into observed values(?)'),(12,10,'commit')
        ) r(seq,trx_id,sql)"#,
    );
    let out = replay(dir.path());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        "completed: 7 records (9 executions)"
    );
    assert_eq!(observed_values(dir.path()), "[7, 9, 7, 7, 100, 11, 11]");
}

#[test]
fn batch_errors_report_the_group_and_stop_at_the_last_acknowledgement() {
    for (second, diagnostic, expected) in [
        ("(0,INT,7)", "group 2/3, 2 acknowledged executions", "[7]"),
        (
            "(0,INT,7),(1,INT,9)",
            "placeholder count in group 2/3",
            "[]",
        ),
    ] {
        let dir = fixture(&format!("create table events as select 0 ep, 's' sess_id, 'stmt' statement, 0 trx_id, * from (values
            (1,'create table observed(v int unique)'),
            (2,'PARAMS(SEQNO, TYPE, DATA)={{(0,INT,7)}}'),
            (3,'PARAMS(SEQNO, TYPE, DATA)={{{second}}}'),
            (4,'PARAMS(SEQNO, TYPE, DATA)={{(0,INT,99)}}'),
            (5,'insert into observed values(?)'),
            (6,'insert into observed values(101)')
            ) r(seq,sql)"));
        let out = replay(dir.path());
        assert!(!out.status.success());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(diagnostic), "{err}");
        assert_eq!(observed_values(dir.path()), expected);
    }
}

fn replace_config(dir: &std::path::Path, from: &str, to: &str) {
    let file = dir.join("run.toml");
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains(from));
    fs::write(file, text.replace(from, to)).unwrap();
}

#[cfg(unix)]
fn configure_worker(dir: &std::path::Path, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    let worker = dir.join("worker");
    if !worker.exists() {
        replace_config(dir, r#"module = "sqlite3""#, "runtime='./worker'");
    }
    fs::write(&worker, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(worker, fs::Permissions::from_mode(0o755)).unwrap();
}

fn read_events(file: &std::path::Path) -> Vec<serde_json::Value> {
    fs::read_to_string(file)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn set_options(dir: &std::path::Path, options: &str) {
    let config = dir.join("run.toml");
    fs::write(
        &config,
        format!(
            "{}\n[replay]\n{options}",
            fs::read_to_string(&config).unwrap()
        ),
    )
    .unwrap();
}

fn invoke(dir: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_playback"))
        .current_dir(dir)
        .args(["--config", "run.toml"])
        .args(args)
        .env(
            "PLAYBACK_TEST_TARGET",
            serde_json::json!({"database":dir.join("out.db"),"isolation_level":null}).to_string(),
        )
        .output()
        .unwrap()
}

#[test]
fn regression_duplicate_sort_keys_stop_before_first_tied_write() {
    let dir = fixture(
        "create table events as select * from (values
        (1,'create table observed(v int)'), (2,'insert into observed values(1)'),
        (2,'insert into observed values(2)')) e(seq,sql)",
    );
    let out = replay(dir.path());
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("duplicate order key"));
    assert_eq!(observed_values(dir.path()), "[]");
}
