# WASM Extensions (Rust): agent guide

Read first: [docs/MAP.md](docs/MAP.md), [docs/DECISIONS.md](docs/DECISIONS.md), [docs/GLOSSARY.md](docs/GLOSSARY.md), `docs/research/`. Same Rust lint/idiom rules as the server repo.

## Rules
- Rust: fmt, clippy pedantic `-D warnings`, tests; no `unsafe`; no production unwrap/expect/panic (only `// INFALLIBLE:`); functions under 100 lines; `#[expect]` never `#[allow]`; `cargo add`/`cargo remove`; no code comments except `// INFALLIBLE:` and `// SAFETY:`.
- **JavaScript: never write plain `.js`.** Code that runs inside rquickjs (shims, bundler stubs) is written in TypeScript, built with `bun build` and checked with `biome check`; the Rust crate embeds the built output (ADR-009).
- Python (`sources/record/`): format and lint with `ruff format` / `ruff check --fix`, type-check with `ty check`; no mypy/pyright.
- Lint configs (user-set, do not loosen): `pyproject.toml` (ty all rules error; ruff E,F,B,I,UP,ANN,RUF), clippy unwrap_used/expect_used/panic/todo/unimplemented = deny (`clippy.toml` allows them only in tests), biome + strict tsconfig in `sources/comix/js`.
- Proof (ADR-003): `python sources/record/record.py replay <ext>` must pass for the original before a port starts; the Rust port must match the same cases. Never edit recorded cases or tapes by hand; record again instead.
- Bulk agent: themes (branch `main`) use agy `Gemini 4 Neon (Medium)` (`--sandbox --mode auto`), at most 4 at once; standalone uses opencode `gutsai/deepseek-v4.1-flash-1017:free#high`, at most 7 at once; one git worktree per theme, brief `docs/agents/engine-brief.md` + `docs/agents/<theme>.md`; review and gate every result. Agents never record, never edit cases, tapes or tests/cases.rs, and never read env vars, credentials or files outside their worktree.
