"""Instrument the Go worker and exercise plugin ABI errors in separate processes."""

from pathlib import Path
import subprocess
import sys
import tempfile
from protocol import transactions, run
from sqlite_transactions import check_transactions

root = Path.cwd()


def go(*args, cwd):
    subprocess.run(["go", *args], cwd=cwd, check=True)


with tempfile.TemporaryDirectory() as tmp:
    base = Path(tmp)
    profiles = base / "profiles"
    profiles.mkdir()
    worker = base / "worker"
    go("build", "-cover", "-o", worker, ".", cwd=root / "executors" / "go")
    env = {"GOCOVERDIR": str(profiles), "PLAYBACK_CONNECTION": ":memory:"}
    plugin = base / "driver.so"
    env["PLAYBACK_DRIVER"] = str(plugin)
    run([worker], env=env, error="plugin.Open")
    go("mod", "init", "example.com/testadapter", cwd=base)
    go("get", "github.com/mattn/go-sqlite3@v1.14.32", cwd=base)
    prelude = 'package main\nimport ("database/sql"; "errors"; _ "github.com/mattn/go-sqlite3")\nvar _ = sql.Open\nvar _ = errors.New\n'
    factory = 'func Open(dsn string)(*sql.DB,error){return sql.Open("sqlite3",dsn)}\n'
    version = 'var Version="fixture"\n'
    for body, error in [
        ("", "Open"),
        ("var Open=1", "incompatible signature"),
        (factory, "Version"),
        (factory + "var Version=1", "string variable"),
        (
            version
            + 'func Open(string)(*sql.DB,error){return nil,errors.New("fixture open error")}',
            "fixture open error",
        ),
        (factory + version, None),
    ]:
        (base / "main.go").write_text(prelude + body)
        go("build", "-buildmode=plugin", "-o", plugin, ".", cwd=base)
        run([worker], env=env, error=error)
    run(
        [worker],
        env={**env, "PLAYBACK_CONNECTION": "/nonexistent-parent/file.db"},
        error="open",
    )
    for suffix, error in [("", "empty parameter"), ("Szz", "hex"), ("Z", "invalid parameter")]:
        run([worker], env=env, raw="73656c656374203f\t" + suffix + "\n", error=error)
    for sql in ("", "select 1\0select 2"):
        run([worker], env=env, raw="A:" + sql.encode().hex() + "\n", error="invalid SQL frame")
    transactions([worker], env)
    check_transactions([worker], "go", env)
    # Exercise an actual transition with an open transaction and rollback on failure.
    run([worker], ["", ""], env, raw="M:" + "create table switching(n int)".encode().hex()
        + "\nA:" + "insert into switching values(1)".encode().hex() + "\n")
    run([worker], env=env, raw="M:" + "bad SQL".encode().hex() + "\n", error="syntax")
    run([worker], env=env, raw="xyz\n", error="hex")
    run([worker], env=env, raw="61", error="EOF")
    run([worker], ["bad SQL"], env, error="syntax")
    report = base / "go.out"
    go("tool", "covdata", "textfmt", "-i", profiles, "-o", report, cwd=root / "executors" / "go")
    subprocess.run(
        [sys.executable, "tests/coverage/check.py", "go", report], check=True
    )
