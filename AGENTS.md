## State
Check `docs/MAP.md` for porting progress and `docs/UNPORTED.md` for remaining extensions. Consult accepted ADRs in `docs/DECISIONS.md` and terms in `docs/GLOSSARY.md` before reopening a decision. Extension briefs live in `docs/agents/` and supporting research in `docs/research/`.

## Standing Rules
- **No comments.** Only `// INFALLIBLE: <why>`, `// SAFETY: <why>`, and `#!` shebangs are permitted.
- **Do not loosen lints.** Preserve `Cargo.toml`, `clippy.toml`, `pyproject.toml`, and the Biome and strict TypeScript settings in `sources/comix/js/`. New crates must set `workspace = true` under `[lints]`. Use `#[expect(...)]` with a reason, never `#[allow(...)]`.
- **Rust.** No `unsafe`. Keep functions under 100 lines. No production `unwrap`, `expect`, or `panic!` without `// INFALLIBLE:` justification. Use `cargo add` and `cargo remove` for dependencies.
- **Python.** Use Ruff and ty exclusively. No mypy or Pyright.
- **Porting proof (ADR-003).** Before starting a port, run `python3 sources/record/record.py replay <ext>` and verify that the original passes. The Rust port must match the same cases. Never edit cases or tapes by hand. Record them again when necessary.

## Known Toolchain & Crate Gotchas
- Install Comix dependencies once with `(cd sources/comix/js && bun install --frozen-lockfile)`.
- The checker uses `cargo nextest` when available and falls back to `cargo test`. Full test output goes to `target/check-tests.log`.

## Verification Gates (Run After Every Commit)
Run this command from the repository root unless the post-commit hook already ran it. On Windows, use `py -3 scripts/check.py` or `python scripts/check.py`.

```sh
python3 scripts/check.py
```

## Resume Checklist
1. Run `git status` and confirm the current branch.
2. Review `docs/MAP.md` and the relevant ADRs, research, and extension brief. Check `docs/UNPORTED.md` when choosing a port.
