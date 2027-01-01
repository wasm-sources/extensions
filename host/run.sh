#!/usr/bin/env bash
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SERVER_JAR="${SERVER_JAR:-$HERE/build/Suwayomi-Server-v2.4.2373.jar}"
HOST_JAR="$HERE/build/extension-host.jar"
DATA_ROOT="${1:-${DATA_ROOT:-$HERE/build/data-record}}"

if [ ! -f "$HOST_JAR" ] || [ ! -f "$SERVER_JAR" ]; then
    "$HERE/build.sh"
fi

case "$(uname -s)" in
    CYGWIN* | MINGW* | MSYS*) SEP=';' ;;
    *) SEP=':' ;;
esac

exec java -cp "$HOST_JAR$SEP$SERVER_JAR" suwayomi.tachidesk.host.MainKt "$DATA_ROOT"
