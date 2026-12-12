from binascii import unhexlify
from contextlib import closing
import importlib
import json
import os
from pathlib import Path
import sys


def load_driver():
    driver = os.environ.get("PLAYBACK_DRIVER")
    if driver:
        sys.path.insert(0, driver)
    name = os.environ["PLAYBACK_MODULE"] or "dmPython"
    module = importlib.import_module(name)
    source = Path(module.__file__).resolve()
    if driver and not source.is_relative_to(Path(driver).resolve()):
        raise ImportError(f"{name} resolved outside configured directory: {source}")
    return module, f"{name} {source} {getattr(module, '__version__', '')}"


def parameter(field):
    if field == "N":
        return None
    data = unhexlify(field[1:])
    if field.startswith("B"):
        return data
    if field.startswith("S"):
        return data.decode("utf-8")
    raise ValueError("invalid parameter frame")


def set_auto_commit(conn, auto, modern_sqlite):
    if hasattr(conn, "autoCommit"):
        conn.autoCommit = auto
    elif hasattr(conn, "isolation_level") and not modern_sqlite:
        # sqlite3 legacy transaction control, including Python < 3.12.
        conn.isolation_level = None if auto else ""
    elif hasattr(conn, "autocommit"):
        conn.autocommit = auto
    else:
        raise TypeError("driver has no auto-commit property")


def decode(line):
    mode = None
    if line[1:2] == ":":
        mode, line = line[0], line[2:]
    query, *fields = line.rstrip("\r\n").split("\t")
    sql = unhexlify(query).decode("utf-8")
    if not sql or "\x00" in sql:
        raise ValueError("invalid SQL frame")
    return mode, sql, tuple(map(parameter, fields))


def execute(conn, line, modern_sqlite):
    mode, sql, params = decode(line)
    if mode in ("A", "M"):
        set_auto_commit(conn, mode == "A", modern_sqlite)
    elif mode in ("C", "R") and modern_sqlite and conn.autocommit is False:
        # In PEP 249 mode sqlite3 opens the next transaction after completion.
        if mode == "C":
            conn.commit()
        else:
            conn.rollback()
        return

    with closing(conn.cursor()) as cursor:
        if params:
            cursor.execute(sql, params)
        else:
            cursor.execute(sql)


def main():
    target = os.environ["PLAYBACK_CONNECTION"]
    module, identity = load_driver()
    with closing(module.connect(**json.loads(target))) as conn:
        sqlite = sys.modules.get("sqlite3")
        modern_sqlite = (
            sqlite is not None
            and isinstance(conn, sqlite.Connection)
            and getattr(conn, "autocommit", -1) != -1
        )
        print("READY", identity, flush=True)
        for line in sys.stdin:
            execute(conn, line, modern_sqlite)
            print("OK", flush=True)


if __name__ == "__main__":
    main()
