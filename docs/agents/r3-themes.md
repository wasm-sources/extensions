# Task: two new theme engines and two site additions (upstream b33ebd8c)

Read docs/agents/engine-brief.md first and follow it, with these path changes:
- `rust/<x>` in the brief means `sources/<x>` in this worktree (crates, `sources/record/`, `sources/ext-common`, `sources/yiimanga`, `sources/hentaifox`). Run cargo from the worktree root.
- The original Kotlin is under `upstream/`: `upstream/lib-multisrc/<theme>/`, `upstream/src/<lang>/<site>/`, keiyoushi helpers in `upstream/core/`, libraries in `upstream/lib/`.
- Package `versionCode` = 106000 + theme `baseVersionCode` + site `versionCode` (see sources/mangawork/sites/apecomics.json for an example).

The recordings replay cleanly against the original. tests/cases.rs in every engine below is fixed (it already expects the new site count); do not edit it.

Do the parts in this order; run `cargo test -p <crate>` after each before moving on.

1. **sources/mangak** (new engine, type `mangak::MangaK`, theme upstream/lib-multisrc/mangak). Scaffolded: Cargo.toml, src/wasm.rs, tests/cases.rs, stub src/lib.rs. Write src/sites.rs, the engine and sites/<site>.json for: en/comizy, en/mangabuddy (name "MangaK", explicit id), en/toonilyme (name "ToonTop", explicit id; its Kotlin class overrides behaviour, express it as quirks). Recorded: sources/record/{comizy,mangabuddy,toonilyme}/en.
2. **sources/scanreader** (new engine, type `scanreader::ScanReader`, theme upstream/lib-multisrc/scanreader). Same scaffold. Sites: fr/hentaiscanreader, fr/scanreader. Recorded: sources/record/{hentaiscanreader,scanreader}/fr.
3. **sources/mangawork** (existing engine): add sites/pizzariascan.json for pt/pizzariascan (explicit id). Its Kotlin class overrides theme behaviour: add quirk variants (or new optional Site fields with serde defaults) without changing behaviour for the existing site apecomics. Recorded: sources/record/pizzariascan/pt-BR.
4. **sources/mangathemesia** (existing engine): add sites/goonscans.json for ar/goonscans. Its Kotlin class overrides theme behaviour: add quirks without changing behaviour for the 16 already-recorded sites. Recorded: sources/record/goonscans/ar.

For 3 and 4, the existing crates may be edited (that is the exception to the brief's "only your crate" rule), but every previously passing case must still pass.

Done means, for each crate: `cargo test -p <crate>` passes, `cargo fmt -p <crate>` and `cargo clippy -p <crate> --all-targets -- -D warnings` are clean. If one part cannot pass, leave it as far as you got, say why, and go on with the next.
