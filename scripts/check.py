#!/usr/bin/env python3
import argparse
import json
import os
import pathlib
import shutil
import string
import subprocess
import sys
import tokenize
from dataclasses import dataclass

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
IDENT_CHARS = frozenset(string.ascii_letters + string.digits + "_")
SHARED_ESCALATION_FILES = frozenset({"Cargo.toml", "clippy.toml"})
SHARED_ESCALATION_CRATES = frozenset({"ext-common", "ext-webview"})


@dataclass
class CheckPlan:
    full_workspace: bool
    crates: list[str]
    check_python: bool
    check_js: bool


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


def workspace_crates() -> dict[str, pathlib.Path]:
    return {
        cargo.parent.name: cargo.parent
        for cargo in sorted((REPO_ROOT / "sources").glob("*/Cargo.toml"))
    }


def record_owner_map(crates: dict[str, pathlib.Path]) -> dict[str, set[str]]:
    owners: dict[str, set[str]] = {}
    for name, crate_dir in crates.items():
        owners.setdefault(name, set()).add(name)
        sites_dir = crate_dir / "sites"
        if sites_dir.is_dir():
            for site_file in sites_dir.glob("*.json"):
                owners.setdefault(site_file.stem, set()).add(name)
                try:
                    data = json.loads(site_file.read_text(encoding="utf-8"))
                except (OSError, json.JSONDecodeError):
                    continue
                pkg = (data.get("package") or {}).get("pkg")
                if isinstance(pkg, str) and "extension." in pkg:
                    parts = pkg.split(".")
                    idx = parts.index("extension")
                    if idx + 2 < len(parts):
                        owners.setdefault(".".join(parts[idx + 2 :]), set()).add(name)
    return owners


def git_output(*args: str) -> bytes:
    result = subprocess.run(
        ["git", *args], cwd=REPO_ROOT, capture_output=True, check=False
    )
    if result.returncode:
        stderr = result.stderr.decode("utf-8", errors="replace").strip()
        raise SystemExit(stderr or f"git {' '.join(args)} failed")
    return result.stdout


def git_status_paths() -> set[str]:
    raw = git_output("status", "--porcelain=v1", "-z", "--untracked-files=all")
    entries = raw.split(b"\0")
    paths: set[str] = set()
    i = 0
    while i < len(entries):
        entry = entries[i]
        i += 1
        if len(entry) < 4:
            continue
        status = entry[:2].decode("ascii", errors="replace")
        path = entry[3:].decode("utf-8", errors="replace")
        paths.add(path)
        if status[0] in {"R", "C"} and i < len(entries):
            old_path = entries[i].decode("utf-8", errors="replace")
            i += 1
            if old_path:
                paths.add(old_path)
    return paths


def git_since_paths(ref: str) -> set[str]:
    paths: set[str] = set()
    for raw in (
        git_output("diff", "--name-only", "-z", ref),
        git_output("ls-files", "--others", "--exclude-standard", "-z"),
    ):
        for item in raw.split(b"\0"):
            if item:
                paths.add(item.decode("utf-8", errors="replace"))
    return paths


def build_plan(changed: bool, since: str | None, packages: list[str]) -> CheckPlan:
    crates = workspace_crates()
    if not changed and since is None and not packages:
        return CheckPlan(
            full_workspace=True,
            crates=sorted(crates),
            check_python=True,
            check_js=True,
        )

    selected: set[str] = set()
    if packages:
        unknown = sorted(set(packages) - set(crates))
        if unknown:
            raise SystemExit(f"Unknown workspace crate(s): {', '.join(unknown)}")
        selected.update(packages)

    changed_paths: set[str] = set()
    if changed:
        changed_paths.update(git_status_paths())
    if since is not None:
        changed_paths.update(git_since_paths(since))

    owners = record_owner_map(crates) if changed_paths else {}
    check_python = False
    check_js = False

    for raw_path in sorted(changed_paths):
        rel = raw_path.replace("\\", "/").lstrip("./")
        parts = rel.split("/")
        if rel in SHARED_ESCALATION_FILES:
            return CheckPlan(
                full_workspace=True,
                crates=sorted(crates),
                check_python=True,
                check_js=True,
            )
        if parts[0] == "scripts" and rel.endswith(".py"):
            check_python = True
            continue
        if rel.startswith("sources/comix/js/"):
            check_js = True
            if "comix" in crates:
                selected.add("comix")
            continue
        if parts[0] == "sources" and len(parts) >= 2:
            sub = parts[1]
            if sub == "record":
                if len(parts) == 3 and parts[2].endswith(".py"):
                    check_python = True
                elif len(parts) >= 3:
                    rec_name = parts[2]
                    if (
                        not rec_name.startswith(".")
                        and rec_name not in {"__pycache__", "ext"}
                        and not rec_name.endswith(".log")
                    ):
                        selected.update(owners.get(rec_name, set()))
                continue
            if sub in SHARED_ESCALATION_CRATES:
                return CheckPlan(
                    full_workspace=True,
                    crates=sorted(crates),
                    check_python=True,
                    check_js=True,
                )
            if sub in crates:
                selected.add(sub)
        elif parts[0] == "icons" and len(parts) == 2 and parts[1].endswith(".png"):
            stem = parts[1][:-4]
            if "extension." in stem:
                pkg_parts = stem.split(".")
                idx = pkg_parts.index("extension")
                if idx + 2 < len(pkg_parts):
                    ext_name = ".".join(pkg_parts[idx + 2 :])
                    selected.update(owners.get(ext_name, set()))

    if "comix" in selected and not changed_paths:
        check_js = True

    return CheckPlan(
        full_workspace=False,
        crates=sorted(selected),
        check_python=check_python,
        check_js=check_js,
    )


def check_comments(plan: CheckPlan) -> None:
    failures: list[str] = []
    skip = {".git", ".venv", "venv", "node_modules", "target", "__pycache__"}
    if plan.full_workspace or plan.check_python:
        for root, dirs, files in os.walk(REPO_ROOT):
            dirs[:] = sorted(d for d in dirs if d not in skip)
            for name in sorted(files):
                if name.endswith(".py"):
                    failures.extend(scan_python(pathlib.Path(root) / name))
    crates = workspace_crates()
    crate_names = sorted(crates) if plan.full_workspace else plan.crates
    for name in crate_names:
        crate_dir = crates[name]
        for path in sorted(crate_dir.rglob("*.rs")):
            if {"node_modules", "target"}.isdisjoint(path.relative_to(crate_dir).parts):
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


def package_args(crates: list[str]) -> list[str]:
    args: list[str] = []
    for crate in crates:
        args.extend(("-p", crate))
    return args


def workspace_tests(scope_args: list[str]) -> None:
    args = ["--locked", *scope_args, "--no-fail-fast"]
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
    parser.add_argument(
        "--changed",
        action="store_true",
        help="Check only crates and files modified in the git working tree.",
    )
    parser.add_argument(
        "--since",
        metavar="REF",
        help="Check only crates and files changed since git REF (plus untracked).",
    )
    parser.add_argument(
        "-p",
        "--package",
        action="append",
        default=[],
        metavar="CRATE",
        help="Check a specific workspace crate (repeatable).",
    )
    parser.add_argument("hook_args", nargs="*", help=argparse.SUPPRESS)
    args = parser.parse_args()

    plan = build_plan(args.changed, args.since, args.package)
    if (
        not plan.full_workspace
        and not plan.crates
        and not plan.check_python
        and not plan.check_js
    ):
        print("No changed targets to check.")
        return

    if not plan.full_workspace:
        targets = ", ".join(plan.crates) if plan.crates else "(none)"
        print(
            f"Scoped check: crates=[{targets}] "
            f"python={plan.check_python} js={plan.check_js}",
            flush=True,
        )

    check_comments(plan)
    if args.comments_only:
        return

    python_dirs = ("scripts", "sources/record")
    if plan.full_workspace or plan.check_python:
        run("ruff", "format", "--check", *python_dirs)
        run("ruff", "check", *python_dirs)
        run("ty", "check", *python_dirs)
    if plan.full_workspace or plan.check_js:
        run("bun", "run", "check", cwd=REPO_ROOT / "sources/comix/js")

    if plan.full_workspace:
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
        workspace_tests(["--workspace"])
    elif plan.crates:
        pkg_args = package_args(plan.crates)
        run("cargo", "fmt", *pkg_args, "--", "--check")
        run(
            "cargo",
            "clippy",
            "--locked",
            *pkg_args,
            "--all-targets",
            "--",
            "-D",
            "warnings",
        )
        wasm = ("cargo", "clippy", "--locked", "--target", "wasm32-wasip2", "--lib")
        wasm_crates = [crate for crate in plan.crates if crate != "store"]
        if wasm_crates:
            run(*wasm, *package_args(wasm_crates), "--", "-D", "warnings")
        if "ext-common" in plan.crates:
            run(
                *wasm,
                "-p",
                "ext-common",
                "--no-default-features",
                "--",
                "-D",
                "warnings",
            )
        if "roxinha" in plan.crates:
            run(*wasm, "-p", "roxinha", "--features", "webview", "--", "-D", "warnings")
        workspace_tests(pkg_args)

    print("All checks passed.")


if __name__ == "__main__":
    main()
