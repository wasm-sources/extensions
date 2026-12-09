# Task: heancms engine

Read rust/agents/engine-brief.md first and follow it exactly.

- Crate: rust/heancms (lib name `heancms`), engine type `heancms::HeanCms`. Add `"heancms"` to the members in rust/Cargo.toml, before `"store"`.
- Kotlin theme: lib-multisrc/heancms/ (its build.gradle.kts gives `baseVersionCode`).
- Recorded sites (must replay N/N): rust/record/luascans, rust/record/omegascans.
- Sites (2), as src/<lang-dir>/<site-dir>; write sites/<site-dir>.json for each: en/luascans, en/omegascans.
