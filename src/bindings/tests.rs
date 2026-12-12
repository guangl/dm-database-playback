use super::*;
use crate::config::Interface;

fn row(sql: &str, scope: &str) -> Record {
    Record {
        sql: Some(sql.into()),
        tag: None,
        key: BindingKey {
            session: SourceSession {
                sess_id: Some("a".into()),
                ep: None,
                scope: Some(scope.into()),
            },
            trx_id: Some("1".into()),
            statement: Some("s".into()),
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
    b.execution(
        row(
            "PARAMS(SEQNO, TYPE, DATA)={(0,VARCHAR,'x'),(1,INT,42)}",
            "a",
        ),
        1,
    )
    .unwrap();
    for (scope, sql) in [
        ("b", "select ?"),
        ("a", "select ?"),
        ("a", "select :0"),
        ("a", "select :1,?"),
    ] {
        assert!(b.execution(row(sql, scope), 2).is_err());
    }
    let execution = b
        .execution(row(r#"select :2,:1 as "?", ':8',:2"#, "a"), 3)
        .unwrap()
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
        assert!(
            bindings
                .execution(row(&sql, "a"), i as u64 + 1)
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(bindings.empty_lob_values, 2);
    let query = "select ?,?,?";
    let batch = bindings.execution(row(query, "a"), 3).unwrap().unwrap();
    assert_eq!(batch.group_count(), 2);
    let args = "\tSE4B8AD\tBaB\tS4E554C4C";
    assert_eq!(
        batch.frames(Interface::Python).collect::<Vec<_>>(),
        [expected(query, "\tS\tB\tN"), expected(query, args)]
    );
    let repeated = bindings.execution(row(query, "a"), 4).unwrap().unwrap();
    assert_eq!(repeated.group_count(), 1);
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
    assert!(bindings.execution(row(missing, "a"), 1).is_err());
    bindings.execution(row(valid, "a"), 2).unwrap();
    assert!(bindings.execution(row(missing, "a"), 3).is_err());
    for (input_row, expected) in [(4, vec![(1, 1), (3, 3)]), (5, vec![(1, 3)])] {
        let error = bindings
            .execution(row("select ?", "a"), input_row)
            .err()
            .unwrap();
        assert_eq!(
            error.downcast_ref::<UnavailableGroups>().unwrap().0,
            expected
        );
    }
    bindings.execution(row(valid, "a"), 6).unwrap();
    assert_eq!(
        bindings
            .execution(row("select ?", "a"), 7)
            .unwrap()
            .unwrap()
            .group_count(),
        1
    );
}
