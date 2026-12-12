"""Verify persisted rows through a second connection after transaction mode changes."""
import json
from pathlib import Path
import sqlite3
import sys
import tempfile

from protocol import run


def check_transactions(command, interface, env=None, **options):
    with tempfile.TemporaryDirectory() as tmp:
        db = Path(tmp) / "observed.db"
        target = str(db)
        if interface == "csharp":
            target = f"Data Source={db}"
        elif interface == "python":
            target = json.dumps({"database": str(db), **options})
        actions = [
            ("A:", "create table t(v int)"),
            ("M:", "insert into t values(0)"),
            ("R:", "rollback"),
            ("R:", "rollback"),
            ("M:", "insert into t values(1)"),
            ("C:", "commit"),
            ("", "insert into t values(2)"),
            ("R:", "rollback"),
            ("", "insert into t values(3)"),
            ("R:", "rollback"),
            ("M:", "insert into t values(4)"),
            ("A:", "vacuum"),
        ]
        if interface == "python":
            actions.extend([
                ("R:", "rollback"),
                ("", "begin"),
                ("", "insert into t values(5)"),
                ("R:", "rollback"),
                ("M:", "/* trace */ BEGIN IMMEDIATE"),
                ("M:", "insert into t values(8)"),
                ("R:", "rollback"),
                ("M:", "begin exclusive"),
                ("", "insert into t values(9)"),
                ("C:", "commit"),
                ("M:", "/* trace */ with x(v) as (select 6) insert into t select v from x"),
                ("R:", "rollback"),
                ("", "with x(v) as (select 7) insert into t select v from x"),
                ("R:", "rollback"),
            ])
        payload = "".join(mode + sql.encode().hex() + "\n" for mode, sql in actions)
        run(command, actions, {**(env or {}), "PLAYBACK_CONNECTION": target}, raw=payload)
        if interface == "python":
            # An actual nested BEGIN must fail instead of discarding prior work.
            nested = ["insert into t values(10)", "begin immediate"]
            run(command, env={**(env or {}), "PLAYBACK_CONNECTION": target},
                raw="".join("M:" + sql.encode().hex() + "\n" for sql in nested),
                error="within a transaction")
        with sqlite3.connect(db) as observer:
            expected = [(1,), (4,)]
            if interface == "python":
                expected.append((9,))
            assert observer.execute("select v from t order by v").fetchall() == expected


if __name__ == "__main__":
    check_transactions(sys.argv[2:], sys.argv[1])
    if sys.argv[1] == "python" and hasattr(sqlite3.Connection, "autocommit"):
        check_transactions(sys.argv[2:], "python", autocommit=True)
        check_transactions(sys.argv[2:], "python", autocommit=False)
