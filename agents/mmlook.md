# Task: mmlook engine

Read rust/agents/engine-brief.md first and follow it exactly.

- Crate: rust/mmlook (lib name `mmlook`), engine type `mmlook::MmLook`. Add `"mmlook"` to the members in rust/Cargo.toml, before `"store"`.
- Kotlin theme: lib-multisrc/mmlook/ (its build.gradle.kts gives `baseVersionCode`).
- Recorded sites (must replay N/N): rust/record/rumanhua, rust/record/dumanwu.
- Sites (2), as src/<lang-dir>/<site-dir>; write sites/<site-dir>.json for each: zh/dumanwu, zh/rumanhua.
