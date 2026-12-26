# Decisions

Server side: koma-reader/koma-server DECISIONS.md ADR-023 (no JVM), ADR-024 (source-api), ADR-025.

## ADR-001: Rust ports implement the server's Source trait
Status: accepted (2026-12-05)
Context: The server (koma-server) has a Rust `Source` trait; its JVM host runs Kotlin extensions only until each has a port.
Decision: Each extension is a library crate in `rust/<name>` implementing `suwayomi_source_api::Source`, linked statically into the server (server ADR-024). Kotlin sources stay as reference only.
Consequences: No runtime plugin loading yet.

## ADR-002: Scope
Status: superseded by ADR-011
Decision: Comix (src/en/comix) and HentaiFox (src/all/hentaifox, with only the parts of lib-multisrc/galleryadults it uses). Other extensions and other galleryadults sites are out of scope.

## ADR-003: Equivalence bar
Status: accepted (2026-12-05)
Context: The sites are live and change; the original has no tests.
Decision: Ground truth is the original extension run in the server's JVM extension host against saved site responses (no network). Its outputs (manga pages, details, chapters, page lists, image URLs, filters, preferences) are recorded once as JSON; the Rust port must produce the same JSON, key order ignored. Live-site smoke tests run separately and do not gate.
Consequences: A unit's cases are only as wide as its saved responses; error paths need saved error responses too.

## ADR-004: Same source ids and preference keys
Status: accepted (2026-12-05)
Decision: Each port keeps the original source id (per language) and preference keys and values, so existing library entries and settings keep working.

## ADR-005: reqwest and scraper
Status: accepted (2026-12-05)
Decision: reqwest (as in the server) replaces okhttp/cronet, `scraper` replaces jsoup, serde replaces kotlinx.serialization.
Consequences: Where Comix depends on cronet's network fingerprint, see rust/research/comix-network.md.

## ADR-006: Comix Turnstile fails with a clear error
Status: accepted (2026-12-05)
Context: The Kotlin source passes the WAF challenge with a WebView (KCEF, a JVM browser).
Decision: On a WAF challenge the port returns an error telling the user to open the site in a browser. No headless browser. FlareSolverr may come in a later ADR.

## ADR-007: Checkpoints and cutover
Status: accepted (2026-12-05)
Decision: Stop for the user after HentaiFox and after Comix. When a Rust port exists, the server uses it instead of the JVM extension; `RUST_ANYTHING_UNIT_<NAME>=original` sends it back.

## ADR-008: Bulk agent
Status: superseded by ADR-015
Decision: Mechanical work goes to `agy -p "<prompt>" --model "Gemini 4 Neon (Low)"` (no `--effort`); every result is reviewed and gated before merge. Agents never read env vars, credentials or files outside their worktree.

## ADR-009: rquickjs for Comix's apicore key, shims in TypeScript
Status: accepted (2026-12-05)
Context: Comix reads its signing key by evaluating apicore-*.js in QuickJS with bundler shims (ApicoreKey.kt; research/comix-network.md section 4).
Decision: Use rquickjs (the same QuickJS engine). Any JS we write for it (shims) is TypeScript, built with bun and checked with biome; no hand-written .js.
Consequences: The comix crate builds QuickJS from C (MSVC is installed).

## ADR-010: How recorded cases are compared
Status: accepted (2026-12-05)
Context: ADR-003 needs a concrete comparison; some recorded values cannot match byte for byte.
Decision: ext-common's case runner compares JSON exactly except: `date_upload` within 10 s (relative dates, clock pinned to the recording time); a recorded `url: null` (host artifact after a details fetch) matches any URL; `chapter_number` compared as the same f32 value (SChapter.chapter_number is f32; Kotlin prints the shortest f32 text); errors compared by host error code, plus the HTTP status for HTTP errors, not by message text.
Consequences: Any further relaxation needs a new ADR approved by the user.

## ADR-011: Scope is the whole repo, in waves (supersedes ADR-002)
Status: accepted (2026-12-05)
Context: 1,724 extensions; about 900 are thin subclasses of 86 multisrc themes.
Decision: Port everything in waves, themes first. A unit is a theme plus its sites with no overrides, or one standalone extension. Sites that override theme code become their own units later. WebView, Turnstile and JS-engine extensions go last and fail with a clear error, as in ADR-006.
Consequences: ADR-002 no longer limits scope.

## ADR-012: Wave 1 and wave 2
Status: superseded by ADR-017
Decision: Wave 1 is zeistmanga, mangacatalog, yiimanga, pizzareader and foolslide, one agent each. Wave 2 is Madara and MangaThemesia, each split across agents by area (listing/search, details/chapters, pages/filters/preferences).

## ADR-013: A theme is proved by two live sites
Status: accepted (2026-12-05)
Decision: A theme port is done when it matches the recorded cases (ADR-003, ADR-010) of 2 live sites with no overrides. Every other site with no overrides is enabled by its id and base URL alone. The theme is one crate in `rust/<theme>` and each site is a constructor argument.
Consequences: Sites with no overrides that were not recorded have no cases of their own.

## ADR-014: Dead and Cloudflare-blocked sites are skipped
Status: accepted (2026-12-05)
Decision: A site that cannot be recorded (down, or a Cloudflare challenge) is marked `blocked` in MAP.md and skipped, and another site with no overrides provides the theme's cases.

## ADR-015: Bulk agent is opencode with DeepSeek, high reasoning (supersedes ADR-008)
Status: accepted (2026-12-05)
Decision: Up to 5 concurrent `opencode run -m gutsai/deepseek-v4.1-flash-1017:free --auto` jobs with `OPENCODE_CONFIG=rust/agents/opencode.json` (reasoningEffort high). Each job works in its own git worktree and branch and only writes Rust in its unit's crate. The orchestrator builds APKs, records cases, reviews, gates, and merges one branch at a time. Agents never record, never edit cases or tapes, and never read env vars, credentials or files outside their worktree.
Consequences: Agents run with `--standalone` (a private server that inherits the blanked environment; the shared service would not), secret env vars set empty, and the permission denials in rust/agents/opencode.json, as the server port does since its 2026-12-04 secret leak. Reports must paste raw clippy and test lines.

## ADR-016: Checkpoint after each wave
Status: superseded by ADR-018
Decision: Stop for the user after each wave (extends ADR-007).

## ADR-017: One agent per theme, from a recorded queue (supersedes ADR-012)
Status: accepted (2026-12-05)
Context: Splitting one crate across several agents means merging changes to the same files, and the user wants throughput.
Decision: Each theme goes to one agent. The queue after wave 1 is madara, mangathemesia, wpcomics, iken, zinmangaart, uzaymanga, masonry, zmanga, solomanga, mmrcms, yiimadara, liliana, guya, manga18, goda, gattsu, sinmh. Before a theme starts, the orchestrator records 2 live sites with no overrides (official jars from the repo index; a missing-manga URL derived from the first popular entry).

## ADR-018: Five agents nonstop (supersedes ADR-016)
Status: accepted (2026-12-05)
Context: The user has a deadline and asked for 5 agents running at all times.
Decision: When an agent finishes, the next recorded theme starts at once. Review, gate and merge happen while the others run. Status reports go to the user without pausing the pipeline.


## ADR-019: Extensions are separate, sandboxed WASM packages
Status: accepted (2026-12-05)
Context: Old Tachiyomi was taken down for serving both the reader and the extensions. The server must work with no extensions and no JVM.
Decision:
- Separation: the server ships no scrapers and no store URL, and the server repo has no dependency on the extensions repo (`rust_ports.rs`, the path deps and the CI checkout go). The extensions repo moves to its own GitHub organization; `source-api` moves to its own repo.
- Loading: extensions are WASM components run by `wasmtime` in the server, with a WIT interface generated from `source-api`. Network goes through a host import (the server's client); no file or env access; `fetch_page`/`fetch_thumbnail` return bytes.
- Delivery: stores are added by URL (`extensionStores`), none by default. The index keeps the keiyoushi format plus `wasm`, `sha256` and `engine`. One package per extension; theme sites are JSON descriptors over shared engines (`sites.rs` becomes JSON), sites that need code ship a small `.wasm` (comix keeps rquickjs inside its own `.wasm` if the test build works).
- Signing and hosting (fetchdeck pattern): CI builds every package and signs `index.json` with Ed25519 (`index.json.sig`, with a `sequence` against rollback); the key exists only as a CI secret. The site deploys to GitHub Pages. The server pins the store key on first add.
- Compatibility: source IDs stay as Kotlin computes them. An opt-in JVM bridge loads APKs; a `.wasm` with the same `pkgName` and source IDs is offered as an update that replaces the APK and keeps the library.
- Order: change `source-api` (bytes, network host import, WIT), then hentaifox as the first `.wasm` loaded by the server; other ports wait for that pilot.
- Store format (2026-12-06): the signed `index.json` is the store-v2 object the server already reads (`name`, `badgeLabel`, `signingKey`, `contact`, embedded `extensionList`) plus `sequence`; each extension adds `wasm` (URL relative to the index), `sha256` (hex) and `engine` (WIT major, 1). `signingKey` is the base64 Ed25519 public key, `index.json.sig` the base64 signature of the exact bytes. Pins (key, last sequence) live in `<rootDir>/extensions/stores.json`, not the DB, so the Kotlin-compatible `extensionstore` row can keep refreshing. A store without a valid `.sig` stays listable but its extensions cannot be installed.
- Theme engines (2026-12-06): the WIT exports `configure(descriptor)`, called before `manifest` (empty for standalone extensions; `export_extension!` ignores it, `export_engine!` builds its sources from it). A store entry with a `descriptor` installs its engine once as `<rootDir>/extensions/engines/<sha256>.wasm` and the site as `<pkg>.json` (`{engine, descriptor}`); the descriptor is `{package: {pkg, name, lang, versionCode, contentWarning}, sites: [{id, name, lang, baseUrl, ...engine fields, quirks}]}`. Site-specific Kotlin code becomes named quirks in the engine, never code in the site. Pins moved to `.pins.json`.
Consequences: Extensions cannot touch the user's files or secrets. A lost or leaked signing key means users re-pin the store. Pages limits: 1 GB site, about 100 GB/month bandwidth; switch to keiyoushi's `repo`-branch pattern only if full rebuilds get slow.

## ADR-020: Challenges: Cloudflare in the server, site shields in ext-common
Status: accepted (2026-12-06); supersedes the "no FlareSolverr" part of ADR-006
Decision: Cloudflare and Turnstile are solved by the server (server ADR-031: FlareSolverr-compatible service in `HostHttp`); extensions never handle them. Site-specific JS shields (Sucuri, WebShield, Imunify360, DDoS-Guard) get small `ext-common` helpers, pure Rust or rquickjs, only when a ported site needs one. Sites blocked under ADR-014 by Cloudflare are re-recorded once a solver is available.

## ADR-021: Opt-in WebView for browser-dependent readers
Status: accepted (2026-12-26)

A reader can depend on JavaScript that changes independently of its HTML. Mangaraw.best runs a rotating decoder and writes the image URLs to the DOM. Reimplementing that decoder would couple the extension to each revision.

Enable the `webview` feature on `ext-common` and use `export_webview_extension!` or `export_webview_engine!` for these sources. The `extension-v4` world imports `suwayomi:extension/webview@0.1.0` alongside HTTP and keeps the `suwayomi:extension/source-v3@0.1.0` export. Existing v3 packages continue to work on hosts without WebView. Browser sessions run in the host. ADR-020 still governs Cloudflare and Turnstile.

Use `ext_common::webview` for HTML rendering, page evaluation, request capture, origin storage and cookies. For multi-step flows, `with_session` closes the session on success and error. It preserves the operation error if close also fails. Mangaraw.best blocks image loads and off-site HTTP requests, waits for the site's script to return a page array or an error, then downloads images through host HTTP.

The workspace uses the published `suwayomi-source-api` 0.4.0 from `koma-server` at `e3530da` without a local Cargo patch.

### Verification

- The store skips components that import WebView unless their crate is in `VERIFIED_WEBVIEW` in `sources/store/src/main.rs`. Add a crate only after original-host replay and live CDP verification both pass. Verified crates: `mangarawbest`, `yupmanga`, `reimanga`, `spyfakku`, `procomic`, `webtoonlib`, and `imperiomanhwa`.
- Native offline tests use `webview_tape`. Each JSON session holds its open options, optional open error and ordered calls with arguments and `Ok` or `Err` outcomes. `RecordingWebView` delegates to a browser and exposes an in-memory snapshot via `tape()`. `TapeWebView` checks exact arguments and order per session. Call `verify()` after the test to catch unused sessions and steps and the first mismatch even if the caller handled the error. Transcripts can contain cookies, storage and response bodies. Keep live captures private.
- Check release components with `wasm-tools component wit`. Build a v3 package alongside the pilot to check that Cargo feature unification does not give that package a WebView import.
- For live verification use an isolated server root and a Chromium host connected via the Chrome DevTools Protocol (CDP). Open a real chapter, confirm the DOM produces ordered URLs and a nonempty image download, and confirm sessions close on both success and failure. Check the browser user agent, cookies and same-site script requests against the Kotlin behavior. The WIT interface provides blocking and capture but cannot proxy individual requests through the extension's HTTP client.
- Synthetic transcripts test the guest contract. Original-host replay under ADR-003 and live CDP verification are separate evidence. The headless JVM host cannot run Kotlin’s `runWebView`. For Mangaraw.best v1.6.2, `skip_page_list` skips the browser step and its dependent image lookup. The JVM and Rust replay all 19 HTTP cases, including both missing-title errors.

### Mangaraw.best verification on 2026-12-26

Koma v0.4.0 (`e3530da`) and Chrome 159 over CDP returned 28 popular titles and 899 chapters for Kingdom. Chapter 898 produced 19 distinct HTTPS URLs in DOM order from `1.jpg` through `19.jpg`. The second page returned HTTP 200 with 429,336 bytes of `image/jpeg`. A missing chapter returned HTTP 404 and timed out waiting for the JavaScript condition. Both reader tabs closed. The shared remote context persisted until server shutdown, then Chrome reported zero isolated contexts.

The document and same-host scripts used the host HTTP user agent and cookies without an Android package header. Chrome blocked off-site scripts. One site XHR set `X-Requested-With: XMLHttpRequest`. Unlike the Kotlin client proxy, Chromium sends allowed requests directly. No browser transcripts or cookie values are stored in the fixtures.

### Wave 1-3 WebView verification on 2026-12-27

Tested all 15 new WebView crates end-to-end against Koma v0.4.0 (`e3530da`, plus a local lone-surrogate CDP JSON fix in `koma-server/source-host/src/webview/cdp.rs`), Chrome 159 over CDP, and Byparr (for Cloudflare-protected listings). All 15 release WASMs import `suwayomi:extension/webview@0.1.0`; `dilar`, `madara`, and `yiimanga` remain v3-only with no WebView import leak.

Six crates (seven packages) passed live chapter page resolution and nonempty image download and were added to `VERIFIED_WEBVIEW`:

- `yupmanga` (`es/yupmanga`): 24 popular titles, 1 chapter, 115 ordered pages via live WebView DOM reader (`with_session`), p0 = 19,476 bytes (`image/webp`).
- `reimanga` (`en/reimanga`): 100 popular titles, 114 chapters, 67 ordered pages, p0 = 34,066 bytes (`image/webp`).
- `spyfakku` (`en/spyfakku`): 24 popular titles, 1 chapter, 27 ordered pages, p0 = 3,246,895 bytes (`image/png`).
- `procomic` (`ar/procomic`): 12 popular titles, 124 chapters, 16 ordered pages via live WebView DOM reader (`with_session`), p0 = 385,017 bytes (`image/avif`).
- `webtoonlib` (`en/webtoonlib`): 40 popular titles, 94 chapters, 11 ordered pages, p0 = 151,144 bytes (`image/avif`).
- `imperiomanhwa` (`en/coffeemangaunoriginal`, `es/emperorscan`): live-verified on `coffeemangaunoriginal` — 24 popular titles, 131 chapters, 140 ordered pages via live WebView reader (`with_session`), p0 = 54,644 bytes (`image/webp`).

Nine crates remain out of `VERIFIED_WEBVIEW` pending live chapter clearance:

- `allanime`, `codearc`, `araznovel`, `hentaicube`, `crunchyscanst`, `japscan`: popular listings and chapters succeeded (using Byparr where needed), and CDP stayed connected through Turnstile POST payloads with clean tab closure once `cdp.rs` sanitized lone UTF-16 surrogates, but Cloudflare Turnstile presented an interactive checkbox under automated CDP Chrome (headless and headed on Xvfb) instead of auto-issuing a token.
- `comikey`: popular listings and free chapters (`hide_locked_chapters=true`) succeeded, but `fetchChapterPages` timed out at 30s (`Timed out decrypting image links`) because Firebase App Check (reCAPTCHA Enterprise) did not issue an IndexedDB token in automated Chrome.
- `bilimanga`: popular listings and chapters succeeded, but live `www.bilimanga.net/read/...` rejected chapter reads with a server-side desktop-UA block (`不支持電腦端查看，請在高級設置中更換移動端UA標識`).
- `lxhentai`: popular listings and chapters succeeded, but live `lxmanga.top` migrated its inline viewer script from hex-XOR arrays (expected by upstream `216ab6d473` and this port) to base64 arrays (`Không giải mã được viewer`).
