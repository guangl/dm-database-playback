import importlib
import json
import os
from pathlib import Path
import re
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
sqlite = sys.modules.get("sqlite3")
is_sqlite = sqlite is not None and isinstance(conn, sqlite.Connection)
legacy_sqlite = is_sqlite and getattr(conn, "autocommit", -1) == -1
begin = re.compile(r"(?:\s|;|--[^\r\n]*(?:[\r\n]|$)|/\*.*?\*/)*BEGIN\b", re.I | re.S)
version = sqlite.sqlite_version if module is sqlite else getattr(module, "__version__", "")
identity = f"{name} {source} {version}"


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


def set_auto_commit(auto):
    if hasattr(conn, "autoCommit"):
        conn.autoCommit = auto
    elif legacy_sqlite:
        conn.isolation_level = None if auto else ""
    elif hasattr(conn, "autocommit"):
        conn.autocommit = auto
    elif hasattr(conn, "isolation_level"):
        conn.isolation_level = None if auto else ""
    else:
        raise TypeError("driver has no auto-commit property")


def dispatch(line, manual):
    mode = None
    if line[1:2] == ":":
        mode, line = line[0], line[2:]
    query, *fields = line.rstrip("\r\n").split("\t")
    sql = bytes.fromhex(query).decode("utf-8")
    params = tuple(map(parameter, fields))
    if mode in ("A", "M"):
        manual = mode == "M"
        set_auto_commit(not manual)
    if is_sqlite and mode in ("C", "R"):
        # sqlite3 autocommit=True ignores commit()/rollback() on explicit BEGIN.
        if getattr(conn, "autocommit", None) is True and conn.in_transaction:
            execute("COMMIT" if mode == "C" else "ROLLBACK", ())
        elif mode == "C":
            conn.commit()
        else:
            conn.rollback()
    else:
        # Legacy sqlite3 only starts implicit transactions for simple DML.
        if legacy_sqlite and manual and not conn.in_transaction and not begin.match(sql):
            execute("BEGIN", ())
        execute(sql, params)
    return manual


try:
    print("READY", identity, flush=True)
    manual = False
    for line in sys.stdin:
        manual = dispatch(line, manual)
        print("OK", flush=True)
finally:
    conn.close()
