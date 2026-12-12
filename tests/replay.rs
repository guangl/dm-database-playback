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
    replace_config(dir.path(), "events", "absent");
    assert!(String::from_utf8_lossy(&replay(dir.path()).stderr).contains("DuckDB query failed"));
}

#[test]
#[cfg(unix)]
fn protocol_failures_never_report_completion() {
    let dir = fixture("create table events as select 1 seq, 'select 1' sql");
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
        configure_worker(dir.path(), script);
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
fn offline_check_validates_batches_order_and_session_mode() {
    let dir = fixture(
        "create table events as select 's' sess_id,'stmt' statement,'tx' trx_id,* from (values (1,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,2)}'),(2,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,3)}'),(3,'select ?')) e(seq,sql)",
    );
    let path = dir.path();
    replace_config(path, "[executor]", "[executor]\ndriver_path='absent'");
    let check = || invoke(path, &["--check"]);
    let out = check();
    assert!(out.status.success(), "{:?}", out.stderr);
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .contains("1 records, 2 executions, 1 identified")
    );
    assert!(!path.join("out.db").exists());
    let sql = |stmt| {
        assert!(
            Command::new("duckdb")
                .arg(path.join("input.duckdb"))
                .args(["-c", stmt])
                .status()
                .unwrap()
                .success()
        )
    };
    sql("insert into events values ('s','other','tx',4,'select ?')");
    assert!(String::from_utf8_lossy(&check().stderr).contains("missing PARAMS"));
    sql("update events set seq=1 where seq=4");
    assert!(String::from_utf8_lossy(&check().stderr).contains("duplicate order key"));
    sql("delete from events; insert into events values(NULL,NULL,NULL,1,'select 1')");
    assert!(String::from_utf8_lossy(&check().stdout).contains("1 records without session id"));
    set_options(path, "session_mode='source'");
    assert!(String::from_utf8_lossy(&check().stderr).contains("requires sess_id"));
}

#[test]
fn source_sessions_preserve_transactions_and_journal_location() {
    // SQLite permits only one writer. B starts its transaction while A is open.
    let dir = fixture(
        "create table events as select 'file' src,0 ep,* from (values (1,'A','create table observed(v)'),(2,'A','begin'),(3,'A','insert into observed values(1)'),(4,'B','begin'),(5,'A','rollback'),(6,'B','insert into observed values(2)'),(7,'B','commit')) t(seq,sess_id,sql)",
    );
    let p = dir.path();
    replace_config(p, "[source]", "[source]\nfile_column='src'");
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
    let events = read_events(&p.join("journal"));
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
#[cfg(unix)]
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
    let modes: Vec<_> = read_events(&dir.path().join("events.jsonl"))
        .into_iter()
        .filter(|v| v["status"] == "acknowledged")
        .map(|v| v["source_auto_commit"].as_bool().unwrap())
        .collect();
    assert_eq!(modes, [true, true, true, false, true, true]);
}

#[test]
fn omitted_lobs_preserve_type_and_audit_every_dependent_batch_group() {
    let dir = fixture(
        r#"create table events as select 's' sess_id, 'p' statement, 0 trx_id, * from (values
    (1,'create table t(b blob, c text, n text, v text)'),
    (2,$$PARAMS(SEQNO, TYPE, DATA)={(0,BLOB, ),(1,CLOB, ),(2,TEXT,NULL),(3,TEXT,'inner IN (''a'') and 'b'')}$$),
    (3,$$PARAMS(SEQNO, TYPE, DATA)={(0,IMAGE, ),(1,NCLOB, ),(2,CLOB,NULL),(3,TEXT,'ok')}$$),
    (4,'insert into t values(?,?,?,?)'),
    (5,'create table verified as select typeof(b) b, length(b) n, c, n is null z, v from t')
    ) r(seq,sql)"#,
    );
    let path = dir.path();
    let checked = invoke(path, &["--check", "--report", "check.jsonl"]);
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
    assert!(String::from_utf8_lossy(&checked.stdout).contains("4 omitted LOB values"));
    assert!(replay(path).status.success());
    let verify = Command::new(if cfg!(windows) {"python"} else {"python3"}).args(["-c",
        "import sqlite3,sys; rows=sqlite3.connect(sys.argv[1]).execute('select * from verified order by rowid').fetchall(); assert rows==[('blob',0,'',1,\"inner IN (''a'') and 'b'\"),('blob',0,'',1,'ok')],rows"]).arg(path.join("out.db")).status().unwrap();
    assert!(verify.success());
    replace_config(path, "[source]", "[source]\nomitted_lob='error'");
    let checked = invoke(path, &["--check", "--report", "strict.jsonl"]);
    assert!(!checked.status.success());
    let events = read_events(&path.join("strict.jsonl"));
    assert_eq!(
        events[0]["omitted_lobs"],
        serde_json::json!([[0, "BLOB"], [1, "CLOB"]])
    );
    assert_eq!(
        events[2]["unavailable_groups"],
        serde_json::json!([[1, 2], [2, 3]])
    );
    assert_eq!(events.last().unwrap()["input_errors"], 3);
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

#[test]
fn regression_null_file_column_is_a_row_error() {
    let dir = fixture(
        "create table events as select * from (values
        (1,NULL,'select 1'), (2,'valid','select 2')) e(seq,src,sql)",
    );
    replace_config(dir.path(), "[source]", "[source]\nfile_column='src'");
    let out = invoke(dir.path(), &["--check", "--report", "check.jsonl"]);
    assert!(!out.status.success());
    let events = read_events(&dir.path().join("check.jsonl"));
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["status"], "input_error");
    assert_eq!(events[0]["reason"], "NULL source.file_column");
    assert_eq!(events[0]["location"]["input_row"], 1);
    assert_eq!(events[1]["status"], "check_finished");
    assert_eq!(events[1]["input_errors"], 1);
    assert_eq!(events[1]["valid_executions"], 1);
    let out = replay(dir.path());
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("NULL source.file_column"));
    assert!(!dir.path().join("out.db").exists());
}

#[test]
fn check_and_replay_share_row_validation_and_group_counts() {
    let dir = fixture(
        "create table events as select 's' sess_id, 'stmt' statement, 0 trx_id, * from (values
        (1,'create table observed(v int)'),
        (2,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,4)}'),
        (3,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,4)}'),
        (4,'insert into observed values(?)'),
        (5,'select ' || chr(0) || '1'),
        (6,'insert into observed values(7)')) r(seq,sql)",
    );
    let p = dir.path();
    let check = invoke(p, &["--check", "--report", "audit"]);
    assert_eq!(check.status.code(), Some(1));
    assert!(!p.join("out.db").exists());
    let audit = read_events(&p.join("audit"));
    assert_eq!(audit.len(), 2);
    assert_eq!(audit[0]["reason"], "SQL contains a NUL byte");
    assert_eq!(audit[0]["location"]["input_row"], 5);
    assert_eq!(
        audit[1],
        serde_json::json!({
            "status": "check_finished", "valid_records": 3, "valid_executions": 4,
            "input_errors": 1, "empty_lob_values": 0
        })
    );

    let result = invoke(p, &["--report", "journal"]);
    assert_eq!(result.status.code(), Some(1));
    assert_eq!(observed_values(p), "[4, 4]");
    let journal = read_events(&p.join("journal"));
    assert_eq!(journal.len(), 8);
    assert_eq!(journal[6]["status"], "acknowledged");
    assert_eq!(journal[6]["record"], 2);
    assert_eq!(journal[6]["group"], 2);
    assert_eq!(journal[6]["groups"], 2);
    assert_eq!(journal[7]["status"], "incomplete");
    assert!(
        journal[7]["error"]
            .as_str()
            .unwrap()
            .contains("input row 5, 2 acknowledged")
    );
}

#[test]
fn source_session_includes_file_and_endpoint() {
    let dir = fixture(
        "create table events as select 'same' sess_id, * from (values
        (1,'a',1,'create temp table t(v int check(v=1))'),
        (2,'b',1,'create temp table t(v int check(v=2))'),
        (3,'a',2,'create temp table t(v int check(v=3))'),
        (4,'a',2,'insert into t values(3)'),
        (5,'a',1,'insert into t values(1)'),
        (6,'b',1,'insert into t values(2)')) r(seq,src,ep,sql)",
    );
    let p = dir.path();
    replace_config(p, "[source]", "[source]\nfile_column='src'");
    set_options(p, "session_mode='source'");
    let checked = invoke(p, &["--check"]);
    assert!(String::from_utf8_lossy(&checked.stdout).contains("3 identified source sessions"));
    let result = invoke(p, &["--log-level", "info"]);
    let log = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success(), "{log}");
    assert_eq!(log.matches("loaded driver:").count(), 3);
}

#[test]
#[cfg(unix)]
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
