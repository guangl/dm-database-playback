import importlib
import json
import os
from pathlib import Path
import sys

target = os.environ["PLAYBACK_CONNECTION"]
driver = os.environ.get("PLAYBACK_DRIVER")
if driver:
    sys.path.insert(0, driver)
name = os.environ["PLAYBACK_MODULE"] or "dmPython"
module = importlib.import_module(name)
source = Path(module.__file__).resolve()
if driver and not source.is_relative_to(Path(driver).resolve()):
    raise ImportError(f"{name} resolved outside configured directory: {source}")
args = json.loads(target)
conn = module.connect(**args)
identity = f"{name} {source} {getattr(module, '__version__', '')}"

def parameter(field):
    if field == "N":
        return None
    data = bytes.fromhex(field[1:])
    if field.startswith("B"):
        return data
    if field.startswith("S"):
        return data.decode("utf-8")
    raise ValueError("invalid parameter frame")

def execute(sql, params):
    cursor = conn.cursor()
    try:
        if params:
            cursor.execute(sql, params)
        else:
            cursor.execute(sql)
    finally:
        cursor.close()

try:
    print("READY", identity, flush=True)
    for line in sys.stdin:
        if line[1:2] == ":":
            mode, line = line[0], line[2:]
            if mode in ("A", "M"):
                auto = mode == "A"
                if hasattr(conn, "autoCommit"):
                    conn.autoCommit = auto
                elif hasattr(conn, "isolation_level"):  # sqlite3 DB-API
                    conn.isolation_level = None if auto else ""
                elif hasattr(conn, "autocommit"):
                    conn.autocommit = auto
                else:
                    raise TypeError("driver has no auto-commit property")
        sql, *fields = line.rstrip("\r\n").split("\t")
        execute(bytes.fromhex(sql).decode("utf-8"), tuple(map(parameter, fields)))
        print("OK", flush=True)
finally:
    conn.close()
