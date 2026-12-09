# Task: left-out mangathemesia sites

Read rust/agents/engine-brief.md first and follow it, with these changes: the engine already exists and is merged, so you **extend** it; you do not start a new crate.

- Crate: rust/mangathemesia (engine type `mangathemesia::MangaThemesia`), already serving its other sites from sites/*.json. Every existing recorded case must keep passing.
- Kotlin theme: lib-multisrc/mangathemesia/.
- Sites (9), as src/<lang-dir>/<site-dir>; each has a recording in rust/record/<site-dir>/<lang> and must replay: en/rokaricomics, es/bloomscans, es/mangatv, id/luvyaa, id/apkomik, id/astralscans, id/komiktap, id/mangacan, id/mangasusu.
- tests/cases.rs already expects 11 replayed sites; do not edit it.

## How
- Read each site's Kotlin class. Express its overrides as Site fields (values) or `Quirk` variants (code), reusing an existing field or quirk when one already fits. Name quirks after the behaviour, not the site.
- Rate limits (`rateLimit`) are the host's concern: ignore them.
- An interceptor that only adds headers or cookies: a Site field or quirk. One that decodes or descrambles images: implement it in the crate (the `image` crate with only jpeg/png/webp features is allowed as a dependency of this crate; add AES or other pure-Rust crypto crates the same way if a site decrypts data).
- Leave a site out (no JSON) and list it in the report only if it needs a login to browse, a WebView, or a JS engine.
- Keep the diff small: no refactor of existing code beyond what a new quirk needs.
