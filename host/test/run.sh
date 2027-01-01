#!/usr/bin/env bash
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
export SERVER_JAR="${SERVER_JAR:-$ROOT/build/Suwayomi-Server-v2.4.2373.jar}"
export HOST_JAR="${HOST_JAR:-$ROOT/build/extension-host.jar}"
export FIXTURE_JAR="${FIXTURE_JAR:-$HERE/fixtures/build/synthetic.jar}"

if [ ! -f "$HOST_JAR" ] || [ ! -f "$SERVER_JAR" ]; then
    "$ROOT/build.sh"
fi

case "$(uname -s)" in
    CYGWIN* | MINGW* | MSYS*) SEP=';' ;;
    *) SEP=':' ;;
esac

mkdir -p "$(dirname "$FIXTURE_JAR")"
CLASSPATH="$HOST_JAR$SEP$SERVER_JAR"
kotlinc -jvm-target 21 -cp "$CLASSPATH" -d "$FIXTURE_JAR" "$HERE"/fixtures/*.kt
java -cp "$CLASSPATH$SEP$FIXTURE_JAR" hosttest.TapeTestKt
python3 "$HERE/test_host.py"
(cd "$ROOT/.." && python3 -B -m unittest host.test.test_record)
