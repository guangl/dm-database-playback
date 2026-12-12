use super::{fixture, invoke, set_options};
use std::{fs, os::unix::fs::PermissionsExt};

#[test]
fn protocol_failures_never_report_completion() {
    let dir = fixture("create table events as select 1 seq, 'select 1' sql");
    let config = dir.path().join("run.toml");
    let contents = fs::read_to_string(&config)
        .unwrap()
        .replace("module = \"sqlite3\"", "runtime = './worker'");
    fs::write(config, contents).unwrap();
    let worker = dir.path().join("worker");
    for (script, expected) in [
        ("echo READY", "invalid driver readiness response"),
        ("echo 'READY    '", "invalid driver readiness response"),
        (
            "echo 'READY test'; read -r sql; printf OK",
            "truncated executor response",
        ),
        (
            "echo 'READY test'; read -r sql; echo OK; cat >/dev/null; echo OK",
            "unexpected executor output",
        ),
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
        let result = invoke(dir.path(), &["--report", "run.jsonl"]);
        let report = fs::read_to_string(dir.path().join("run.jsonl")).unwrap();
        fs::remove_file(dir.path().join("run.jsonl")).unwrap();
        let last: serde_json::Value = serde_json::from_str(report.lines().last().unwrap()).unwrap();
        assert_eq!(last["status"], "incomplete", "{report}");
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        assert!(String::from_utf8_lossy(&result.stderr).contains(expected));
    }
}

#[test]
fn deadlines_leave_incomplete_journal() {
    for (script, setting, message) in [
        (
            "exec sleep 10",
            "connect_timeout_ms=100",
            "startup timed out",
        ),
        (
            "echo 'READY test'; exec sleep 10",
            "statement_timeout_ms=100",
            "statement timed out",
        ),
    ] {
        let dir = fixture("create table events as select 1 seq, 'select 1' sql");
        let p = dir.path();
        let file = p.join("run.toml");
        fs::write(
            &file,
            fs::read_to_string(&file)
                .unwrap()
                .replace("module = \"sqlite3\"", "runtime='./stall'"),
        )
        .unwrap();
        fs::write(p.join("stall"), format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(p.join("stall"), fs::Permissions::from_mode(0o755)).unwrap();
        set_options(p, setting);
        let out = invoke(p, &["--report", "journal"]);
        assert!(!out.status.success());
        let log = fs::read_to_string(p.join("journal")).unwrap();
        assert!(log.contains(message) && log.contains("incomplete"), "{log}");
        assert_eq!(
            log.contains("\"unknown\""),
            setting.starts_with("statement")
        );
    }
}
