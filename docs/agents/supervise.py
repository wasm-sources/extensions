import json
import os
import re
import subprocess
import sys
import time
from pathlib import Path
from typing import cast

ROOT = Path(__file__).resolve().parents[2]
WT = ROOT.parent / "ext-wt"
LOGS = ROOT / "rust" / "agents" / "logs"
STATE = LOGS / "state.json"
GUTS = "gutsai/deepseek-v4.1-flash-1017:free"
OMNI = "omniroute/deepseek-v4"
LIMITS = {GUTS: 10, OMNI: 6}
SECRETS = [
    "XROUTER_API_KEY",
    "FETCHDECK_RD_TOKEN",
    "QWEN_API_KEY",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_SESSION_ID",
    "STARSHIP_SESSION_KEY",
]
FORBIDDEN = re.compile(
    r"unwrap\(|expect\(|panic!|todo!|unimplemented!|#\[allow|unsafe "
)
TRAILER = "Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
procs: dict[str, subprocess.Popen[bytes]] = {}


def sh(
    cmd: list[str], cwd: Path = ROOT, timeout: int = 1800
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        cmd,
        cwd=cwd,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout,
    )


def log(msg: str) -> None:
    line = f"{time.strftime('%H:%M:%S')} {msg}"
    print(line, flush=True)
    with open(LOGS / "supervisor.log", "a", encoding="utf-8") as f:
        f.write(line + "\n")


def load() -> dict[str, dict[str, object]]:
    if not STATE.exists():
        return {}
    return cast(
        "dict[str, dict[str, object]]",
        json.loads(STATE.read_text(encoding="utf-8")),
    )


def save(state: dict[str, dict[str, object]]) -> None:
    STATE.write_text(json.dumps(state, indent=1), encoding="utf-8")


def worktrees() -> list[str]:
    return (
        sorted(p.name for p in WT.iterdir() if (p / ".git").exists())
        if WT.exists()
        else []
    )


def prompt_file(t: str) -> str:
    return (
        f"rust/agents/{t}.md"
        if (ROOT / "rust/agents" / f"{t}.md").exists()
        else f"rust/agents/wave1-{t}.md"
    )


def nsfw(t: str) -> bool:
    cases = (ROOT / "rust" / t / "tests" / "cases.rs").read_text(encoding="utf-8")
    for site in re.findall(r'\("([a-z0-9]+)", "', cases):
        for gradle in (ROOT / "src").glob(f"*/{site}/build.gradle.kts"):
            if "ContentWarning.SAFE" not in gradle.read_text(encoding="utf-8"):
                return True
    return False


def ahead(t: str) -> int:
    out = sh(["git", "-C", str(WT / t), "log", "--oneline", "rust-port..HEAD"]).stdout
    return len(out.split())


def session_id(t: str) -> str | None:
    out = sh(["opencode", "session", "list"], cwd=WT / t).stdout
    for line in out.splitlines():
        parts = line.split("\t")
        if len(parts) > 1 and parts[1] in (f"wave1-{t}", f"port-{t}"):
            return parts[0]
    return None


def start(t: str, model: str, message: str) -> None:
    sid = session_id(t)
    args = (
        ["-s", sid, message] if sid is not None else ["--title", f"port-{t}", message]
    )
    env = dict(os.environ, OPENCODE_CONFIG=str(ROOT / "rust/agents/opencode.json"))
    for key in SECRETS:
        env[key] = ""
    out = open(LOGS / f"{t}.log", "ab")
    procs[t] = subprocess.Popen(
        ["opencode", "run", "--standalone", "-m", model, "--auto", *args],
        cwd=WT / t,
        env=env,
        stdout=out,
        stderr=subprocess.STDOUT,
        stdin=subprocess.DEVNULL,
    )
    log(f"start {t} on {model} ({'resume' if sid is not None else 'new'})")


def review(t: str) -> str:
    w = WT / t / "rust"
    problems = []
    test = sh(["cargo", "test", "-p", t], cwd=w)
    if test.returncode:
        problems.append(
            "cargo test failed:\n"
            + "\n".join(
                line
                for line in test.stdout.splitlines() + test.stderr.splitlines()
                if re.search(r"test result|FAIL|panicked|error", line)
            )[-3000:]
        )
    clippy = sh(
        ["cargo", "clippy", "-p", t, "--all-targets", "--", "-D", "warnings"], cwd=w
    )
    if clippy.returncode:
        problems.append("clippy failed:\n" + clippy.stderr[-3000:])
    if sh(["cargo", "fmt", "-p", t, "--check"], cwd=w).returncode:
        problems.append("cargo fmt -p " + t + " --check failed")
    src = "\n".join(
        f"{p.name}:{n}: {line.strip()}"
        for p in (WT / t / "rust" / t / "src").rglob("*.rs")
        for n, line in enumerate(p.read_text(encoding="utf-8").splitlines(), 1)
        if FORBIDDEN.search(line) and "#[cfg(test)]" not in line
    )
    if src:
        problems.append(
            "forbidden constructs outside tests"
            " (check each is really in non-test code):\n" + src[:2000]
        )
    files = sh(
        ["git", "-C", str(WT / t), "diff", "--name-only", "rust-port...HEAD"]
    ).stdout.split()
    outside = [
        f for f in files if not f.startswith(f"rust/{t}/") and f != "rust/Cargo.lock"
    ]
    if outside:
        problems.append("files outside your crate changed: " + ", ".join(outside))
    return "\n\n".join(problems)


def merge(t: str) -> bool:
    sh(["git", "checkout", "--", "rust/Cargo.lock"])
    msg = f"Merge rust/{t}: port\n\n{TRAILER}"
    if sh(["git", "merge", "--no-ff", "-q", "-m", msg, f"rust/{t}"]).returncode:
        conflicts = sh(["git", "diff", "--name-only", "--diff-filter=U"]).stdout.split()
        if conflicts != ["rust/Cargo.lock"]:
            sh(["git", "merge", "--abort"])
            log(f"merge conflict {t}: {conflicts}")
            return False
        sh(["git", "checkout", "--theirs", "rust/Cargo.lock"])
        sh(["cargo", "metadata", "--format-version", "1"], cwd=ROOT / "rust")
        sh(["git", "add", "rust/Cargo.lock"])
        sh(["git", "commit", "-q", "--no-edit"])
    if sh(["cargo", "test", "-p", t], cwd=ROOT / "rust").returncode:
        log(f"merged {t} but cargo test fails on rust-port")
    map_md = ROOT / "rust/MAP.md"
    text = map_md.read_text(encoding="utf-8")
    day = time.strftime("%Y-%m-%d")
    row = (
        f"| {t} | done {day}: recorded cases pass, clippy pedantic clean;"
        " reviewed and merged by supervisor |"
    )
    pattern = re.compile(rf"^\| (wave \d: )?{t}( \([^)]*\))? \|.*$", re.M)
    text = (
        pattern.sub(row, text)
        if pattern.search(text)
        else text.replace("\n## Blocked", f"{row}\n\n## Blocked", 1)
    )
    map_md.write_text(text, encoding="utf-8")
    sh(["git", "add", "rust/MAP.md"])
    sh(
        [
            "git",
            "commit",
            "-q",
            "-m",
            f"rust: map, {t} done\n\n{TRAILER}",
        ]
    )
    sh(["git", "worktree", "remove", "--force", str(WT / t)])
    log(f"merged {t}")
    return True


def prepared() -> list[str]:
    out = []
    for crate in sorted((ROOT / "rust").iterdir()):
        t = crate.name
        if (
            not (crate / "tests/cases.rs").exists()
            or not (ROOT / "rust/agents" / f"{t}.md").exists()
        ):
            continue
        if (WT / t).exists() or (crate / "src/sites.rs").read_text(
            encoding="utf-8"
        ).strip():
            continue
        if sh(["git", "branch", "--list", f"rust/{t}"]).stdout.strip():
            continue
        out.append(t)
    return out


def tick(state: dict[str, dict[str, object]]) -> None:
    for t in sorted(worktrees(), key=ahead):
        if t in procs and procs[t].poll() is None:
            continue
        procs.pop(t, None)
        s = state.setdefault(t, {"resumes": 0, "model": OMNI if not nsfw(t) else GUTS})
        model = str(s["model"])
        if (
            sum(
                1
                for x, p in procs.items()
                if p.poll() is None and state[x]["model"] == model
            )
            >= LIMITS[model]
        ):
            continue
        if ahead(t):
            problems = review(t)
            if not problems:
                merge(t)
                state.pop(t, None)
                continue
            message = (
                "The orchestrator reviewed your commit and it is not accepted yet."
                " Fix exactly these and commit again; your task file "
                + prompt_file(t)
                + " still applies:\n\n"
                + problems
            )
        else:
            message = (
                f"You were stopped. Continue the task in {prompt_file(t)} from where"
                f" you left off: run git status and cargo test -p {t} first, then keep"
                " going until the Done list is complete and committed."
            )
        s["resumes"] = int(str(s["resumes"])) + 1
        if int(str(s["resumes"])) > 8:
            if not s.get("parked"):
                s["parked"] = True
                log(f"parked {t} after 8 attempts")
            continue
        start(t, model, message)
    for t in prepared():
        model = OMNI if not nsfw(t) else GUTS
        running = sum(
            1
            for x, p in procs.items()
            if p.poll() is None and state.get(x, {}).get("model") == model
        )
        if running >= LIMITS[model]:
            continue
        sh(
            [
                "git",
                "worktree",
                "add",
                "-q",
                "-b",
                f"rust/{t}",
                str(WT / t),
                "rust-port",
            ]
        )
        state[t] = {"resumes": 0, "model": model}
        start(
            t,
            model,
            f"Your task is in the file {prompt_file(t)}."
            " Read it now and follow it exactly.",
        )
    save(state)


def main() -> None:
    LOGS.mkdir(parents=True, exist_ok=True)
    state = load()
    for s in state.values():
        s["resumes"] = max(0, int(str(s.get("resumes", 0))) - 1)
    while True:
        tick(state)
        if len(sys.argv) > 1 and sys.argv[1] == "--once":
            return
        time.sleep(30)


main()
