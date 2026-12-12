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
    let config = dir.path().join("run.toml");
    fs::write(
        &config,
        fs::read_to_string(&config)
            .unwrap()
            .replace("[source]", "[source]\nfile_column='source_log'"),
    )
    .unwrap();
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
    let file = path.join("run.toml");
    fs::write(
        &file,
        fs::read_to_string(&file)
            .unwrap()
            .replace("[executor]", "[executor]\ndriver_path='absent'"),
    )
    .unwrap();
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
#[cfg(unix)]
fn deadlines_leave_incomplete_journal() {
    use std::os::unix::fs::PermissionsExt;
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
    let config = path.join("run.toml");
    fs::write(
        &config,
        fs::read_to_string(&config)
            .unwrap()
            .replace("[source]", "[source]\nomitted_lob='error'"),
    )
    .unwrap();
    let checked = invoke(path, &["--check", "--report", "strict.jsonl"]);
    assert!(!checked.status.success());
    let events: Vec<serde_json::Value> = fs::read_to_string(path.join("strict.jsonl"))
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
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
    let config = dir.path().join("run.toml");
    fs::write(
        &config,
        fs::read_to_string(&config)
            .unwrap()
            .replace("[source]", "[source]\nfile_column='src'"),
    )
    .unwrap();
    let out = invoke(dir.path(), &["--check", "--report", "check.jsonl"]);
    assert!(!out.status.success());
    let report = fs::read_to_string(dir.path().join("check.jsonl")).unwrap();
    let events: Vec<serde_json::Value> = report
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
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
fn transaction_trivia_and_repeated_completion_preserve_rows() {
    let dir = fixture(
        "create table events as select * from (values
        (1,0,'create table observed(v int)'),
        (2,7,'insert into observed values(1)'),
        (3,0,'-- trace' || chr(13) || 'rollback'),
        (4,8,'insert into observed values(2)'),
        (5,0,chr(65279) || ' /* trace */ ; ROLLBACK'),
        (6,0,'rollback'),
        (7,9,'insert into observed values(3)'),
        (8,9,'savepoint partial'),
        (9,9,'insert into observed values(4)'),
        (10,0,'-- trace' || chr(13) || 'rollback to partial'),
        (11,0,'-- trace' || chr(13) || chr(10) || 'commit work;'),
        (12,0,'commit')) e(seq,trx_id,sql)",
    );
    let out = replay(dir.path());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(observed_values(dir.path()), "[3]");
}

#[test]
fn full_check_continues_past_non_string_fields() {
    let dir = fixture(
        r#"create table events as select 's' sess_id, 7 trx_id, seq,
        raw_sql::json as sql, raw_tag::json as tag from (values
        (1,'"select 1"',NULL),(2,'123',NULL),(3,'"select 3"','false'),
        (4,'""',NULL),(5,'"select 5"',NULL)) e(seq,raw_sql,raw_tag)"#,
    );
    let out = invoke(dir.path(), &["--check", "--report", "check.jsonl"]);
    assert!(!out.status.success());
    let events: Vec<serde_json::Value> = fs::read_to_string(dir.path().join("check.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(events.len(), 4, "{events:?}");
    for (event, row) in events.iter().zip(2..=4) {
        assert_eq!(event["status"], "input_error");
        assert_eq!(event["location"]["input_row"], row);
        assert_eq!(event["location"]["sort_key"][0], row);
        assert_eq!(event["location"]["sess_id"], "s");
        assert_eq!(event["location"]["trx_id"], "7");
    }
    assert_eq!(events[3]["status"], "check_finished");
    assert_eq!(events[3]["input_errors"], 3);
    assert_eq!(events[3]["valid_executions"], 2);
    for out in [invoke(dir.path(), &["--check"]), replay(dir.path())] {
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("input row 2"));
    }
}

#[test]
fn manual_cte_writes_rollback_even_after_completion() {
    let dir = fixture(
        "create table events as select * from (values
        (1,0,'create table observed(v int)'),
        (2,7,'with x(v) as (select 42) insert into observed select v from x'),
        (3,0,'rollback'),
        (4,NULL,'/* trace */ with x(v) as (select 43) insert into observed select v from x'),
        (5,0,'rollback'),
        (6,8,'/* trace */ BEGIN IMMEDIATE'),
        (7,8,'insert into observed values(7)'),
        (8,0,'commit')) e(seq,trx_id,sql)",
    );
    let out = replay(dir.path());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(observed_values(dir.path()), "[7]");
}

#[test]
fn rollback_to_preserves_quoted_savepoint_across_cr_comments() {
    let dir = fixture(
        r#"create table events as select * from (values
        (1,0,'create table observed(v int)'),
        (2,7,'insert into observed values(1)'),
        (3,7,'savepoint "s--' || chr(13) || 'x"'),
        (4,7,'insert into observed values(2)'),
        (5,0,'rollback -- trace' || chr(13) || ' to -- name' || chr(13) || ' "s--' || chr(13) || 'x"'),
        (6,0,'commit')) e(seq,trx_id,sql)"#,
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
fn malformed_params_tag_marks_dependent_groups_until_rebinding() {
    let dir = fixture(
        "create table events as select 's' sess_id, 1 statement, seq, trx_id, sql,
        raw_tag::json as tag from (values
        (1,0,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,1)}',NULL),
        (2,0,'select ?',NULL),
        (3,7,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,2)}','123'),
        (4,0,'select ?',NULL),
        (5,0,'select ?',NULL),
        (6,0,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,3)}',NULL),
        (7,0,'select ?',NULL)) e(seq,trx_id,sql,raw_tag)",
    );
    let out = invoke(dir.path(), &["--check", "--report", "check.jsonl"]);
    assert!(!out.status.success());
    let events: Vec<serde_json::Value> = fs::read_to_string(dir.path().join("check.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(events.len(), 4, "{events:?}");
    assert_eq!(events[0]["location"]["input_row"], 3);
    for (event, row) in events[1..3].iter().zip(4..=5) {
        assert_eq!(event["location"]["input_row"], row);
        assert_eq!(event["unavailable_groups"], serde_json::json!([[1, 3]]));
    }
    assert_eq!(events[3]["input_errors"], 3);
    assert_eq!(events[3]["valid_executions"], 2);
}

#[test]
fn cr_comments_do_not_hide_writes_or_change_literal_data() {
    let dir = fixture(
        "create table events as select 's' sess_id, 1 statement, 0 trx_id, * from (values
        (1,'create table observed(v text)'),
        (2,'-- trace' || chr(13) || 'insert into observed values(''a--' || chr(13) || 'b'')'),
        (3,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,42)}'),
        (4,'insert into observed -- trace' || chr(13) || ' values(?)')) e(seq,sql)",
    );
    let out = replay(dir.path());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(observed_values(dir.path()), r"['a--\rb', '42']");
}

#[test]
fn malformed_execution_tag_consumes_only_its_pending_batch() {
    let dir = fixture(
        "create table events as select 's' sess_id, 1 statement, seq, trx_id, sql,
        raw_tag::json as tag from (values
        (1,7,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,1)}',NULL),
        (2,0,'select ?','123'),
        (3,0,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,2)}',NULL),
        (4,0,'select ?',NULL),
        (5,8,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,3)}',NULL),
        (6,8,'select ?','123'),
        (7,8,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,4)}',NULL),
        (8,8,'select ?',NULL),
        (9,0,'select ?',NULL)) e(seq,trx_id,sql,raw_tag)",
    );
    let out = invoke(dir.path(), &["--check", "--report", "check.jsonl"]);
    assert!(!out.status.success());
    let report = fs::read_to_string(dir.path().join("check.jsonl")).unwrap();
    let events: Vec<serde_json::Value> = report
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(events.len(), 3, "{events:?}");
    for (event, row) in events.iter().zip([2, 6]) {
        assert_eq!(event["location"]["input_row"], row);
        assert_eq!(event["reason"], "expected a string tag");
    }
    assert_eq!(events[2]["valid_records"], 3);
    assert_eq!(events[2]["valid_executions"], 3);
}
