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

def execute(sql):
    cursor = conn.cursor()
    try:
        cursor.execute(sql)
    finally:
        cursor.close()

try:
    print("READY", identity, flush=True)
    for line in sys.stdin:
        execute(bytes.fromhex(line).decode("utf-8"))
        print("OK", flush=True)
finally:
    conn.close()
