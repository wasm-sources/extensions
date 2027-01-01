import json
import os
import subprocess
import sys
import tempfile
import threading
import time
import zipfile
from pathlib import Path
from typing import TypeAlias, cast

JsonValue: TypeAlias = (
    bool | int | float | str | list["JsonValue"] | dict[str, "JsonValue"] | None
)
JsonObject: TypeAlias = dict[str, JsonValue]
RequestId: TypeAlias = int | str | None

SERVER_JAR = os.environ.get(
    "SERVER_JAR",
    str(
        Path(__file__).resolve().parents[1] / "build" / "Suwayomi-Server-v2.4.2373.jar"
    ),
)
HOST_JAR = os.environ.get(
    "HOST_JAR",
    str(Path(__file__).resolve().parent.parent / "build" / "extension-host.jar"),
)
FIXTURE_JAR = os.environ.get(
    "FIXTURE_JAR",
    str(Path(__file__).resolve().parent / "fixtures" / "build" / "synthetic.jar"),
)
EXT_JAR = os.environ.get("EXT_JAR")
EXT_CLASS = os.environ.get("EXT_CLASS")

SYNTHETIC_CLASS = "hosttest.SyntheticSource"
SYNTHETIC_ID = 424242

failures: list[str] = []


def check(name: str, condition: bool, detail: str = "") -> None:
    if condition:
        print(f"PASS {name}")
    else:
        print(f"FAIL {name} {detail}")
        failures.append(f"{name} {detail}")


class Client:
    def __init__(self, process: subprocess.Popen[str]) -> None:
        if process.stdin is None or process.stdout is None or process.stderr is None:
            raise RuntimeError("host pipes missing")
        self.process = process
        self.stdin = process.stdin
        self.stdout = process.stdout
        self.stderr_pipe = process.stderr
        self.condition = threading.Condition()
        self.responses: dict[RequestId, JsonObject] = {}
        self.notifications: list[JsonObject] = []
        self.bad_lines: list[str] = []
        self.stderr: list[str] = []
        threading.Thread(target=self._read_stdout, daemon=True).start()
        threading.Thread(target=self._read_stderr, daemon=True).start()

    def _read_stdout(self) -> None:
        for line in self.stdout:
            text = line.strip()
            if not text:
                continue
            try:
                message = cast(JsonValue, json.loads(text))
            except Exception:
                self.bad_lines.append(text)
                continue
            with self.condition:
                if isinstance(message, dict) and "id" in message:
                    msg_id = message["id"]
                    if msg_id is None or isinstance(msg_id, (int, str)):
                        self.responses[msg_id] = message
                elif isinstance(message, dict):
                    self.notifications.append(message)
                self.condition.notify_all()

    def _read_stderr(self) -> None:
        for line in self.stderr_pipe:
            self.stderr.append(line.rstrip())

    def send_raw(self, text: str) -> None:
        self.stdin.write(text + "\n")
        self.stdin.flush()

    def send(
        self,
        request_id: RequestId,
        method: str,
        params: JsonObject | None = None,
    ) -> None:
        payload: JsonObject = {"jsonrpc": "2.0", "id": request_id, "method": method}
        if params is not None:
            payload["params"] = params
        self.send_raw(json.dumps(payload))

    def wait(self, request_id: RequestId, timeout: float = 180) -> JsonObject:
        deadline = time.time() + timeout
        with self.condition:
            while request_id not in self.responses:
                remaining = deadline - time.time()
                if remaining <= 0:
                    raise AssertionError(
                        f"timeout waiting for response id={request_id!r}"
                    )
                self.condition.wait(remaining)
            return self.responses.pop(request_id)

    def call(
        self,
        request_id: RequestId,
        method: str,
        params: JsonObject | None = None,
        timeout: float = 180,
    ) -> JsonObject:
        self.send(request_id, method, params)
        return self.wait(request_id, timeout)


def result_of(message: JsonObject) -> JsonValue:
    return message.get("result")


def result_dict(message: JsonObject) -> JsonObject:
    result = message.get("result")
    return result if isinstance(result, dict) else {}


def error_of(message: JsonObject) -> JsonObject:
    error = message.get("error")
    return error if isinstance(error, dict) else {}


def as_dict(value: JsonValue) -> JsonObject:
    return value if isinstance(value, dict) else {}


def as_list(value: JsonValue) -> list[JsonValue]:
    return value if isinstance(value, list) else []


def as_str(value: JsonValue) -> str:
    return value if isinstance(value, str) else ""


def main() -> int:
    if not os.path.isfile(SERVER_JAR):
        print(f"missing server jar: {SERVER_JAR}", file=sys.stderr)
        return 2
    if not os.path.isfile(HOST_JAR):
        print(f"missing host jar: {HOST_JAR}", file=sys.stderr)
        return 2
    if not os.path.isfile(FIXTURE_JAR):
        print(f"missing fixture jar: {FIXTURE_JAR}", file=sys.stderr)
        return 2

    with tempfile.TemporaryDirectory(prefix="suwayomi-host-test-") as root:
        return run_host(os.environ.get("DATA_ROOT") or root)


def run_host(root: str) -> int:
    (Path(root) / "extensions").mkdir(parents=True, exist_ok=True)

    classpath = os.pathsep.join([HOST_JAR, SERVER_JAR])
    process = subprocess.Popen(
        ["java", "-cp", classpath, "suwayomi.tachidesk.host.MainKt", root],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        bufsize=1,
    )
    client = Client(process)
    try:
        run_tests(client)
    except Exception as error:
        print(f"FAIL exception: {error}")
        failures.append(str(error))
    finally:
        try:
            client.stdin.close()
            process.wait(timeout=3)
        except (BrokenPipeError, subprocess.TimeoutExpired):
            process.terminate()
            try:
                process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
        if client.bad_lines:
            print(f"FAIL malformed host stdout lines: {client.bad_lines[:3]}")
            failures.append("host wrote non-JSON to stdout")
        if failures and client.stderr:
            print("---- host stderr (tail) ----")
            for line in client.stderr[-20:]:
                print(line)

    if failures:
        print(f"{len(failures)} test(s) failed")
        return 1
    print("all host tests passed")
    return 0


def run_tests(client: Client) -> None:
    client.send_raw("{ this is not json")
    message = client.wait(None)
    check(
        "malformed request -> -32700 parse error",
        error_of(message).get("code") == -32700,
        str(message),
    )

    hello = client.call(1, "host.hello", {"protocol": 1})
    check("host.hello protocol", result_dict(hello).get("protocol") == 1, str(hello))
    check(
        "host.hello hostVersion",
        isinstance(result_dict(hello).get("hostVersion"), str),
        str(hello),
    )

    invalid = client.call(2, "definitely.not.a.method", {})
    check(
        "unknown method -> -32601",
        error_of(invalid).get("code") == -32601,
        str(invalid),
    )

    missing = client.call(3, "source.info", {"sourceId": 999999999})
    check(
        "source.info missing -> -32003",
        error_of(missing).get("code") == -32003,
        str(missing),
    )

    string_id = client.call("abc", "host.hello", {"protocol": 1})
    check("string request id echoed", string_id.get("id") == "abc", str(string_id))

    loaded = client.call(
        10, "ext.load", {"jarPath": FIXTURE_JAR, "className": SYNTHETIC_CLASS}
    )
    sources = result_of(loaded)
    check(
        "ext.load returns one source",
        isinstance(sources, list) and len(sources) == 1,
        str(loaded),
    )
    if isinstance(sources, list) and sources:
        info = as_dict(sources[0])
        check("ext.load id", info.get("id") == SYNTHETIC_ID, str(info))
        check("ext.load name", info.get("name") == "Synthetic", str(info))
        check(
            "ext.load displayName",
            info.get("displayName") == "Synthetic (EN)",
            str(info),
        )
        check("ext.load supportsLatest", info.get("supportsLatest") is True, str(info))
        check("ext.load isConfigurable", info.get("isConfigurable") is False, str(info))

    info = client.call(11, "source.info", {"sourceId": SYNTHETIC_ID})
    check(
        "source.info cached id",
        result_dict(info).get("id") == SYNTHETIC_ID,
        str(info),
    )

    popular = client.call(12, "source.popular", {"sourceId": SYNTHETIC_ID, "page": 1})
    mangas = as_list(result_dict(popular).get("mangas"))
    check("source.popular count", len(mangas) == 1, str(popular))
    if mangas:
        first_manga = as_dict(mangas[0])
        title = as_str(first_manga.get("title"))
        check(
            "source.popular emoji/non-ascii title",
            "😀" in title and "漫画" in title,
            str(mangas),
        )
        check("source.popular url", first_manga.get("url") == "/popular-1", str(mangas))
    check(
        "source.popular hasNextPage",
        result_dict(popular).get("hasNextPage") is True,
        str(popular),
    )

    latest = client.call(13, "source.latest", {"sourceId": SYNTHETIC_ID, "page": 2})
    latest_mangas = as_list(result_dict(latest).get("mangas"))
    check(
        "source.latest title",
        bool(latest_mangas)
        and "latest-2" in as_str(as_dict(latest_mangas[0]).get("title")),
        str(latest),
    )

    filters = client.call(14, "source.filters", {"sourceId": SYNTHETIC_ID})
    check(
        "source.filters text",
        result_of(filters) == [{"type": "Text", "name": "Query", "default": ""}],
        str(filters),
    )

    search = client.call(
        15,
        "source.search",
        {
            "sourceId": SYNTHETIC_ID,
            "page": 1,
            "query": "blue",
            "filters": [{"position": 0, "textState": "x"}],
        },
    )
    search_mangas = as_list(result_dict(search).get("mangas"))
    check(
        "source.search applies filter",
        bool(search_mangas)
        and "search-1-blue-x" in as_str(as_dict(search_mangas[0]).get("title")),
        str(search),
    )

    bad_tri = client.call(
        24,
        "source.search",
        {
            "sourceId": SYNTHETIC_ID,
            "page": 1,
            "query": "",
            "filters": [{"position": 0, "triState": "BOGUS"}],
        },
    )
    check(
        "unexpected exception -> -32000 with class data",
        error_of(bad_tri).get("code") == -32000
        and as_dict(error_of(bad_tri).get("data")).get("class")
        == "java.lang.IllegalArgumentException",
        str(bad_tri),
    )
    check(
        "unexpected exception emits log notification",
        any(
            n.get("method") == "log"
            and as_dict(n.get("params")).get("level") == "error"
            for n in client.notifications
        ),
        str(client.notifications[-3:]),
    )

    chapter: JsonObject = {
        "url": "/c1",
        "name": "Chapter 1",
        "chapter_number": 1.5,
        "scanlator": None,
        "date_upload": 1234,
        "memo": {},
    }
    page_list = client.call(
        16, "source.pageList", {"sourceId": SYNTHETIC_ID, "chapter": chapter}
    )
    pages = result_of(page_list)
    check(
        "source.pageList",
        isinstance(pages, list)
        and bool(pages)
        and as_dict(pages[0]).get("url") == "https://example.invalid/1.jpg",
        str(page_list),
    )

    urls = client.call(
        17,
        "source.urls",
        {"sourceId": SYNTHETIC_ID, "manga": {"url": "/m"}, "chapters": [chapter]},
    )
    check(
        "source.urls non-http mangaUrl null",
        result_dict(urls).get("mangaUrl") is None,
        str(urls),
    )
    check(
        "source.urls non-http chapterUrls null",
        result_dict(urls).get("chapterUrls") == [None],
        str(urls),
    )

    prepared = client.call(
        18,
        "source.prepareChapters",
        {"sourceId": SYNTHETIC_ID, "manga": {"url": "/m"}, "chapters": [chapter]},
    )
    check(
        "source.prepareChapters passthrough",
        result_of(prepared) == [chapter],
        str(prepared),
    )

    update = client.call(
        19,
        "source.mangaUpdate",
        {
            "sourceId": SYNTHETIC_ID,
            "manga": {"url": "/m", "title": "T"},
            "chapters": [chapter],
            "fetchDetails": False,
            "fetchChapters": False,
        },
    )
    check(
        "source.mangaUpdate returns input manga",
        as_dict(result_dict(update).get("manga")).get("title") == "T",
        str(update),
    )
    check(
        "source.mangaUpdate returns chapters",
        result_dict(update).get("chapters") == [chapter],
        str(update),
    )

    test_callbacks(client, chapter)

    for method, request_id in (
        ("source.imageUrl", 20),
        ("source.fetchImage", 21),
        ("source.fetchThumbnail", 22),
    ):
        unsupported = client.call(
            request_id,
            method,
            {
                "sourceId": SYNTHETIC_ID,
                "page": {"index": 0},
                "destPath": "/tmp/x",
                "url": "https://example.invalid/1.jpg",
            },
        )
        check(
            f"{method} non-http -> -32004",
            error_of(unsupported).get("code") == -32004,
            str(unsupported),
        )

    preferences = client.call(23, "source.preferences", {"sourceId": SYNTHETIC_ID})
    check(
        "source.preferences non-configurable empty",
        result_of(preferences) == [],
        str(preferences),
    )

    client.send(30, "host.hello", {"protocol": 1})
    client.send(31, "source.info", {"sourceId": SYNTHETIC_ID})
    first = client.wait(30)
    second = client.wait(31)
    check("concurrent 30 answered", first.get("id") == 30, str(first))
    check("concurrent 31 answered", second.get("id") == 31, str(second))

    with tempfile.TemporaryDirectory(prefix="suwayomi-jar-test-") as jar_dir:
        test_jar = Path(jar_dir) / "sample.jar"
        manifest_xml = (
            '<?xml version="1.0" encoding="utf-8"?>'
            '<manifest xmlns:android="http://schemas.android.com/apk/res/android"'
            ' package="eu.kanade.tachiyomi.extension.en.sample"'
            ' android:versionCode="42"'
            ' android:versionName="1.4.2">'
            '<uses-feature android:name="tachiyomi.extension"/>'
            '<application android:label="Tachiyomi: Sample">'
            '<meta-data android:name="tachiyomi.extension.class" '
            'android:value=".Sample"/>'
            '<meta-data android:name="tachiyomi.extension.nsfw" android:value="0"/>'
            "</application>"
            "</manifest>"
        )
        with zipfile.ZipFile(test_jar, "w") as zf:
            zf.writestr("AndroidManifest.xml", manifest_xml)
        inspected = client.call(32, "jar.inspect", {"jarPath": str(test_jar)})
        inspected_res = result_dict(inspected)
        check(
            "jar.inspect pkgName",
            inspected_res.get("pkgName") == "eu.kanade.tachiyomi.extension.en.sample",
            str(inspected),
        )
        check(
            "jar.inspect versionName/versionCode/label",
            inspected_res.get("versionName") == "1.4.2"
            and inspected_res.get("versionCode") == 42
            and inspected_res.get("label") == "Tachiyomi: Sample",
            str(inspected),
        )
        check(
            "jar.inspect reqFeatures",
            inspected_res.get("reqFeatures") == ["tachiyomi.extension"],
            str(inspected),
        )
        check(
            "jar.inspect metaData",
            inspected_res.get("metaData")
            == {
                "tachiyomi.extension.class": ".Sample",
                "tachiyomi.extension.nsfw": "0",
            },
            str(inspected),
        )
        check(
            "jar.inspect signatureHash null",
            "signatureHash" in inspected_res
            and inspected_res.get("signatureHash") is None,
            str(inspected),
        )

    if EXT_JAR is not None and EXT_CLASS is not None and EXT_JAR and EXT_CLASS:
        real = client.call(40, "ext.load", {"jarPath": EXT_JAR, "className": EXT_CLASS})
        check("real extension ext.load", isinstance(result_of(real), list), str(real))
    else:
        print(
            "SKIP real extension (no EXT_JAR/EXT_CLASS; "
            "none installed under data-record/extensions)"
        )


def test_callbacks(client: Client, chapter: JsonObject) -> None:
    params: JsonObject = {
        "sourceId": SYNTHETIC_ID,
        "manga": {"url": "/callbacks", "title": "original"},
        "chapters": [chapter],
    }
    details = client.call(51, "source.mangaUpdate", dict(params, fetchDetails=True))
    result = result_dict(details)
    manga = as_dict(result.get("manga"))
    check(
        "details only, explicit genres and no related callback",
        manga.get("title") == "updated"
        and manga.get("genres") == ["A", "B"]
        and result.get("chapters") == [chapter]
        and "related" not in result,
        str(details),
    )
    chapters = client.call(52, "source.mangaUpdate", dict(params, fetchChapters=True))
    result = result_dict(chapters)
    items = as_list(result.get("chapters"))
    check(
        "chapters only, missing strings and 1.7 fields",
        as_dict(result.get("manga")).get("title") == "original"
        and len(items) == 1
        and as_dict(items[0]).get("name") == ""
        and as_dict(items[0]).get("url") == ""
        and as_dict(items[0]).get("scanlators") == ["group"],
        str(chapters),
    )
    related = client.call(53, "source.mangaUpdate", dict(params, fetchRelated=True))
    check(
        "requested related manga",
        len(as_list(result_dict(related).get("related"))) == 1,
        str(related),
    )
    optional = client.call(
        54, "source.mangaUpdate", dict(params, fetchDetails=True, fetchRelated=True)
    )
    check(
        "optional related failure preserves update",
        as_dict(result_dict(optional).get("manga")).get("title") == "updated"
        and "related" not in result_dict(optional),
        str(optional),
    )


if __name__ == "__main__":
    sys.exit(main())
