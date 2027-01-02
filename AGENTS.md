## State
Check `docs/MAP.md` for porting progress and `docs/UNPORTED.md` for remaining extensions. Consult accepted ADRs in `docs/DECISIONS.md` and terms in `docs/GLOSSARY.md` before reopening a decision. Extension briefs live in `docs/agents/` and supporting research in `docs/research/`.

## Standing Rules
- **No comments.** No comments are permitted in Rust or Python source files (except `#!` shebangs).
- **Do not loosen lints.** Preserve `Cargo.toml`, `clippy.toml`, `pyproject.toml`, and the Biome and strict TypeScript settings in `sources/comix/js/`. New crates must set `workspace = true` under `[lints]`. Use `#[expect(...)]` with a reason, never `#[allow(...)]`.
- **Rust.** No `unsafe`. Keep functions under 100 lines. No production `unwrap`, `expect`, `panic!`, or `unreachable!` without `#[expect(..., reason = "...")]`. Use `cargo add` and `cargo remove` for dependencies.
- **Python.** Use Ruff and ty exclusively. No mypy or Pyright.
- **Error handling:** do not silently drop `Result`s (`let _ = ...`, `.ok()`, `.unwrap_or_default()`) on stateful/persistence paths, and propagate typed errors (`?` / `Error::from`) instead of erasing to `String`.
- **Porting proof (ADR-003).** Before starting a port, run `python3 sources/record/record.py replay <ext>` and verify that the original passes. The Rust port must match the same cases. Never edit cases or tapes by hand. Record them again when necessary.

## Known Toolchain & Crate Gotchas
- Install Comix dependencies once with `(cd sources/comix/js && bun install --frozen-lockfile)`.
- The checker uses `cargo nextest` when available and falls back to `cargo test`. Full test output goes to `target/check-tests.log`.

## Verification Gates (Run After Every Commit)
Run `scripts/check.py` from the repository root unless the post-commit hook already ran it. On Windows, use `py -3 scripts/check.py` or `python scripts/check.py`.

```sh
python3 scripts/check.py --changed
python3 scripts/check.py --since HEAD~1
python3 scripts/check.py -p <crate>
python3 scripts/check.py
```

- Use `--changed` (working tree), `--since <ref>`, or repeatable `-p <crate>` for fast scoped checks while iterating on individual extensions. Scoped mode resolves `sources/record/<ext>/` and `icons/` back to their owning standalone or theme crate and automatically escalates to the full workspace if `Cargo.toml`, `clippy.toml`, `ext-common`, or `ext-webview` changed.
- Run bare `python3 scripts/check.py` for full workspace verification before final sweeps or shared-crate changes.

## Resume Checklist
1. Run `git status` and confirm the current branch.
2. Review `docs/MAP.md` and the relevant ADRs, research, and extension brief. Check `docs/UNPORTED.md` when choosing a port.

## Knowledge Graph (graphify)
- A prebuilt knowledge graph lives in `graphify-out/` (`GRAPH_REPORT.md`, `graph.json`, `graph.html`).
- For architectural, cross-module, or "what calls/connects to X?" questions, check `graphify-out/GRAPH_REPORT.md` or run `graphify query "<question>"` (or `graphify path "<A>" "<B>"` / `graphify explain "<node>"`) before grepping raw files.
- Code changes auto-refresh the graph via the git `post-commit` hook; for doc changes, run `/graphify . --update`.
