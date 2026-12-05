"""Run the same playback CLI transaction and binding sample with two real DM8 JDBC drivers."""
import argparse
import json
from pathlib import Path
import secrets
import subprocess
import tempfile


def run_driver(binary, driver, work):
    table = "PB_" + secrets.token_hex(8).upper()
    oracle = ["java", "-cp", str(driver), str(Path(__file__).with_name("Verify.java").resolve())]

    def verify(action):
        return subprocess.check_output([*oracle, action, table], text=True).strip()

    db = work / "input.duckdb"
    subprocess.run(["duckdb", str(db), "-c", f"""
        create table events as select 1 statement, * from (values
        (0,0,'A','insert into {table}(k) values(0)'),
        (1,11,'A','insert into {table}(k) values(1)'),
        (2,12,'B','PARAMS(SEQNO, TYPE, DATA)={{(0,INT,2),(1,VARCHAR,NULL),(2,BLOB,0x00FF)}}'),
        (3,12,'B','PARAMS(SEQNO, TYPE, DATA)={{(0,INT,2),(1,VARCHAR,NULL),(2,BLOB,0x00FF)}}'),
        (4,12,'B','insert into {table}(k,v,b) values(?,?,?)'),
        (5,0,'A','rollback'),(6,12,'B','commit'),
        (7,19,'A','PARAMS(SEQNO, TYPE, DATA)={{(0,INT,4)}}'),
        (8,0,'A','insert into {table}(k) values(?)'),
        (9,20,'A','insert into {table}(k) values(9)'),(10,20,'A','rollback'),
        (11,0,'A','PARAMS(SEQNO, TYPE, DATA)={{(0,INT,5),(1,BLOB, ),(2,CLOB, )}}'),
        (12,0,'A','insert into {table}(k,lb,lc) values(?,?,?)'),
        (13,0,'A','PARAMS(SEQNO, TYPE, DATA)={{(0,INT,6),(1,BLOB,NULL),(2,CLOB,NULL)}}'),
        (14,0,'A','insert into {table}(k,lb,lc) values(?,?,?)')) t(seq,trx_id,sess_id,sql)
    """], check=True)
    config = work / "replay.toml"

    def configure(jar):
        config.write_text(f'''[source]
database="input.duckdb"
table="events"
order_by=["seq"]
[executor]
interface="jdbc"
driver_path={json.dumps(str(jar))}
[target]
connection_env="DM_REPLAY_CONNECTION"
user_env="DM_REPLAY_USER"
password_env="DM_REPLAY_PASSWORD"
[replay]
session_mode="source"
auto_commit=true
connect_timeout_ms=30000
statement_timeout_ms=15000
''', encoding="utf-8")

    cmd = [binary, "--config", str(config)]
    configure(work / "missing.jar")
    subprocess.run([*cmd, "--check"], check=True)
    missing = subprocess.run(cmd, capture_output=True, text=True)
    assert missing.returncode and "missing.jar" in missing.stderr, missing
    configure(driver)
    verify("create")
    try:
        out = subprocess.run(cmd, text=True, capture_output=True, check=True)
        assert out.stdout.strip() == "completed: 10 records (11 executions)", out.stdout
        version = verify("verify")
        assert version and version in out.stderr and str(driver) in out.stderr, out.stderr
        print(f"{driver.name}: {version}; 10 records, 11 executions, 6 persisted rows including empty and NULL LOBs", flush=True)
        return version
    finally:
        verify("drop")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("jars", nargs=2, type=Path)
    args = parser.parse_args()
    versions = set()
    for jar in args.jars:
        with tempfile.TemporaryDirectory() as directory:
            versions.add(run_driver(args.binary.resolve(), jar.resolve(strict=True), Path(directory)))
    if len(versions) != 2:
        raise SystemExit("expected two distinct JDBC metadata versions")
