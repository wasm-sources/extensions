#!/usr/bin/env bash
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
REPO="$(cd "$ROOT/../.." && pwd)"

export SERVER_JAR="${SERVER_JAR:-D:/Documents/Github/Suwayomi-Server/server/build/Suwayomi-Server-v2.4.2512.jar}"
export HOST_JAR="${HOST_JAR:-$ROOT/build/extension-host.jar}"
export FIXTURE_JAR="${FIXTURE_JAR:-$HERE/fixtures/build/synthetic.jar}"

if [ ! -f "$HOST_JAR" ]; then
    "$ROOT/build.sh"
fi

mkdir -p "$HERE/fixtures/build"
kotlinc -jvm-target 21 -cp "$SERVER_JAR" -d "$FIXTURE_JAR" "$HERE/fixtures/SyntheticSource.kt"

if [ -z "${DATA_ROOT:-}" ]; then
    if [ -d "$REPO/data-record" ]; then
        DATA_ROOT="$REPO/data-record"
    else
        DATA_ROOT="$(mktemp -d)"
    fi
fi
export DATA_ROOT

python "$HERE/test_host.py"
kotlinc -jvm-target 21 -cp "$SERVER_JAR" -d "$HERE/fixtures/build/solver-test.jar" "$HERE/SolverTest.kt"
separator=:
if [[ "$OSTYPE" == msys* ]]; then separator=';'; fi
java -cp "$SERVER_JAR$separator$HOST_JAR$separator$HERE/fixtures/build/solver-test.jar" SolverTestKt