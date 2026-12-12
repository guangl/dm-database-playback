use super::{fixture, invoke, observed_values, replay, set_options};
use std::fs;

#[test]
fn source_sessions_preserve_transactions_and_journal_location() {
    // SQLite permits only one writer. B starts its transaction while A is open.
    let dir = fixture(
        "create table events as select 'file' src,0 ep,* from (values (1,'A','create table observed(v)'),(2,'A','begin'),(3,'A','insert into observed values(1)'),(4,'B','begin'),(5,'A','rollback'),(6,'B','insert into observed values(2)'),(7,'B','commit')) t(seq,sess_id,sql)",
    );
    let p = dir.path();
    let config = p.join("run.toml");
    fs::write(
        &config,
        fs::read_to_string(&config)
            .unwrap()
            .replace("[source]", "[source]\nfile_column='src'"),
    )
    .unwrap();
    set_options(
        p,
        "session_mode='source'\nconnect_timeout_ms=15000\nstatement_timeout_ms=15000",
    );
    let out = invoke(p, &["--report", "journal"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(observed_values(p), "[2]");
    let log = fs::read_to_string(p.join("journal")).unwrap();
    let events: Vec<serde_json::Value> = log
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(events.len(), 16);
    assert_eq!(
        events[14]["location"],
        serde_json::json!({"input_row":7,"sort_key":[7],"sess_id":"B","scope":"file","ep":"0"})
    );
    assert_eq!(events[14]["status"], "acknowledged");
    assert_eq!(events[15]["status"], "completed");
    assert!(!invoke(p, &["--report", "journal"]).status.success());
    assert_eq!(fs::read_to_string(p.join("journal")).unwrap(), log);
}

#[test]
fn auto_commit_uses_pending_internal_bindings_and_survives_later_rollback() {
    let dir = fixture("create table events as select 1 as statement, 's' sess_id, * from (values
        (1,0,'create table observed(v int)'),(2,71,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,7)}'),
        (3,71,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,8)}'),(4,0,'insert into observed values(?)'),
        (5,72,'insert into observed values(9)'),(6,0,'/* trace */ rollback /* txn */; -- completed'),(7,73,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,10)}'),
        (8,0,'insert into observed values(?)'),(9,74,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,11)}'),
        (10,75,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,12)}'),(11,0,'insert into observed values(?)')) t(seq,trxid,sql)");
    let result = invoke(dir.path(), &["--report", "events.jsonl"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("ambiguous pending PARAMS"));
    assert_eq!(observed_values(dir.path()), "[7, 8, 10]");
    let log = fs::read_to_string(dir.path().join("events.jsonl")).unwrap();
    let modes: Vec<_> = log
        .lines()
        .map(|s| serde_json::from_str::<serde_json::Value>(s).unwrap())
        .filter(|v| v["status"] == "acknowledged")
        .map(|v| v["source_auto_commit"].as_bool().unwrap())
        .collect();
    assert_eq!(modes, [true, true, true, false, true, true]);
}

#[test]
fn regression_empty_statements_before_rollback() {
    let dir = fixture(
        "create table events as select * from (values
        (1,0,'create table observed(v int)'), (2,0,'insert into observed values(1)'),
        (3,9,'insert into observed values(2)'), (4,0,'; /* trace */ ; ROLLBACK'))
        e(seq,trx_id,sql)",
    );
    let out = replay(dir.path());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(observed_values(dir.path()), "[1]");
}

#[test]
fn transaction_controls_preserve_manual_writes_with_cr_comments_and_savepoints() {
    let dir = fixture(
        "create table events as select * from (values
        (1,0,'create table observed(v int)'),
        (2,7,'insert into observed values(1)'),
        (3,0,'-- trace\rROLLBACK WORK; ;'),
        (4,8,'insert into observed values(2)'),
        (5,0,'SAVEPOINT sp'),
        (6,8,'insert into observed values(3)'),
        (7,0,'ROLLBACK TO sp'),
        (8,0,'RELEASE SAVEPOINT sp'),
        (9,0,'rollback'),
        (10,0,'insert into observed values(4)')) e(seq,trx_id,sql)",
    );
    let out = replay(dir.path());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(observed_values(dir.path()), "[4]");
}

#[test]
fn sqlite_manual_mode_covers_ctes_ddl_and_repeated_rollback() {
    let dir = fixture(
        "create table events as select * from (values
        (1,0,'create table observed(v int)'),
        (2,1,'with rows(v) as (select 1) insert into observed select v from rows'),
        (3,0,'rollback'), (4,0,'rollback'),
        (5,2,'create table scratch(v int)'),(6,0,'rollback'),
        (7,0,'create table scratch(v int)'),
        (8,3,'begin'),(9,3,'insert into observed values(2)'),(10,0,'commit')) e(seq,trx_id,sql)",
    );
    let out = replay(dir.path());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(observed_values(dir.path()), "[2]");
}

#[test]
fn first_savepoint_in_a_manual_transaction_is_not_a_commit_boundary() {
    let dir = fixture(
        "create table events as select * from (values
        (1,0,'create table observed(v int)'), (2,9,'savepoint outer_sp'),
        (3,9,'insert into observed values(1)'), (4,0,'release outer_sp'),
        (5,0,'rollback')) e(seq,trx_id,sql)",
    );
    let out = replay(dir.path());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(observed_values(dir.path()), "[]");
}
