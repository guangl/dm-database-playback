"""Check UTF-8 protocol text with a real DPI driver under two client encodings."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from uuid import uuid4


def execute(worker, env, sql, *text_params):
    fields = [sql.encode("utf-8").hex(), *("S" + p.encode("utf-8").hex() for p in text_params)]
    result = subprocess.run([worker], env=env, input="A:" + "\t".join(fields) + "\n",
                            text=True, stdout=subprocess.PIPE, check=True, timeout=30)
    assert result.stdout.splitlines()[-1] == "OK", result.stdout


def check(worker, config, encoding):
    (config / "dm_svc.conf").write_text(f"CHAR_CODE=({encoding})\n", encoding="ascii")
    env = {**os.environ, "DM_SVC_PATH": str(config)}
    table = "PB_ENC_" + uuid4().hex[:16].upper()
    execute(worker, env, f"create table {table}(v varchar(128), w varchar(128), verified int check(verified=1))")
    try:
        execute(worker, env, f"insert into {table}(v,w) values(?, '汉字')", "中文")
        # A separate connection compares database values against ASCII-only expectations.
        execute(worker, env, f"insert into {table}(verified) select count(*) from {table} "
                r"where v=unistr('\4E2D\6587') and w=unistr('\6C49\5B57')")
    finally:
        execute(worker, env, f"drop table {table}")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        for encoding in ("PG_UTF8", "PG_GBK"):
            check(sys.argv[1], Path(tmp), encoding)
            print(encoding, "passed")
