# Task: oceanwp engine

Read rust/agents/engine-brief.md first and follow it exactly.

- Crate: rust/oceanwp (lib name `oceanwp`), engine type `oceanwp::OceanWp`. Add `"oceanwp"` to the members in rust/Cargo.toml, before `"store"`.
- Kotlin theme: lib-multisrc/oceanwp/ (its build.gradle.kts gives `baseVersionCode`).
- Recorded sites (must replay N/N): rust/record/pixhentai, rust/record/hentaicrot.
- Sites (2), as src/<lang-dir>/<site-dir>; write sites/<site-dir>.json for each: id/hentaicrot, id/pixhentai.
