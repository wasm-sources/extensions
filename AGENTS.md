## Rules
- Rust: fmt, clippy pedantic `-D warnings`, tests; no `unsafe`; no production unwrap/expect/panic (only `// INFALLIBLE:`); functions under 100 lines; `#[expect]` never `#[allow]`; `cargo add`/`cargo remove`; no code comments except `// INFALLIBLE:` and `// SAFETY:`.
- Python (`sources/record/`): format and lint with `ruff format` / `ruff check --fix`, type-check with `ty check`; no mypy/pyright.
- Lint configs (user-set, do not loosen): `pyproject.toml` (ty all rules error; ruff E,F,B,I,UP,ANN,RUF), clippy unwrap_used/expect_used/panic/todo/unimplemented = deny (`clippy.toml` allows them only in tests), biome + strict tsconfig in `sources/comix/js`.
- Proof (ADR-003): `python sources/record/record.py replay <ext>` must pass for the original before a port starts; the Rust port must match the same cases. Never edit recorded cases or tapes by hand; record again instead.
