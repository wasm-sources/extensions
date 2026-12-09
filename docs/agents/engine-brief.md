# Theme engine brief (shared by every theme crate)

You port one Kotlin multisrc theme to a Rust **engine**: one crate that builds one `.wasm` and serves every site of the theme from a JSON **descriptor** (server ADR-030, extensions ADR-019). Your task file names the crate, the engine type, the Kotlin theme and the sites. You work alone in this git worktree; commit to the current branch when done.

## Read first
- rust/AGENTS.md (Rust rules) and rust/research/scraper-vs-jsoup.md, rust/research/source-ids-prefs.md.
- **The reference engine rust/yiimanga**: src/sites.rs (Site struct, `descriptor`, `site`, `source_id`), src/wasm.rs, sites/*.json, tests/cases.rs, Cargo.toml (`crate-type = ["cdylib", "rlib"]`). Copy its shape exactly.
- rust/hentaifox for how a source uses `ext_common::Net`, filters, preferences, `scraper` and the injected clock.
- The original: every file in lib-multisrc/<theme>/ plus its build.gradle.kts (`baseVersionCode`), the keiyoushi helpers it uses under core/src/main/kotlin/keiyoushi/, and every site directory in your task (build.gradle.kts and Kotlin class).
- Ground truth (read-only): rust/record/<site>/<lang>/*.json and tape/ for the recorded sites in your task.

## Contract
- The recordings are already verified against the original by the orchestrator: do **not** run `rust/record/record.py` (record or replay) and do not look for the original JARs; the AGENTS.md replay prerequisite is met for every recorded site in your task.
- `<crate>::sites::Site`: `#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]`, `#[serde(rename_all = "camelCase", deny_unknown_fields)]`. Required fields `id: i64`, `name`, `lang`, `base_url`; `version_id` defaults to 1. Add the theme's constructor arguments and overridable values as fields with serde defaults equal to the Kotlin defaults.
- Site classes that override theme methods with real code: add a `quirks: Vec<Quirk>` field (`#[serde(default)]`) where `Quirk` is a `#[serde(rename_all = "camelCase")]` enum in sites.rs; each variant is one named behaviour implemented in the engine. A site never ships code. If a site needs behaviour you cannot express this way, leave its JSON out and list it in your report.
- `<crate>::sites::{descriptor, site, source_id}` exactly as in yiimanga, and `<Engine>::new(site: Site, net: Net, now: Arc<dyn Fn() -> i64 + Send + Sync>)` implementing `ext_common::api::Source`.
- src/wasm.rs: copy yiimanga's, changing only the engine type; `#[cfg(target_arch = "wasm32")] mod wasm;` in lib.rs.
- sites/<site-dir>.json, one per site in your task, file name = the site directory name:
  `{"package": {"pkg": "eu.kanade.tachiyomi.extension.<lang-dir>.<site-dir>", "name": <keiyoushi name>, "lang": <lang-dir>, "versionCode": <theme baseVersionCode + site versionCode>, "contentWarning": SAFE 0 | MIXED 1 | NSFW 2}, "sites": [ {one object per source block} ]}`.
  `id` is what Kotlin computes (`source_id(name, lang, versionId)` with the source name, which defaults to the extension name) unless the site class overrides `id`; a test in sites.rs checks every id against `source_id` except sites whose Kotlin class sets an explicit id.
- tests/cases.rs is written for you and fixed: it replays every site JSON that has a rust/record/<site-dir>/<lang> folder. Do not edit it.

## Done means
1. `cargo test -p <crate>` (from rust/) passes every recorded case. Fix the port, never the cases; port the original's behaviour faithfully, bugs included.
2. `cargo fmt -p <crate>` and `cargo clippy -p <crate> --all-targets -- -D warnings` are clean.
3. Unit tests: sites.rs checks every descriptor parses and its id; tests for non-trivial parsing helpers.
4. Do **not** build for wasm32 or in release mode; the orchestrator builds every engine in one batch.
5. Do not commit or stage: git cannot write this worktree's index from the sandbox. Leave the changes in the working tree; the orchestrator reviews and commits them.

## Never
- Edit anything outside rust/<crate>/ except rust/Cargo.lock (through cargo). Never edit rust/record/**, tests/cases.rs, other crates, AGENTS.md, DECISIONS.md or lint configs.
- Write recorded results into the code, weaken or skip tests.

## Safety (hard rules)
- Never print, echo, inspect or test environment variables, and never read files under the home directory (~/.config, ~/.ssh, ~/.codex, AppData) or anything outside this worktree. A command that would do so is forbidden even to "check".
- No network except cargo fetching crates. No curl, wget, git push.

## Report format
Paste verbatim the last lines of `cargo clippy -p <crate> --all-targets -- -D warnings` and the `test result:` lines of `cargo test -p <crate>`, then: sites written (count), sites left out with the reason, quirks added, anything in the original you could not reproduce.
