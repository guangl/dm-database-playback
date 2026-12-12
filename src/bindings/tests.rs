use super::*;
use crate::config::Interface;

fn location(input_row: u64, scope: &str) -> Location {
    Location {
        input_row,
        statement: Some("s".into()),
        trx_id: Some("1".into()),
        sort_key: serde_json::json!([input_row]),
        session: SourceSession {
            sess_id: Some("a".into()),
            ep: None,
            scope: Some(scope.into()),
        },
    }
}

fn expected(query: &str, args: &str) -> String {
    let hex: String = query.bytes().map(|byte| format!("{byte:02X}")).collect();
    hex + args
}

#[test]
fn isolates_files_and_validates_slots() {
    let mut b = Bindings::default();
    b.push(
        &location(1, "a"),
        Ok("PARAMS(SEQNO, TYPE, DATA)={(0,VARCHAR,'x'),(1,INT,42)}"),
    )
    .unwrap();
    for (scope, sql) in [
        ("b", "select ?"),
        ("a", "select ?"),
        ("a", "select :0"),
        ("a", "select :1,?"),
    ] {
        assert!(b.bind(&location(2, scope), sql.into()).is_err());
    }
    let execution = b
        .bind(&location(3, "a"), r#"select :2,:1 as "?", ':8',:2"#.into())
        .unwrap();
    let args = "\tS3432\tS78\tS3432";
    for (interface, query) in [
        (
            Interface::Csharp,
            r#"select CAST(:p1 AS INT),:p2 as "?", ':8',CAST(:p3 AS INT)"#,
        ),
        (
            Interface::Jdbc,
            r#"select CAST(? AS INT),? as "?", ':8',CAST(? AS INT)"#,
        ),
    ] {
        assert_eq!(
            execution.frames(interface).next().unwrap(),
            expected(query, args)
        );
    }
}

#[test]
fn preserves_null_empty_and_unicode_in_each_group() {
    let mut bindings = Bindings::new(OmittedLob::Empty);
    for (i, values) in [
        "(0,CLOB,),(1,IMAGE,),(2,VARCHAR,NULL)",
        "(0,CLOB,'中'),(1,IMAGE,0xaB),(2,VARCHAR,'NULL')",
    ]
    .iter()
    .enumerate()
    {
        let sql = format!("PARAMS(SEQNO, TYPE, DATA)={{{values}}}");
        bindings
            .push(&location(i as u64 + 1, "a"), Ok(&sql))
            .unwrap();
    }
    assert_eq!(bindings.empty_lob_values, 2);
    let query = "select ?,?,?";
    let batch = bindings.bind(&location(3, "a"), query.into()).unwrap();
    assert_eq!(batch.count(), 2);
    let args = "\tSE4B8AD\tBaB\tS4E554C4C";
    assert_eq!(
        batch.frames(Interface::Python).collect::<Vec<_>>(),
        [expected(query, "\tS\tB\tN"), expected(query, args)]
    );
    let repeated = bindings.bind(&location(4, "a"), query.into()).unwrap();
    assert_eq!(repeated.count(), 1);
    assert_eq!(
        repeated.frames(Interface::Go).next().unwrap(),
        expected(query, args)
    );
}

#[test]
fn invalid_groups_keep_their_input_rows_until_replaced() {
    let mut bindings = Bindings::new(OmittedLob::Error);
    let missing = "PARAMS(SEQNO,TYPE,DATA)={(0,TEXT,)}";
    let valid = "PARAMS(SEQNO,TYPE,DATA)={(0,TEXT,'ok')}";
    assert!(bindings.push(&location(1, "a"), Ok(missing)).is_err());
    bindings.push(&location(2, "a"), Ok(valid)).unwrap();
    assert!(bindings.push(&location(3, "a"), Ok(missing)).is_err());
    for (input_row, expected) in [(4, vec![(1, 1), (3, 3)]), (5, vec![(1, 3)])] {
        let error = bindings
            .bind(&location(input_row, "a"), "select ?".into())
            .err()
            .unwrap();
        assert_eq!(
            error.downcast_ref::<UnavailableGroups>().unwrap().0,
            expected
        );
    }
    bindings.push(&location(6, "a"), Ok(valid)).unwrap();
    assert_eq!(
        bindings
            .bind(&location(7, "a"), "select ?".into())
            .unwrap()
            .count(),
        1
    );
}

#[test]
fn nul_in_sql_ends_its_own_batch_but_binary_zero_is_valid() {
    let mut bindings = Bindings::default();
    let params = "PARAMS(SEQNO,TYPE,DATA)={(0,BLOB,0x00)}";
    bindings.push(&location(1, "a"), Ok(params)).unwrap();
    let error = bindings
        .bind(&location(2, "a"), "select ?\0".into())
        .err()
        .unwrap();
    assert_eq!(error.to_string(), "SQL contains a NUL byte");
    bindings.push(&location(3, "a"), Ok(params)).unwrap();
    let next = bindings.bind(&location(4, "a"), "select ?".into()).unwrap();
    assert_eq!(
        next.frames(Interface::Dpi).collect::<Vec<_>>(),
        [expected("select ?", "\tB00")]
    );
}
