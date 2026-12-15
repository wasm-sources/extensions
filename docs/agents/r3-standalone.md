# Task: port five standalone extensions (upstream b33ebd8c)

Read docs/agents/standalone-brief.md first and follow it, with these path changes:
- `rust/<x>` in the brief means `sources/<x>` in this worktree (crates, `sources/record/`, `sources/ext-common`). Run cargo from the worktree root.
- The original Kotlin is under `upstream/`: `upstream/src/<lang>/<name>/`, plus keiyoushi helpers in `upstream/core/` and libraries in `upstream/lib/`.
- Reference standalone crates: sources/mangakatana, sources/hentaifox, sources/okutoon (and sources/bakaloli for the scaffold shape).

The orchestrator scaffolded each crate (Cargo.toml, extension.json, src/wasm.rs, tests/cases.rs, tests/extension_json.rs, a stub src/lib.rs). The recordings replay cleanly against the original. For a multi-language extension, `new(lang, ...)` must build every language listed in src/wasm.rs.

| Crate | Type in tests/cases.rs | Original | Recorded |
| --- | --- | --- | --- |
| sources/achymanga | `achymanga::Achymanga` | upstream/src/all/achymanga | sources/record/achymanga/ (en es) |
| sources/xasiatalbums | `xasiatalbums::Xasiatalbums` | upstream/src/all/xasiatalbums | sources/record/xasiatalbums/ (all) |
| sources/hiveworks | `hiveworks::Hiveworks` | upstream/src/en/hiveworks | sources/record/hiveworks/ (en) |
| sources/ichijou | `ichijou::Ichijou` | upstream/src/es/ichijou | sources/record/ichijou/ (es) |
| sources/komikucom | `komikucom::Komikucom` | upstream/src/id/komikucom | sources/record/komikucom/ (id) |

Work through them in this order. `name`, `lang`, `baseUrl` and the id come from each build.gradle.kts and must match `01-info.json`. Remove Cargo.toml dependencies you do not use with `cargo remove`; add the ones you need with `cargo add`.

Done means, for each crate: `cargo test -p <crate>` passes, `cargo fmt -p <crate>` and `cargo clippy -p <crate> --all-targets -- -D warnings` are clean. If one crate cannot pass, leave it as far as you got, say why, and go on with the next.
