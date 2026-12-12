#!/usr/bin/env bash
set -euo pipefail
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
protocol=(python3 tests/coverage/protocol.py)
check_driver_root() {
    PYTHONPATH=tests/coverage python3 -c 'from protocol import run; import sys; run(sys.argv[1:], raw="", error="resolved outside configured directory")' "$@"
}

case "$1" in
python)
    export COVERAGE_FILE="$out/.coverage" PLAYBACK_MODULE=business_driver
    export PLAYBACK_DRIVER="$out" PLAYBACK_CONNECTION='{"database":":memory:"}'
    echo 'from sqlite3 import connect' > "$out/business_driver.py"
    "${protocol[@]}" python3 -m coverage run --append executors/python/worker.py
    PLAYBACK_MODULE=sqlite3 check_driver_root python3 -m coverage run --append executors/python/worker.py
    if python3 -c 'import sqlite3; import sys; sys.exit(not hasattr(sqlite3.Connection, "autocommit"))'; then
        python3 tests/coverage/sqlite_transactions.py python python3 -m coverage run --append executors/python/worker.py
    fi
    cat > "$out/business_driver.py" <<'PYDRIVER'
import sqlite3
class Connection(sqlite3.Connection):
    @property
    def autoCommit(self):
        return self.isolation_level is None
    @autoCommit.setter
    def autoCommit(self, on):
        self.isolation_level = None if on else ""
def connect(**args):
    return sqlite3.connect(factory=Connection, **args)
PYDRIVER
    "${protocol[@]}" python3 -m coverage run --append executors/python/worker.py
    # A DB-API wrapper can expose only PEP 249 autocommit, or no switch.
    cat > "$out/business_driver.py" <<'PYDRIVER'
import os
import sqlite3
class Wrapper:
    def __init__(self, **args): self.db = sqlite3.connect(**args)
    def cursor(self): return self.db.cursor()
    def close(self): self.db.close()
class Adapter(Wrapper):
    @property
    def autocommit(self): return self.db.isolation_level is None
    @autocommit.setter
    def autocommit(self, on): self.db.isolation_level = None if on else ""
connect = Wrapper if os.getenv("NO_MODE_PROPERTY") else Adapter
PYDRIVER
    "${protocol[@]}" python3 -m coverage run --append executors/python/worker.py
    NO_MODE_PROPERTY=1 PYTHONPATH=tests/coverage python3 -c 'from protocol import run; import sys; run(sys.argv[1:], raw="A:73656c6563742031\n", error="no auto-commit property")' python3 -m coverage run --append executors/python/worker.py
    python3 -m coverage report --include='*/python/*.py' --fail-under=95 --precision=4
    ;;
nodejs)
    export PLAYBACK_MODULE=dmdb PLAYBACK_DRIVER="$PWD/tests/coverage/node-driver.cjs" PLAYBACK_CONNECTION='{}'
    export NODE_V8_COVERAGE="$out/v8"
    "${protocol[@]}" node executors/nodejs/worker.mjs
    python3 tests/coverage/sqlite_transactions.py nodejs node executors/nodejs/worker.mjs
    PYTHONPATH=tests/coverage python3 -c 'from protocol import run; import sys; run(sys.argv[1:], raw="A:73656c656374203f\tS40xx\n", error="invalid hexadecimal field")' node executors/nodejs/worker.mjs
    # Exercise package resolution too, including an ESM .js entry with top-level await.
    package="$out/node_modules/dmdb"
    mkdir -p "$package"
    cp "$PLAYBACK_DRIVER" "$package/index.js"
    echo 'exports.default = "unrelated";' >> "$package/index.js"
    PLAYBACK_DRIVER="$out" "${protocol[@]}" node executors/nodejs/worker.mjs
    mkdir "$out/empty"
    PLAYBACK_DRIVER="$out/empty" check_driver_root node executors/nodejs/worker.mjs
    mv "$package/index.js" "$package/driver.cjs"
    echo '{"type":"module","main":"index.js"}' > "$package/package.json"
    echo 'export default (await import("./driver.cjs")).default;' > "$package/index.js"
    PLAYBACK_DRIVER="$out" "${protocol[@]}" node executors/nodejs/worker.mjs
    echo "export {default} from './node_modules/dmdb/driver.cjs';" > "$out/driver.mjs"
    PLAYBACK_DRIVER="$out/driver.mjs" "${protocol[@]}" node executors/nodejs/worker.mjs
    npx --yes c8@10.1.3 report --reports-dir "$out/node-report" --temp-directory "$NODE_V8_COVERAGE" --all --include='executors/nodejs/**' --check-coverage --lines 95
    ;;
jdbc)
    fetch_jar() {
        local path=$1 name=$2 sha256=$3
        curl -fsSL --retry 1 "https://repo.maven.apache.org/maven2/$path" -o "$out/$name.jar" ||
            curl -fsSL --retry 3 "https://maven-central.storage-download.googleapis.com/maven2/$path" -o "$out/$name.jar"
        printf '%s  %s\n' "$sha256" "$out/$name.jar" | shasum -a 256 -c -
    }
    version=0.8.14
    fetch_jar "org/jacoco/org.jacoco.agent/$version/org.jacoco.agent-$version-runtime.jar" agent 3fb76eea65f81bd9415202bab34b6571728841dff1ab8e6bbe81adc2e299face
    fetch_jar "org/jacoco/org.jacoco.cli/$version/org.jacoco.cli-$version-nodeps.jar" cli 811c7f8c6b358c5d68a8973cfa867f6892be7a671b697a4b13c4b447e6daf75c
    fetch_jar "com/h2database/h2/2.3.232/h2-2.3.232.jar" h2 8dae62d22db8982c3dcb3826edb9c727c5d302063a67eef7d63d82de401f07d3
    mkdir "$out/classes"
    javac -g -d "$out/classes" executors/jdbc/*.java
    export PLAYBACK_PROVIDER_TYPE=org.h2.Driver PLAYBACK_CONNECTION=jdbc:h2:mem:test PLAYBACK_DRIVER="$out/h2.jar"
    export PLAYBACK_AUTO_COMMIT=true PLAYBACK_USER=sa PLAYBACK_PASSWORD=''
    jdbc=(java "-javaagent:$out/agent.jar=destfile=$out/jdbc.exec" -cp "$out/classes:$out/h2.jar" PlaybackJdbc)
    "${protocol[@]}" "${jdbc[@]}"
    PLAYBACK_CONNECTION="jdbc:h2:$out/pending" PYTHONPATH=tests/coverage python3 - "${jdbc[@]}" <<'PYJDBC'
import sys
from protocol import invalid_mode_change, run

invalid_mode_change(sys.argv[1:])
run(sys.argv[1:], [
    "create table observed(n int check(n=0))",
    "insert into observed select count(*) from pending",
])
PYJDBC
    PYTHONPATH=tests/coverage python3 -c 'from protocol import run; import sys; run(sys.argv[1:], ["select * from missing_table"], error="SQLState=42")' "${jdbc[@]}"
    java -jar "$out/cli.jar" report "$out/jdbc.exec" --classfiles "$out/classes" --xml "$out/report.xml"
    python3 tests/coverage/check.py jdbc "$out/report.xml"
    ;;
csharp)
    dotnet publish executors/csharp/Playback.csproj -c Debug --artifacts-path "$out/build" -o "$out/worker"
    dotnet publish tests/coverage/provider/Fixture.csproj -c Debug --artifacts-path "$out/build" --use-current-runtime --self-contained false -o "$out/provider"
    cp "$out/provider/Fixture.deps.json" "$out/provider/Microsoft.Data.Sqlite.deps.json"
    export PLAYBACK_DRIVER="$out/provider/Microsoft.Data.Sqlite.dll" PLAYBACK_CONNECTION='Data Source=:memory:'
    export PLAYBACK_PROVIDER_TYPE=Microsoft.Data.Sqlite.SqliteConnection
    dotnet-coverage collect -if "$out/worker/Playback.dll" -f cobertura -o "$out/coverage.xml" -- python3 tests/coverage/protocol.py dotnet "$out/worker/Playback.dll"
    python3 tests/coverage/sqlite_transactions.py csharp dotnet "$out/worker/Playback.dll"
    python3 tests/coverage/check.py csharp "$out/coverage.xml"
    ;;
*) exit 2 ;;
esac
