"""Verify persisted rows through a second connection after transaction mode changes."""
import json
from pathlib import Path
import sqlite3
import sys
import tempfile

from protocol import invalid_mode_change, run


def sqlite_env(db, interface, env):
    target = str(db)
    if interface == "csharp":
        target = f"Data Source={db}"
    elif interface == "python":
        target = json.dumps({"database": str(db), "autocommit": True})
    elif interface == "nodejs":
        target = json.dumps({"database": str(db)})
    elif interface == "odbc":
        target = f"Driver=SQLite3;Database={db}"
    return {**(env or {}), "PLAYBACK_CONNECTION": target}


def check_invalid_mode_change(command, interface, env=None):
    with tempfile.TemporaryDirectory() as tmp:
        db = Path(tmp) / "pending.db"
        error = "invalid SQL frame" if interface == "odbc" else "invalid parameter frame"
        invalid_mode_change(command, sqlite_env(db, interface, env), error)
        with sqlite3.connect(db) as observer:
            assert observer.execute("select count(*) from pending").fetchone() == (0,)


def check_transactions(command, interface, env=None):
    check_invalid_mode_change(command, interface, env)
    with tempfile.TemporaryDirectory() as tmp:
        db = Path(tmp) / "observed.db"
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
        payload = "".join(mode + sql.encode().hex() + "\n" for mode, sql in actions)
        run(command, actions, sqlite_env(db, interface, env), raw=payload)
        with sqlite3.connect(db) as observer:
            assert observer.execute("select v from t order by v").fetchall() == [(1,), (4,)]


if __name__ == "__main__":
    check_transactions(sys.argv[2:], sys.argv[1])
