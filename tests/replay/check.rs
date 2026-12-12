use super::{fixture, invoke, observed_values, read_events, replace_config, replay, set_options};
use std::{fs, process::Command};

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

fn audit(path: &std::path::Path) -> Vec<serde_json::Value> {
    let out = invoke(path, &["--check", "--report", "issues.jsonl"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(!path.join("out.db").exists());
    let report = fs::read_to_string(path.join("issues.jsonl")).unwrap();
    assert!(!report.contains("private_value"), "{report}");
    let events: Vec<serde_json::Value> = report
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        events.last().map(|event| &event["status"]),
        Some(&serde_json::json!("check_finished")),
        "{report}"
    );
    events
}

#[test]
fn audit_recovers_from_non_text_fields_and_blank_sql() {
    let dir = fixture(
        r#"create table events as select seq,sql::json as sql,tag::json as tag from (values
        (1, '42', NULL), (2, '"select 2"', '{"private_value":1}'),
        (3, '"   "', NULL), (4, '"select 4"', '"SEL"')) e(seq,sql,tag)"#,
    );
    let events = audit(dir.path());
    assert_eq!(events.len(), 4);
    for (i, event) in events[..3].iter().enumerate() {
        assert_eq!(event["location"]["input_row"], i + 1);
        assert_eq!(event["location"]["sort_key"], serde_json::json!([i + 1]));
    }
    assert_eq!(events[3]["valid_records"], 1);
    assert_eq!(events[3]["input_errors"], 3);
    let out = replay(dir.path());
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("input row 1, 0 acknowledged"));
    assert!(!dir.path().join("out.db").exists());
}

#[test]
fn audit_does_not_reuse_stale_bindings_after_invalid_input() {
    let dir = fixture(
        r#"create table events as select 's' sess_id, 'p' statement, 0 trx_id, tag::json as tag, seq, sql from (values
        (1,NULL,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,1)}'),
        (2,NULL,'select ?'),
        (3,'5','PARAMS(SEQNO, TYPE, DATA)={(0,INT,2)}'),
        (4,NULL,'select ?'),
        (5,NULL,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,3)}'),
        (6,NULL,'select ?'),
        (7,NULL,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,4)}'),
        (7,NULL,'select 7'),
        (8,NULL,'select ?')) e(seq,tag,sql)"#,
    );
    let events = audit(dir.path());
    assert_eq!(events[1]["unavailable_groups"], serde_json::json!([[1, 3]]));
    for event in &events[2..4] {
        assert_eq!(event["reason"], "duplicate order key");
        assert_eq!(event["location"]["sort_key"], serde_json::json!([7]));
    }
    // The tied rows have no defined order. Either may carry PARAMS.
    assert!(matches!(
        events[4]["unavailable_groups"][0][1].as_u64(),
        Some(7 | 8)
    ));
    assert_eq!(events[4]["unavailable_groups"][0][0], 1);
    assert_eq!(events[5]["input_errors"], 5);
    assert_eq!(events[5]["valid_executions"], 2);
}

#[test]
fn audit_does_not_merge_batches_across_an_invalid_placeholder() {
    let dir = fixture(
        "create table events as select 's' sess_id, 'p' statement, 10 trx_id, * from (values
        (1,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,1)}'),(2,'select :0'),
        (3,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,2)}'),(4,'select ?')) e(seq,sql)",
    );
    let events = audit(dir.path());
    assert_eq!(events[1]["input_errors"], 1);
    assert_eq!(events[1]["valid_executions"], 1);
}

#[test]
fn rejected_execution_still_ends_its_pending_batch() {
    let dir = fixture(
        "create table events as select 's' sess_id, 'p' statement, 10 trx_id, tag::json as tag, seq, sql from (values
        (1,NULL,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,1)}'),(2,'1','select ?'),
        (3,NULL,'PARAMS(SEQNO, TYPE, DATA)={(0,INT,2)}'),(4,NULL,'select ?')) e(seq,tag,sql)",
    );
    let events = audit(dir.path());
    assert_eq!(events[0]["location"]["input_row"], 2);
    assert_eq!(events[1]["valid_executions"], 1);
}

#[test]
fn nonfinite_fields_do_not_break_the_rest_of_the_audit() {
    for (column, expected) in [
        ("'NaN'::double sql", "invalid or null SQL"),
        (
            "'Infinity'::double tag, 'select 1' sql",
            "tag must be text or NULL",
        ),
    ] {
        let dir = fixture(&format!(
            "create table events as select seq, {column} from range(1, 3) r(seq)"
        ));
        let events = audit(dir.path());
        assert_eq!(events[0]["reason"], expected);
        assert_eq!(events[1]["location"]["sort_key"], serde_json::json!([2]));
        assert_eq!(events[2]["input_errors"], 2);
    }
}

#[test]
fn a_nonfinite_order_key_keeps_its_row_number_and_other_rows() {
    let dir = fixture(
        "create table events as select * from (values (1,'select 1'), ('NaN'::double,'select 2')) r(seq,sql)",
    );
    let events = audit(dir.path());
    assert_eq!(events[0]["location"]["input_row"], 2);
    assert_eq!(events[0]["reason"], "invalid JSON sort key");
    assert_eq!(events[1]["valid_records"], 1);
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
