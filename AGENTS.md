# WASM Extensions (Rust): agent guide

Read first: [docs/MAP.md](docs/MAP.md), [docs/DECISIONS.md](docs/DECISIONS.md), [docs/GLOSSARY.md](docs/GLOSSARY.md), `docs/research/`. Same Rust lint/idiom rules as the server repo.

## Rules
- Rust: fmt, clippy pedantic `-D warnings`, tests; no `unsafe`; no production unwrap/expect/panic (only `// INFALLIBLE:`); functions under 100 lines; `#[expect]` never `#[allow]`; `cargo add`/`cargo remove`; no code comments except `// INFALLIBLE:` and `// SAFETY:`.
- **JavaScript: never write plain `.js`.** Code that runs inside rquickjs (shims, bundler stubs) is written in TypeScript, built with `bun build` and checked with `biome check`; the Rust crate embeds the built output (ADR-009).
- Python (`sources/record/`): format and lint with `ruff format` / `ruff check --fix`, type-check with `ty check`; no mypy/pyright.
- Lint configs (user-set, do not loosen): `pyproject.toml` (ty all rules error; ruff E,F,B,I,UP,ANN,RUF), clippy unwrap_used/expect_used/panic/todo/unimplemented = deny (`clippy.toml` allows them only in tests), biome + strict tsconfig in `sources/comix/js`.
- Proof (ADR-003): `python sources/record/record.py replay <ext>` must pass for the original before a port starts; the Rust port must match the same cases. Never edit recorded cases or tapes by hand; record again instead.
- Bulk workers use only Claude Haiku 5.5 with High effort. Assign at least five extensions per batch to reuse context. Keep at most four theme workers or seven standalone workers active. Use one git worktree per theme on `main` with `docs/agents/engine-brief.md` and `docs/agents/<theme>.md`. Review and gate every result. Log failures in `docs/UNPORTED.md` and defer retries. Do not automatically escalate to Astra.
- Agents never record, never edit cases, tapes or tests/cases.rs, and never read env vars, credentials or files outside their worktree.
