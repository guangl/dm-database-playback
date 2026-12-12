from binascii import unhexlify
from contextlib import closing
import importlib
import json
import os
from pathlib import Path
import re
import sys

BEGIN = re.compile(r"(?:\s|\ufeff|;|--[^\r\n]*(?:[\r\n]|$)|/\*.*?\*/)*BEGIN\b", re.I | re.S)


def load_driver():
    driver = os.environ.get("PLAYBACK_DRIVER")
    if driver:
        sys.path.insert(0, driver)
    name = os.environ["PLAYBACK_MODULE"] or "dmPython"
    module = importlib.import_module(name)
    source = Path(module.__file__).resolve()
    if driver and not source.is_relative_to(Path(driver).resolve()):
        raise ImportError(f"{name} resolved outside configured directory: {source}")
    sqlite = sys.modules.get("sqlite3")
    version = sqlite.sqlite_version if module is sqlite else getattr(module, "__version__", "")
    return module, f"{name} {source} {version}"


def parameter(field):
    if field == "N":
        return None
    data = unhexlify(field[1:])
    if field.startswith("B"):
        return data
    if field.startswith("S"):
        return data.decode("utf-8")
    raise ValueError("invalid parameter frame")


def decode(line):
    mode = None
    if line[1:2] == ":":
        mode, line = line[0], line[2:]
    query, *fields = line.rstrip("\r\n").split("\t")
    sql = unhexlify(query).decode("utf-8")
    if not sql or "\x00" in sql:
        raise ValueError("invalid SQL frame")
    return mode, sql, tuple(map(parameter, fields))


def execute(conn, sql, params=()):
    with closing(conn.cursor()) as cursor:
        if params:
            cursor.execute(sql, params)
        else:
            cursor.execute(sql)


class Session:
    def __init__(self, conn):
        self.conn = conn
        self.manual = False
        sqlite = sys.modules.get("sqlite3")
        self.is_sqlite = sqlite is not None and isinstance(conn, sqlite.Connection)
        self.legacy_sqlite = self.is_sqlite and getattr(conn, "autocommit", -1) == -1

        self.fresh = self.is_sqlite and getattr(conn, "autocommit", None) is False

    def set_auto_commit(self, auto):
        conn = self.conn
        if hasattr(conn, "autoCommit"):
            conn.autoCommit = auto
        elif self.legacy_sqlite:
            conn.isolation_level = None if auto else ""
        elif hasattr(conn, "autocommit"):
            if self.is_sqlite and not auto and not conn.in_transaction:
                self.fresh = True
            conn.autocommit = auto
        elif hasattr(conn, "isolation_level"):
            conn.isolation_level = None if auto else ""
        else:
            raise TypeError("driver has no auto-commit property")

    def dispatch(self, line):
        mode, sql, params = decode(line)
        conn = self.conn
        if mode in ("A", "M"):
            self.manual = mode == "M"
            self.set_auto_commit(not self.manual)
        if self.is_sqlite and mode in ("C", "R"):
            # sqlite3 autocommit=True ignores commit()/rollback() on explicit BEGIN.
            if getattr(conn, "autocommit", None) is True and conn.in_transaction:
                execute(conn, "COMMIT" if mode == "C" else "ROLLBACK")
            elif mode == "C":
                conn.commit()
            else:
                conn.rollback()
            self.fresh = getattr(conn, "autocommit", None) is False
            return

        # Legacy sqlite3 only starts implicit transactions for simple DML.
        if self.fresh and conn.in_transaction and BEGIN.match(sql):
            # PEP 249 opens an empty transaction automatically. Yield only that
            # transaction to an explicit BEGIN, never roll back an active one.
            execute(conn, "ROLLBACK")
        elif self.legacy_sqlite and self.manual and not conn.in_transaction and not BEGIN.match(sql):
            execute(conn, "BEGIN")
        execute(conn, sql, params)
        self.fresh = False


def main():
    target = os.environ["PLAYBACK_CONNECTION"]
    module, identity = load_driver()
    with closing(module.connect(**json.loads(target))) as conn:
        session = Session(conn)
        print("READY", identity, flush=True)
        for line in sys.stdin:
            session.dispatch(line)
            print("OK", flush=True)


if __name__ == "__main__":
    main()
