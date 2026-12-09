# Standalone extension brief (one crate = one extension)

You port standalone Kotlin extensions (src/<lang>/<name>/, no multisrc theme) to Rust crates that build one `.wasm` each (server ADR-030, extensions ADR-019). Your task file lists the extensions. You work alone in this git worktree.

## Read first
- rust/AGENTS.md (Rust rules), rust/research/scraper-vs-jsoup.md, rust/research/source-ids-prefs.md.
- rust/hentaifox (src/*.rs) for how a source uses `ext_common::Net`, filters, preferences, `scraper` and the injected clock, and rust/comix for a standalone crate with extension.json and src/wasm.rs.
- The original: every file under src/<lang>/<name>/ (build.gradle.kts and all Kotlin), plus any keiyoushi helpers it uses under core/src/main/kotlin/keiyoushi/ and any lib/ it depends on.
- Ground truth (read-only): rust/record/<name>/<lang>/*.json and tape/.

## What is already in each crate (written by the orchestrator, do not edit)
- Cargo.toml (add dependencies only with `cargo add` from rust/<name>), extension.json (package, source ids from the original), src/wasm.rs, tests/cases.rs, tests/extension_json.rs.
- src/lib.rs is yours. It must export the type named in tests/cases.rs with `pub fn new(lang: &str, net: Net, now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self` implementing `ext_common::api::Source`, and keep `#[cfg(target_arch = "wasm32")] mod wasm;`.

## Contract
- The recordings are already verified against the original by the orchestrator: do **not** run rust/record/record.py and do not look for the original JARs.
- `info()` returns exactly what rust/record/<name>/<lang>/01-info.json holds (id, name, lang, supportsLatest, isConfigurable, displayName, baseUrl, homeUrl).
- Port the original faithfully, bugs included: same requests (URLs, headers that change the response, form bodies), same parsing, same filters and preferences (keys and defaults), same errors. Fix the port, never the cases.
- Requests must match the recorded tape names: the tape lookup is by request, so build URLs exactly as Kotlin does.

## Done means
1. `cargo test -p <name>` (from rust/) passes for every crate in your task.
2. `cargo fmt -p <name>` and `cargo clippy -p <name> --all-targets -- -D warnings` are clean.
3. Unit tests for non-trivial parsing helpers (date parsing, URL building), not copies of recorded data.
4. Do **not** build for wasm32 or in release mode.
5. Do not commit or stage. Leave changes in the working tree; the orchestrator reviews and commits them.

If an extension cannot pass (the original needs a WebView, login, JS evaluation, or a response that is not on the tape), stop working on it, leave its src/lib.rs as far as you got, and say why in the report. Then go on with the next one.

## Never
- Edit anything outside rust/<name>/ of the crates in your task except rust/Cargo.lock (through cargo). Never edit rust/record/**, tests/*.rs, extension.json, src/wasm.rs, other crates, AGENTS.md, DECISIONS.md, rust/Cargo.toml or lint configs.
- Write recorded results into the code (no hardcoded titles, URLs or JSON from the cases), weaken, skip or `#[ignore]` tests.
- Code comments (only `// INFALLIBLE:` and `// SAFETY:` are allowed), `#[allow]` (use `#[expect]` with a reason only if unavoidable), unwrap/expect/panic outside tests, `unsafe`.

## Safety (hard rules)
- Never print, echo, inspect or test environment variables, and never read files under the home directory (~/.config, ~/.ssh, AppData) or anything outside this worktree. A command that would do so is forbidden even to "check".
- No network except cargo fetching crates. No curl, wget, git push, git commit.

## Report format
For each crate: paste verbatim the last line of `cargo clippy -p <name> --all-targets -- -D warnings` and the `test result:` lines of `cargo test -p <name>`. Then list crates you could not finish, each with the reason.
