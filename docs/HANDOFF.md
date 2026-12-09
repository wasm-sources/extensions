# Handoff (2026-12-05, checkpoint after Comix)

- State: [MAP.md](MAP.md). HentaiFox (33/33) and Comix (23/23) are ported and gated; comparison rules in ADR-010.
- Next: wire both into the server (server ADR-023/024): the registry prefers a Rust source when one exists for an installed extension, with the kill switch `RUST_ANYTHING_UNIT_<NAME>=original`; then live smoke tests against the sites.
- Not covered by cases: Comix WAF challenge path, key rotation (x-build-id, key_retired), 502 retry.
- Known server bug: the host returns manga.url = null after a details fetch while source-api SManga.url is a String, so JvmSource::manga_update with details fails to decode.
- Re-record: `python rust/record/record.py record <ext>`, then `replay` twice.
