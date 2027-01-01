import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from sources.record import record


def response(method: str, params: record.JsonObject) -> record.JsonObject:
    if method == "ext.load":
        return {"result": [{"id": 1, "lang": "en"}]}
    if method == "source.popular":
        return {"result": {"mangas": [{"title": "example", "url": "/example"}]}}
    if method == "source.mangaUpdate":
        return {"result": {"manga": params["manga"], "chapters": []}}
    return {"result": []}


class RecorderTests(unittest.TestCase):
    def test_publish_only_after_full_replay(self) -> None:
        name = "lectorhentai"
        with (
            tempfile.TemporaryDirectory() as tmp,
            patch.object(record, "HERE", Path(tmp)),
            patch.object(record, "Host") as factory,
            patch.object(record.time, "sleep"),
            patch("builtins.print"),
        ):
            base = Path(tmp) / name
            base.mkdir()
            original = base / "original"
            original.touch()
            jar = Path(tmp) / "ext" / record.EXTS[name]["jar"]
            jar.parent.mkdir()
            jar.touch()
            host = factory.return_value.__enter__.return_value

            def empty(method: str, params: record.JsonObject) -> record.JsonObject:
                if method == "source.popular":
                    return {"result": {"mangas": []}}
                return response(method, params)

            host.call.side_effect = empty
            with self.assertRaisesRegex(RuntimeError, "popular"):
                record.run_extension(name, "record")
            self.assertTrue(original.exists())

            def mismatch(method: str, params: record.JsonObject) -> record.JsonObject:
                if factory.call_args.args[1] == "replay" and method == "source.info":
                    return {"result": "changed"}
                return response(method, params)

            host.call.side_effect = mismatch
            with self.assertRaisesRegex(RuntimeError, "cases failed"):
                record.run_extension(name, "record")
            self.assertTrue(original.exists())
            host.call.side_effect = response
            record.run_extension(name, "record")
            self.assertFalse(original.exists())
            self.assertTrue((base / "en/10-manga-update.json").is_file())
            self.assertFalse(list(Path(tmp).glob(f".{name}-*")))

    def test_solver_url(self) -> None:
        with patch.dict(os.environ, {"FLARESOLVERR_URL": "", "BYPARR_URL": ""}):
            for url in ("invalid", "https://user@host", "http://a:0", "http://h/v1"):
                os.environ["BYPARR_URL"] = url
                with self.assertRaisesRegex(ValueError, "solver base URL"):
                    record.solver_properties("record")
            os.environ["BYPARR_URL"] = "http://[::1]:8191/"
            props = record.solver_properties("record")
            self.assertTrue(
                any(item.endswith("Url=http://[::1]:8191") for item in props)
            )
            self.assertTrue(any("Timeout=" in item for item in props))
            self.assertTrue(record.solver_properties("replay")[0].endswith("false"))

    def test_rpc_deadline_reaps_stalled_process(self) -> None:
        with (
            tempfile.TemporaryDirectory() as tmp,
            tempfile.TemporaryFile("w") as log,
            subprocess.Popen(
                [sys.executable, "-c", "import time; time.sleep(60)"],
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                text=True,
            ) as child,
            patch.object(record.subprocess, "Popen", return_value=child),
            patch.object(record, "RPC_TIMEOUT", 0.1),
        ):
            with (
                self.assertRaisesRegex(TimeoutError, "source.info"),
                record.Host(Path(tmp) / "tape", "replay", Path(tmp), log) as host,
            ):
                host.call("source.info", {})
            self.assertIsNotNone(child.poll())
