use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use tempfile::TempDir;

fn fixture(sql: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let build = Command::new("duckdb")
        .arg(dir.path().join("input.duckdb"))
        .args(["-c", sql])
        .output()
        .unwrap();
    assert!(build.status.success(), "{:?}", build.stderr);
    fs::write(
        dir.path().join("run.toml"),
        r#"
[source]
database = "input.duckdb"
table = "events"
order_by = ["seq"]
[executor]
interface = "python"
module = "sqlite3"
[target]
connection_env = "PLAYBACK_TEST_TARGET"
"#,
    )
    .unwrap();
    dir
}

fn replay(path: &Path) -> Output {
    let target = format!(
        r#"{{"database":"{}","isolation_level":null}}"#,
        path.join("out.db").display()
    );
    Command::new(env!("CARGO_BIN_EXE_playback"))
        .arg("--config")
        .arg(path.join("run.toml"))
        .env("PLAYBACK_TEST_TARGET", target)
        .output()
        .unwrap()
}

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
    assert!(Command::new("python3").args(["-c","import sqlite3,sys; assert sqlite3.connect(sys.argv[1]).execute('select n from summary').fetchone()==(2,)"])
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
        Command::new("python3")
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
fn rejects_missing_driver_before_connecting() {
    let dir = fixture("create table events(seq int,sql varchar)");
    let file = dir.path().join("run.toml");
    let config = fs::read_to_string(&file)
        .unwrap()
        .replace("module = \"sqlite3\"", "driver_path = \"missing\"");
    fs::write(file, config).unwrap();
    let out = replay(dir.path());
    assert!(!out.status.success());
    assert!(!dir.path().join("out.db").exists());
}

#[test]
fn rust_is_controller_only() {
    let binary = env!("CARGO_BIN_EXE_playback");
    let list = Command::new(binary)
        .arg("--list-interfaces")
        .output()
        .unwrap();
    let interfaces = String::from_utf8(list.stdout).unwrap();
    assert_eq!(interfaces.split_whitespace().count(), 7);
    assert!(!interfaces.split_whitespace().any(|i| i == "rust"));
    let dir = fixture("create table events(seq int, sql varchar)");
    let file = dir.path().join("run.toml");
    let config = fs::read_to_string(&file)
        .unwrap()
        .replace("interface = \"python\"", "interface = \"rust\"");
    fs::write(file, config).unwrap();
    assert!(!replay(dir.path()).status.success());
}

#[test]
fn standalone_cli_metadata_and_usage() {
    for (flag, expected, success) in [
        ("--help", "--config FILE", true),
        ("--version", env!("CARGO_PKG_VERSION"), true),
        ("--dameng-plugin-info", "@guangl/playback", true),
        ("--invalid", "usage: playback", false),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_playback"))
            .arg(flag)
            .output()
            .unwrap();
        assert_eq!(out.status.success(), success);
        let message = if success { out.stdout } else { out.stderr };
        assert!(String::from_utf8_lossy(&message).contains(expected));
    }
}

#[test]
#[cfg(unix)]
fn dispatches_each_interface_with_its_configured_driver() {
    use std::os::unix::fs::PermissionsExt;
    let dir = fixture(
        "create table events(seq int, sql varchar); insert into events values (1,'select 1')",
    );
    let path = dir.path();
    fs::write(path.join("driver"), "").unwrap();
    let runner = path.join("probe");
    fs::write(
        &runner,
        r#"#!/usr/bin/env python3
import os,sys
from pathlib import Path
mode=os.environ['TEST_INTERFACE']
driver=str(Path(os.environ['TEST_BASE'])/'driver')
args=sys.argv[1:]
if mode=='jdbc':
    assert args[:2]==['--class-path',driver] and Path(args[2]).is_file()
elif mode=='nodejs':
    assert '--input-type=module' in args
elif mode=='csharp':
    assert args==[str(Path(os.environ['TEST_BASE'])/'probe')]
    assert os.environ['PLAYBACK_PROVIDER_TYPE']=='Test.Provider'
elif mode=='dpi':
    assert os.environ['PLAYBACK_USER']=='test' and os.environ['PLAYBACK_PASSWORD']=='secret'
elif mode.startswith('odbc'):
    selector='DSN={sample}}name}' if mode=='odbc-dsn' else 'DRIVER={'+driver+'}'
    assert os.environ['PLAYBACK_CONNECTION']==selector+';target'
if mode!='odbc-dsn':
    assert os.environ['PLAYBACK_DRIVER']==driver
print('READY test',flush=True)
assert bytes.fromhex(input())==b'select 1'
print('OK',flush=True)
"#,
    )
    .unwrap();
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o755)).unwrap();
    for mode in ["jdbc", "nodejs", "csharp", "dpi", "odbc", "odbc-dsn", "go"] {
        let interface = mode.split('-').next().unwrap();
        let selector = if mode == "odbc-dsn" {
            "dsn='sample}name'"
        } else {
            "driver_path='driver'"
        };
        let credentials = if mode == "dpi" {
            "user_env='TEST_USER'\npassword_env='TEST_PASSWORD'"
        } else {
            ""
        };
        let config = format!(
            "[source]\ndatabase='input.duckdb'\ntable='events'\n[executor]\ninterface='{interface}'\n{selector}\nruntime='./probe'\nrunner_path='probe'\nprovider_type='Test.Provider'\n[target]\nconnection_env='TEST_TARGET'\n{credentials}"
        );
        fs::write(path.join("run.toml"), config).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_playback"))
            .arg("--config")
            .arg(path.join("run.toml"))
            .env("TEST_BASE", path.canonicalize().unwrap())
            .env("TEST_INTERFACE", mode)
            .env("TEST_TARGET", "target")
            .env("TEST_USER", "test")
            .env("TEST_PASSWORD", "secret")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{mode}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            "completed: 1 records"
        );
    }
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
fn invalid_executor_configuration_reports_specific_cause() {
    let dir = fixture("create table events(seq int,sql varchar)");
    let file = dir.path().join("run.toml");
    for (executor, target, expected) in [
        (
            "interface='python'\ndsn='DSN'",
            "connection_env='PLAYBACK_TEST_TARGET'",
            "executor.dsn requires ODBC",
        ),
        (
            "interface='go'",
            "connection_env='PLAYBACK_TEST_TARGET'\nuser_env='X'",
            "user_env and password_env apply",
        ),
        (
            "interface='python'",
            "connection_env='ABSENT_PLAYBACK_TEST_VARIABLE'",
            "missing target environment variable",
        ),
        (
            "interface='dpi'\ndriver_path='input.duckdb'\nrunner_path='input.duckdb'",
            "connection_env='PLAYBACK_TEST_TARGET'",
            "DPI requires",
        ),
        (
            "interface='jdbc'\ndriver_path='input.duckdb'",
            "connection_env='PLAYBACK_TEST_TARGET'\npassword_env='ABSENT_PLAYBACK_TEST_VARIABLE'",
            "missing target environment variable",
        ),
    ] {
        fs::write(&file,format!("[source]\ndatabase='input.duckdb'\ntable='events'\n[executor]\n{executor}\n[target]\n{target}")).unwrap();
        let out = replay(dir.path());
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(expected),
            "{:?}",
            out.stderr
        );
    }
}
