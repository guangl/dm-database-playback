mod common;
use common::{fixture, replay};
use std::{fs, process::Command};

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
    let file = dir.path().join("run.toml");
    fs::write(
        &file,
        fs::read_to_string(&file)
            .unwrap()
            .replace("events", "absent"),
    )
    .unwrap();
    assert!(String::from_utf8_lossy(&replay(dir.path()).stderr).contains("DuckDB query failed"));
}

#[test]
#[cfg(unix)]
fn protocol_failures_never_report_completion() {
    use std::os::unix::fs::PermissionsExt;
    let dir = fixture("create table events as select 1 seq, 'select 1' sql");
    let config = dir.path().join("run.toml");
    let contents = fs::read_to_string(&config)
        .unwrap()
        .replace("module = \"sqlite3\"", "runtime = './worker'");
    fs::write(config, contents).unwrap();
    let worker = dir.path().join("worker");
    for (script, expected) in [
        ("echo READY", "invalid driver readiness response"),
        (
            "echo 'READY test'; read -r sql; echo BAD",
            "invalid executor acknowledgement",
        ),
        (
            "echo 'READY test'; read -r sql; echo OK; cat >/dev/null; exit 3",
            "finalization failed after 1 records",
        ),
    ] {
        fs::write(&worker, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&worker, fs::Permissions::from_mode(0o755)).unwrap();
        let result = replay(dir.path());
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        assert!(String::from_utf8_lossy(&result.stderr).contains(expected));
    }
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
