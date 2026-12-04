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
