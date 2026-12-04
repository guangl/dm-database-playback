"""Drive actual executor entry points. Each process gets one isolated DB session."""

import os
import subprocess
import sys

STATEMENTS = [
    "create table t(x int)",
    "insert into t values(42)",
    "insert into t values(42)",
    "create table result(n int check(n=2))",
    "insert into result select count(*) from t",
]


def run(command, statements=STATEMENTS, env=None, error=None, raw=None):
    payload = (
        raw if raw is not None else "".join(s.encode().hex() + "\n" for s in statements)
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


if __name__ == "__main__":
    run(sys.argv[1:])
