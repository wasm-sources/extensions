#!/usr/bin/env python3
import argparse
import os
import pathlib
import shutil
import string
import subprocess
import sys
import tokenize

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
IDENT_CHARS = frozenset(string.ascii_letters + string.digits + "_")


def scan_rs(path: pathlib.Path) -> list[str]:
    text = path.read_text(encoding="utf-8")
    n = len(text)
    i = 0
    line = 1
    out: list[str] = []
    while i < n:
        ch = text[i]
        if ch == "\n":
            line += 1
            i += 1
        elif ch == "/" and i + 1 < n and text[i + 1] == "/":
            end = text.find("\n", i)
            if end == -1:
                end = n
            out.append(f"{path}:{line}: forbidden comment")
            i = end
        elif ch == "/" and i + 1 < n and text[i + 1] == "*":
            start_line = line
            depth = 1
            i += 2
            while i < n and depth > 0:
                if text[i] == "\n":
                    line += 1
                    i += 1
                elif text[i] == "/" and i + 1 < n and text[i + 1] == "*":
                    depth += 1
                    i += 2
                elif text[i] == "*" and i + 1 < n and text[i + 1] == "/":
                    depth -= 1
                    i += 2
                else:
                    i += 1
            out.append(f"{path}:{start_line}: forbidden block comment")
        elif ch in ("r", "b", "c") and (i == 0 or text[i - 1] not in IDENT_CHARS):
            j = i
            if ch in ("b", "c") and j + 1 < n and text[j + 1] == "r":
                j += 1
            if text[j] == "r":
                k = j + 1
                while k < n and text[k] == "#":
                    k += 1
                if k < n and text[k] == '"':
                    hashes = k - (j + 1)
                    close = '"' + ("#" * hashes)
                    end = text.find(close, k + 1)
                    if end == -1:
                        break
                    line += text.count("\n", i, end + len(close))
                    i = end + len(close)
                    continue
            i += 1
        elif ch == '"':
            i += 1
            while i < n:
                if text[i] == "\\":
                    if i + 1 < n and text[i + 1] == "\n":
                        line += 1
                    i += 2
                elif text[i] == '"':
                    i += 1
                    break
                else:
                    if text[i] == "\n":
                        line += 1
                    i += 1
        elif ch == "'":
            if i + 1 < n and text[i + 1] == "\\":
                j = i + 2
                if j < n and text[j] in ("'", "\\"):
                    j += 1
                while j < n and text[j] not in ("'", "\n"):
                    j += 1
                if j < n and text[j] == "'":
                    i = j + 1
                    continue
            elif i + 2 < n and text[i + 1] != "\n" and text[i + 2] == "'":
                i += 3
                continue
            i += 1
        else:
            i += 1
    return out


def scan_python(path: pathlib.Path) -> list[str]:
    with path.open("rb") as source:
        return [
            f"{path}:{token.start[0]}: forbidden comment"
            for token in tokenize.tokenize(source.readline)
            if token.type == tokenize.COMMENT
            and not (token.start == (1, 0) and token.string.startswith("#!"))
        ]


def check_comments() -> None:
    failures: list[str] = []
    skip = {".git", ".venv", "venv", "node_modules", "target", "__pycache__"}
    for root, dirs, files in os.walk(REPO_ROOT):
        dirs[:] = sorted(d for d in dirs if d not in skip)
        for name in sorted(files):
            if name.endswith(".py"):
                failures.extend(scan_python(pathlib.Path(root) / name))
    for crate in sorted((REPO_ROOT / "sources").glob("*/Cargo.toml")):
        for path in sorted(crate.parent.rglob("*.rs")):
            if {"node_modules", "target"}.isdisjoint(
                path.relative_to(crate.parent).parts
            ):
                failures.extend(scan_rs(path))
    if failures:
        raise SystemExit("\n".join(failures))
    print("Comment checks passed.", flush=True)


def run(*args: str, cwd: pathlib.Path = REPO_ROOT) -> None:
    command = list(args)
    if shutil.which(args[0]) is None:
        if args[0] in {"ruff", "ty"} and shutil.which("uvx") is not None:
            command.insert(0, "uvx")
        else:
            raise SystemExit(f"Missing required tool: {args[0]}")
    print("+", *command, flush=True)
    result = subprocess.run(command, cwd=cwd, check=False)
    if result.returncode:
        sys.exit(result.returncode)


def workspace_tests() -> None:
    args = ["--locked", "--workspace", "--no-fail-fast"]
    if shutil.which("cargo-nextest") is not None:
        command = ["cargo", "nextest", "run", *args, "--status-level", "fail"]
    else:
        command = ["cargo", "test", *args]
    log = REPO_ROOT / "target/check-tests.log"
    log.parent.mkdir(exist_ok=True)
    print("+", *command, flush=True)
    print(f"Test output: {log}", flush=True)
    with log.open("wb") as output:
        result = subprocess.run(
            command, cwd=REPO_ROOT, stdout=output, stderr=subprocess.STDOUT, check=False
        )
    if result.returncode:
        lines = log.read_text(encoding="utf-8", errors="replace").splitlines()
        summary = [
            line
            for line in lines
            if line.lstrip().startswith(("Summary [", "FAIL [", "error: test failed"))
        ]
        for line in dict.fromkeys(summary or lines[-25:]):
            print(line[:240], file=sys.stderr)
        sys.exit(result.returncode)


def main() -> None:
    parser = argparse.ArgumentParser(description="Verify the extensions workspace.")
    parser.add_argument("--comments-only", action="store_true")
    parser.add_argument("hook_args", nargs="*", help=argparse.SUPPRESS)
    args = parser.parse_args()
    check_comments()
    if args.comments_only:
        return

    python_dirs = ("scripts", "sources/record")
    run("ruff", "format", "--check", *python_dirs)
    run("ruff", "check", *python_dirs)
    run("ty", "check", *python_dirs)
    run("bun", "run", "check", cwd=REPO_ROOT / "sources/comix/js")
    run("cargo", "fmt", "--all", "--check")
    run(
        "cargo",
        "clippy",
        "--locked",
        "--workspace",
        "--all-targets",
        "--",
        "-D",
        "warnings",
    )
    wasm = ("cargo", "clippy", "--locked", "--target", "wasm32-wasip2", "--lib")
    for args_wasm in (
        ("--workspace", "--exclude", "store"),
        ("-p", "ext-common", "--no-default-features"),
        ("-p", "roxinha", "--features", "webview"),
    ):
        run(*wasm, *args_wasm, "--", "-D", "warnings")
    workspace_tests()
    print("All checks passed.")


if __name__ == "__main__":
    main()
