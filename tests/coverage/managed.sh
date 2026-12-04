#!/usr/bin/env bash
set -euo pipefail
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
protocol=(python3 tests/coverage/protocol.py)
case "$1" in
python)
    export COVERAGE_FILE="$out/.coverage" PLAYBACK_MODULE=business_driver
    export PLAYBACK_DRIVER="$out" PLAYBACK_CONNECTION='{"database":":memory:"}'
    echo 'from sqlite3 import connect' > "$out/business_driver.py"
    "${protocol[@]}" python3 -m coverage run --append executors/python/worker.py
    python3 -m coverage report --include='*/python/*.py' --fail-under=95 --precision=4
    ;;
nodejs)
    export PLAYBACK_DRIVER="$PWD/tests/coverage/node-driver.cjs" PLAYBACK_CONNECTION='{}'
    export NODE_V8_COVERAGE="$out/v8"
    "${protocol[@]}" node executors/nodejs/worker.mjs
    npx --yes c8@10.1.3 report --reports-dir "$out/node-report" --temp-directory "$NODE_V8_COVERAGE" --all --include='executors/nodejs/**' --check-coverage --lines 95
    ;;
jdbc)
    maven=https://repo.maven.apache.org/maven2
    version=0.8.14
    for artifact in 'agent runtime' 'cli nodeps'; do
        read -r tool classifier <<< "$artifact"
        url="$maven/org/jacoco/org.jacoco.$tool/$version/org.jacoco.$tool-$version-$classifier.jar"
        curl -fsSL --retry 3 "$url" -o "$out/$tool.jar"
    done
    curl -fsSL --retry 3 "$maven/com/h2database/h2/2.3.232/h2-2.3.232.jar" -o "$out/h2.jar"
    mkdir "$out/classes"
    javac -g -d "$out/classes" executors/jdbc/*.java
    export PLAYBACK_PROVIDER_TYPE=org.h2.Driver PLAYBACK_CONNECTION=jdbc:h2:mem:test PLAYBACK_DRIVER="$out/h2.jar"
    export PLAYBACK_USER=sa PLAYBACK_PASSWORD=''
    jdbc=(java "-javaagent:$out/agent.jar=destfile=$out/jdbc.exec" -cp "$out/classes:$out/h2.jar" PlaybackJdbc)
    "${protocol[@]}" "${jdbc[@]}"
    PYTHONPATH=tests/coverage python3 -c 'from protocol import run; import sys; run(sys.argv[1:], ["select * from missing_table"], error="SQLState=42")' "${jdbc[@]}"
    java -jar "$out/cli.jar" report "$out/jdbc.exec" --classfiles "$out/classes" --xml "$out/report.xml"
    python3 tests/coverage/check.py jdbc "$out/report.xml"
    ;;
csharp)
    dotnet publish executors/csharp/Playback.csproj -c Debug -o "$out/worker"
    dotnet publish tests/coverage/provider/Fixture.csproj -c Debug -r linux-x64 --self-contained false -o "$out/provider"
    cp "$out/provider/Fixture.deps.json" "$out/provider/Microsoft.Data.Sqlite.deps.json"
    export PLAYBACK_DRIVER="$out/provider/Microsoft.Data.Sqlite.dll" PLAYBACK_CONNECTION='Data Source=:memory:'
    export PLAYBACK_PROVIDER_TYPE=Microsoft.Data.Sqlite.SqliteConnection
    dotnet-coverage collect -f cobertura -o "$out/coverage.xml" -- python3 tests/coverage/protocol.py dotnet "$out/worker/Playback.dll"
    python3 tests/coverage/check.py csharp "$out/coverage.xml"
    ;;
*) exit 2 ;;
esac
