use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use tempfile::TempDir;

pub fn fixture(sql: &str) -> TempDir {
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

pub fn replay(path: &Path) -> Output {
    let target = serde_json::json!({"database": path.join("out.db"), "isolation_level": null});
    Command::new(env!("CARGO_BIN_EXE_playback"))
        .arg("--config")
        .arg(path.join("run.toml"))
        .env("PLAYBACK_TEST_TARGET", target.to_string())
        .output()
        .unwrap()
}
