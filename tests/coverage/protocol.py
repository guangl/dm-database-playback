"""Drive actual executor entry points. Each process gets one isolated DB session."""

import os
import subprocess
import sys

STATEMENTS = [
    "create table t(x int)",
    ("insert into t values(CAST(? AS INTEGER))", ["S3432"]),
    "insert into t values(42)",
    "create table result(n int check(n=2))",
    "insert into result select count(*) from t",
    "create table bound_values(v varchar(40) check(v='O''Brien'), n int check(n is null), b varbinary(10))",
    ("insert into bound_values values(?,?,?)", ["S4f27427269656e", "N", "B00ff"]),
    "create table empty_values(b varbinary(10) not null check(length(b)=0), v varchar(10) not null check(length(v)=0), n int check(n is null))",
    ("insert into empty_values values(?,?,?)", ["B", "S", "N"]),
]


def run(command, statements=STATEMENTS, env=None, error=None, raw=None):
    def frame(statement):
        if isinstance(statement, str):
            return statement.encode().hex()
        sql, args = statement
        if (env or os.environ).get("PLAYBACK_PROVIDER_TYPE", "").endswith("SqliteConnection"):
            for i in range(len(args)):
                sql = sql.replace("?", f":p{i+1}", 1)
        return "\t".join([sql.encode().hex(), *args])

    payload = (
        raw if raw is not None else "".join(frame(s) + "\n" for s in statements)
    )
    p = subprocess.run(
        command,
        input=payload,
        text=True,
        capture_output=True,
        env={**os.environ, **(env or {})},
        timeout=60,
    )
    if error is not None:
        assert p.returncode != 0 and error in p.stderr, (
            p.returncode,
            p.stdout,
            p.stderr,
        )
    else:
        assert p.returncode == 0, (p.stdout, p.stderr)
        lines = p.stdout.splitlines()
        assert lines[0].startswith("READY ") and lines[1:] == ["OK"] * len(
            statements
        ), lines


def invalid_mode_change(command, env=None, error="invalid parameter frame"):
    # Enabling auto-commit before decoding the invalid field would persist row 1.
    payload = (
        "A:" + "create table pending(v int)".encode().hex() + "\n"
        "M:" + "insert into pending values(1)".encode().hex() + "\n"
        "A:" + "select ?".encode().hex() + "\tZ\n"
    )
    run(command, env=env, raw=payload, error=error)


def transactions(command, env=None):
    actions = [
        ("A", "create table mode_values(n int)"),
        ("M", "insert into mode_values values(1)"),
        ("R", "rollback"),
        ("A", "insert into mode_values values(2)"),
        ("M", "insert into mode_values values(3)"),
        ("C", "commit"),
        ("A", "create table mode_check(n int check(n=5))"),
        ("A", "insert into mode_check select sum(n) from mode_values"),
    ]
    payload = "".join(mode + ":" + sql.encode().hex() + "\n" for mode,sql in actions)
    run(command, actions, env, raw=payload)


if __name__ == "__main__":
    run(sys.argv[1:])
    transactions(sys.argv[1:])
    run(sys.argv[1:], raw="A:00\n", error="invalid SQL frame")
    invalid = "A:" + "select ?".encode().hex() + "\tZ\n"
    run(sys.argv[1:], raw=invalid, error="invalid parameter frame")
