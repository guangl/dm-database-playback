use super::{configure_worker, fixture, invoke, read_events, set_options};
use std::fs;

#[test]
fn protocol_failures_never_report_completion() {
    let dir = fixture("create table events as select 1 seq, 'select 1' sql");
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
        configure_worker(dir.path(), script);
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
        configure_worker(p, script);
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

#[test]
fn interrupt_before_acknowledgement_records_incomplete() {
    let dir = fixture("create table events as select 1 seq, 'select 1' sql");
    let p = dir.path();
    // The test worker signals its own controller after receiving the first request.
    configure_worker(
        p,
        "echo 'READY test'; read -r sql; kill -INT \"$PPID\"; cat >/dev/null",
    );
    set_options(p, "statement_timeout_ms=10000");
    let result = invoke(p, &["--report", "journal"]);
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stdout.is_empty());
    let journal = read_events(&p.join("journal"));
    assert_eq!(journal.len(), 3);
    assert_eq!(journal[0]["status"], "started");
    assert_eq!(journal[1]["status"], "dispatching");
    assert_eq!(journal[2]["status"], "incomplete");
    assert!(
        journal[2]["error"]
            .as_str()
            .unwrap()
            .contains("interrupted")
    );
}
