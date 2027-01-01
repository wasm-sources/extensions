# Unported upstream extensions

**283 of 1,734 upstream extensions still need a Rust implementation.** The other 1,451 have a Rust port (83.7%). Three of those use a different package ID, so 286 upstream packages lack an exact ID match.

Compared [upstream main at `d39460e4fa`](https://github.com/keiyoushi/extensions-source/tree/d39460e4fa) with local `sources/` on 2026-12-19, after the sync from `b33ebd8cff` (77 upstream commits).

| Implementation status | Extensions |
|---|---:|
| Standalone Rust port with matching package ID | 770 |
| Shared Rust engine with matching package ID | 678 |
| Shared Rust engine with a different package ID | 3 |
| Missing standalone port | 201 |
| Missing theme site | 67 |
| **Total** | **1,734** |

## Port feasibility

**Start with the 95 Doable extensions.** Another 88 are candidates for partial ports. Check guest access on 41 before committing to a port. The remaining 44 have an account or browser dependency in the upstream workflow.

| Status | Count | What to do |
|---|---:|---|
| Doable | 95 | Try recording and replay first. No account or WebView requirement was found for ordinary use. |
| Limited | 88 | Target public content first. Expect gaps such as locked chapters, bookmarks or browser history. |
| Check | 41 | Verify guest access, server setup or a conditional challenge before deciding. |
| Account | 6 | Defer anonymous use. The source expects credentials or a signed-in session. |
| WebView | 32 | Defer full parity without browser support. The source uses browser rendering, storage or verification. |
| Both | 6 | Defer until both account access and a browser session are available. |
| **Total** | **268** | |

These are estimates from the upstream Kotlin code and shared themes. “Doable” means no identified account or browser blocker. The site may still be offline or fail replay. A browser challenge may only occur on some requests. FlareSolverr does not provide account access or replace browser-dependent readers.

A login prompt for a paid chapter does not by itself block public chapters. Similarly, only sites that use a shared browser helper inherit that dependency. For example, `all/manhwadashraw` calls Madara’s `renderChapterDocument`. Other Madara sites do not automatically get the WebView label.

## Port log

### 2027-01-01 Upstream sync to `a7ee4751fb` (tachiyomix 1.7)

Synced the workspace from `216ab6d473` to `a7ee4751fb` (427 upstream commits, 854 upstream extension directories touched; 1,842 total upstream extensions vs 1,455 local packages across 770 standalone crates and 685 shared theme-engine sites). See [UPSTREAM-SYNC-a7ee4751fb.md](UPSTREAM-SYNC-a7ee4751fb.md) for the full breakdown:

- Removed 4 discontinued extensions (`dilib`, `hangtruyenonline`, `eromuse/eightmuses`, `mangathemesia/rizzcomic`).
- Synced 56 theme engines, 70 functional standalone crates, and 320 metadata/chapter standalone crates to tachiyomix 1.7.
- Live re-recorded and upgraded 112 standalone crates to pure 1.7 recorded cases (27 crates kept on 1.6 tapes due to live Cloudflare/Byparr HTTP 500, empty popular pages, geo/UA blocks, or replay timestamp drift).
- Full workspace verification passed (`python3 scripts/check.py`: formatting, zero-comment check, ruff/ty/biome/tsc, native and `wasm32-wasip2` Clippy with `-D warnings`, and all 6,758 workspace tests).

### 2026-12-27 WebView sweep (23 extensions ported across 16 crates)

Audited all 55 WebView-classified upstream extensions against `216ab6d473` (using Byparr where Cloudflare challenges applied) and ported all 23 recordable extensions across 16 crates (420 verified original-host cases plus `TapeWebView` and crypto unit tests):

- **Shared WebView theme engines (2 crates, 9 sites)**: [crunchyscanst](../sources/crunchyscanst) (`fr/crunchyscanunoriginal`, `fr/japscanst`, `fr/kanakonohast`, `fr/mangadraftst`, `fr/mangasoriginesst`, `fr/sushiscanst`, `fr/universotakust` — 80 recorded cases across 5 live sites) and [imperiomanhwa](../sources/imperiomanhwa) (`en/coffeemangaunoriginal`, `es/emperorscan` — 17 recorded cases).
- **Standalone WebView crates (13 crates)**: [tr/araznovel](../sources/araznovel) (15 cases), [es/yupmanga](../sources/yupmanga) (12), [all/comikey](../sources/comikey) (64 across 4 languages), [vi/hentaicube](../sources/hentaicube) (18 — standalone WebView crate so `sources/madara` stays v3-only), [es/codearc](../sources/codearc) (19), [en/allanime](../sources/allanime) (17), [fr/japscan](../sources/japscan) (12), [vi/lxhentai](../sources/lxhentai) (14), [en/reimanga](../sources/reimanga) (17), [en/spyfakku](../sources/spyfakku) (18, including page list), [ar/procomic](../sources/procomic) (12), [en/webtoonlib](../sources/webtoonlib) (15), and [zh/bilimanga](../sources/bilimanga) (78).
- **Pure v3 crypto crate (1 crate)**: [ar/dilar](../sources/dilar) (14 cases) — upstream migrated to pure HTTP with P-256 ECIES/AES-GCM decryption and no longer requires WebView.
- **WASM and store status**: All 15 WebView crates import `suwayomi:extension/webview@0.1.0` and export `suwayomi:extension/source-v3@0.1.0`; `dilar`, `yiimanga` and `madara` remain v3-only with no WebView import leak. Per [ADR-021](DECISIONS.md#adr-021-opt-in-webview-for-browser-dependent-readers), 6 live-CDP-verified WebView crates (7 packages: `yupmanga`, `reimanga`, `spyfakku`, `procomic`, `webtoonlib`, and `imperiomanhwa`) were promoted to `VERIFIED_WEBVIEW` alongside `mangarawbest`, and `dilar` publishes as pure v3. The other 9 WebView crates remain excluded from `VERIFIED_WEBVIEW` (`allanime`, `codearc`, `araznovel`, `hentaicube`, `crunchyscanst`, `japscan` hit interactive Turnstile/captcha gates under automated CDP Chrome; `comikey` timed out waiting for Firebase App Check in automated Chrome; `bilimanga` hit a live server-side desktop-UA block; `lxhentai` hit live viewer obfuscation drift past `216ab6d473`).
- **Remaining 32 unported WebView extensions**: 2 `pam` sites require Android `DisplayManager` virtual displays and touch `MotionEvent` swipes; 11 hang headless JVM recording inside `runWebViewBlocking` / WebView interceptors; 10 hit Cloudflare WAF hard blocks, geo-blocks (HTTP 451 / regional block), or AWS WAF 202 challenges even with Byparr; 7 fail live capture with DNS/TLS/404/connection/runtime errors; and 2 are missing from the upstream revision or Keiyoushi repo index.

### 2026-12-26 Mangaraw.best verified

The [ja/mangarawbest port](../sources/mangarawbest) matches all 19 HTTP cases recorded with v1.6.2. The headless JVM cannot run the reader. Live [ADR-021 verification](DECISIONS.md#adr-021-opt-in-webview-for-browser-dependent-readers) on Koma v0.4.0 confirmed 19 ordered pages, JPEG downloads and tab cleanup after success and failure. The store now includes this package.

### 2026-12-24 alternate-title retries at `216ab6d473`

Of the 43 packages updated in `c9ff76cf5`, 40 have at least one nonempty recorded page list. The JVM originals and Rust ports passed 103 fresh cases across Coolmic (10 pages), Karikari (76), MechaComic (10), Naver Comic (65), NiceOppai (16) and WarForRayuba (11). GitHub rate-limited the WarForRayuba catalog, so the recorder used a known title from the previous listing. Page counts measure returned URLs, not image downloads.

Three retries kept their previous recordings.

- `id/cosmicscansid` passed 17 JVM cases locally, including 105 page URLs. The portable recording stays unchanged because the image session requires private local state. Rust still lacks the image-session flow.
- `es/homocdrs` returned empty lists for both popular pages and an alternate search.
- `es/tmohentaiunoriginal` returned HTTP 403 even with Byparr. The browser response displayed the Cloudflare block page.

#### Local CosmicScansID replay

The original generates two fresh EC key pairs for each image session. The tape matches the complete POST body, and the response belongs to the recording's key exchange. The recorder uses a dedicated Java process for `tachiyomi-id.cosmicscansid-v1.6.5.jar`. Its local provider delegates key generation to SunEC, saves only the session pairs from the pinned extension's generator and restores them for offline playback. The generator class name is specific to this build. Check it again when updating the JAR.

On a POSIX machine with JDK 21, `python3 sources/record/record.py replay cosmicscansid` selects the private recording when present. Without it, the command uses the older portable fixture. The private recording lives in `sources/record/.local-replay/` with directory permissions 0700 and key permissions 0600. Keep this directory local. Never publish its contents. A new authorized recording via `python3 sources/record/record.py record cosmicscansid` replaces the private session and generates fresh keys. The ordinary Rust case suite uses only the portable fixture.

### 2026-12-19 sync (`b33ebd8cff`..`d39460e4fa`, 77 upstream commits, recorded with Byparr)

- **Theme engines updated (7)**: `koi` (removed artificial JVM stack limit after upstream possessive regex fix; added `WpRestPages` quirk for `tusachxinhxinh`; re-recorded `soaicacomic`, `medamtruyen`, `tusachxinhxinh`), `gigaviewer` (`shonenjumpplus` magazine support + ASCII whitespace fix), `mangak` (`initialChapter.pages` fallback), `natsuid` (`kiryuu` v8 domain + `customBaseUrl` preference + `<br>` wholeText + empty author/artist parity), `madara` (`truyentranhdammy` domain, `gedecomix` redesign, `topcomicporno` `madara-quill` redesign, new `th/mangasuper` with `ThaiRelativeDates`), `mangathemesia` (removed `tr/gafeland`), `blossomscans` (converted to shared theme engine with `sites/blossomscans.json` on `.fr` and new `sites/noblescans.json`).
- **Standalone crates updated (11)**: `olympusscanlation`, `banglamanga`, `submanhwa`, `mangahere`, `doudoudoujin`, `hattoriscans`, `mitaku`, `manwa`, `manta`, `manhwashot`, `leermangaesp`.
- **New standalone crates (4)**: `tr/gafeland` (moved off `mangathemesia`), `vi/fapmanga`, `vi/dede`, `fr/nebulascans`.
- **Deferred / failed original recording or replay under ADR-003**:
  - `es/echomanga` (new): timed out in host after `manga-detail` (200 OK).
  - `all/mangafire`: hung in host after homepage fetch (key-reading path).
  - `fr/rimuscans`, `en/teamshadowi`, `fr/mangasoriginesfr` (Mangas Kaï), `zh/xipimanhua`, `id/mgkomik`, `id/bacami`: original recording/replay failed or timed out even with Byparr; existing ports kept on last passing recordings.
  - **Tachiyomix 1.7 API** (`Fetch.MEDIA` / page music on `webtoons`, `navercomic`, `dongmanmanhua`, `shonensemanal`; `SManga` reading mode, banner, trackers, content rating): deferred until `koma-server/source-api` and the recording host expose 1.7 fields.

Of the original 200 Doable extensions, 42 passed verification across 849 recorded cases. Four have deferred reader issues. For the other 154, recording returned no pages for 114, original replay failed for 38 and two failed to load. Mark a port Done after the original and Rust implementations pass the same cases, package tests, formatting, Clippy and a WASM build. Move completed ports out of the missing list and update the counts.

| Upstream path | Extension | Original replay | Rust verification | Status |
|---|---|---:|---|---|
| `en/zipcomic` | ZipComic | 14/14 | 14/14, tests, fmt, Clippy, WASM | Done |
| `en/teamshadowi` | Team Shadowi | 16/16 | 16/16, tests, fmt, Clippy, WASM | Done |
| `es/mangamx` | MangaOni | 16/16 | 16/16, tests, fmt, Clippy, WASM | Done |
| `es/orckumangas` | OrckuMangas | 17/17 | 17/17, tests, fmt, Clippy, WASM | Done |
| `es/lectortmoonlineunoriginal` | LectorTmo.online (unoriginal) | 16/16 | 16/16, tests, fmt, Clippy, WASM | Done |
| `vi/mimi` | MiMi | 18/18 | 18/18, tests, fmt, Clippy, WASM | Done |
| `vi/mimihentai` | MiMiHentai | 15/15 | 15/15, tests, fmt, Clippy, WASM | Done |
| `en/manhwaread` | ManhwaRead | 25/25 | 25/25, tests, fmt, Clippy, WASM | Done |
| `fr/bigsolo` | BigSolo | 13/13 | 13/13, tests, fmt, Clippy, WASM | Done |
| `en/mangabolt` | MangaBolt | 15/15 | 15/15, tests, fmt, Clippy, WASM | Done |
| `en/manhwalike` | Manhwalike | 69/69 | 69/69, tests, fmt, Clippy, WASM | Done |
| `en/silentquill` | SilentQuill | 15/15 | 15/15, tests, fmt, Clippy, WASM | Done |
| `ar/arabtoons` | Arab Toons | 24/24 | 24/24, tests, fmt, Clippy, WASM | Done |
| `ar/mangabab` | Manga Bab | 13/13 | 13/13, tests, fmt, Clippy, WASM | Done |
| `fr/punkrecords` | Punk Records | 13/13 | 13/13, tests, fmt, Clippy, WASM | Done |
| `id/ikiru` | Ikiru | 17/17 | 17/17, tests, fmt, Clippy, WASM | Done |
| `en/pornhwa18` | Pornhwa18 | 13/13 | 13/13, tests, fmt, Clippy, WASM | Done |
| `en/pornhwadbreader` | PornhwaDB Reader | 21/21 | 21/21, tests, fmt, Clippy, WASM | Done |
| `it/hentaiarchive` | HentaiArchive | 12/12 | 12/12, tests, fmt, Clippy, WASM | Done |
| `pt/astratoons` | Astratoons | 19/19 | 19/19, tests, fmt, Clippy, WASM | Done |
| `en/buttsmithy` | buttsmithy | 12/12 | 12/12, tests, fmt, Clippy, WASM | Done |
| `en/kemonocafe` | Kemono Café | 12/12 | 12/12, tests, fmt, Clippy, WASM | Done |
| `th/mangablackcat` | MangaBlackCat | 13/13 | 13/13, tests, fmt, Clippy, WASM | Done |
| `th/bullymanga` | Bully Manga | 44/44 | 44/44, tests, fmt, Clippy, WASM | Done |
| `en/dynasty` | Dynasty Scans | 17/17 | 17/17, tests, fmt, Clippy, WASM | Done |
| `all/vinnieVeritas` | Vinne Veritas - CCC | 24/24 | 24/24, tests, fmt, Clippy, WASM | Done |
| `all/inkrush` | Inkwell | 34/34 | 34/34, tests, fmt, Clippy, WASM | Done |
| `en/divascans` | Diva Scans | 19/19 | 19/19, tests, fmt, Clippy, WASM | Done |
| `en/drakescans` | Drake Scans | 19/19 | 19/19, tests, fmt, Clippy, WASM | Done |
| `en/elftoon` | Elf Toon | 19/19 | 19/19, tests, fmt, Clippy, WASM | Done |
| `en/kaynscans` | Kayn Scans | 19/19 | 19/19, tests, fmt, Clippy, WASM | Done |
| `en/noveldex` | NovelDex | 19/19 | 19/19, tests, fmt, Clippy, WASM | Done |
| `en/valirscans` | Valir Scans | 19/19 | 19/19, tests, fmt, Clippy, WASM | Done |
| `zh/jiuermanhua` | 92Manhua | 18/18 | 18/18, tests, fmt, Clippy, WASM | Done |
| `zh/manhuadui` | YKMH | 18/18 | 18/18, tests, fmt, Clippy, WASM | Done |
| `ko/cookmana` | Cookmana | 42/42 | 42/42, tests, fmt, Clippy, WASM | Done |
| `all/cosplaytele` | CosplayTele | 51/51 | 51/51, tests, fmt, Clippy, WASM | Done |
| `all/comicomoe` | Comico.moe | 16/16 | 16/16, tests, fmt, Clippy, WASM | Deferred |
| `all/dragonballmultiverse` | Dragon Ball Multiverse | 13/13 | 13/13, tests, fmt, Clippy, WASM | Deferred |
| `all/mangamillion` | Manga Million | 13/13 | 13/13, tests, fmt, Clippy, WASM | Deferred |
| `all/pornpics` | PornPics | 14/14 | 14/14, tests, fmt, Clippy, WASM | Done |
| `all/mangaclub` | Manga Club | 12/12 | 12/12, tests, fmt, Clippy, WASM | Done |
| `all/mangamulti` | Manga Multi | 12/12 | 12/12, tests, fmt, Clippy, WASM | Done |
| `ar/hentaislayer` | Hentai Slayer | 13/13 | 13/13, tests, fmt, Clippy, WASM | Done |
| `zh/jiulingmanhua` | 90Manhua | 18/18 | 18/18, tests, fmt, Clippy, WASM | Done |
| `all/lectorhentai` | Lector Hentai | 16/16 | 16/16 on the 2026-12-14 recording (see the sync table) | Done |

### Sync to `b33ebd8cff` (2026-12-15)

The sync re-recorded 179 extensions at `b33ebd8cff`: the 17 ported extensions that changed upstream, the 11 unported extensions that changed upstream and the Doable backlog. 86 originals replayed their own recording; 93 did not, mostly because the replayed requests differ from the recorded ones (filter or session state carried between requests). The 32 extensions below pass the same cases in Rust: 14 existing ports updated to the new originals, 2 rewritten because upstream moved them off their theme (Hayalistic from Madara, Magus Manga from Iken) and 16 new ports.

| Upstream path | Extension | Original replay | Rust verification | Status |
|---|---|---:|---|---|
| `en/mangakatana` | MangaKatana | 14/14 | 14/14, tests, fmt, Clippy, WASM | Done |
| `es/nartag` | Rncalation | 16/16 | 16/16, tests, fmt, Clippy, WASM | Done |
| `id/cosmicscansid` | CosmicScans | 16/16 | 16/16, tests, fmt, Clippy, WASM | Done |
| `ja/pixivcomic` | Pixiv Comic | 13/13 | 13/13, tests, fmt, Clippy, WASM | Done |
| `zh/vomic` | vomic | 15/15 | 15/15, tests, fmt, Clippy, WASM | Done |
| `id/hwago` | Hwago | 16/16 | 16/16, tests, fmt, Clippy, WASM | Done |
| `id/lumoskomik` | LumosKomik | 16/16 | 16/16, tests, fmt, Clippy, WASM | Done |
| `ar/mangalek` | Mangalek | 19/19 | 19/19, tests, fmt, Clippy, WASM | Done |
| `ar/mangastarz` | Manga Starz | 19/19 | 19/19, tests, fmt, Clippy, WASM | Done |
| `vi/jellycomics` | Jelly Comics | 19/19 | 19/19, tests, fmt, Clippy, WASM | Done |
| `en/lagoonscans` | Lagoon Scans | 17/17 | 17/17, tests, fmt, Clippy, WASM | Done |
| `vi/doctruyen3q` | DocTruyen3Q | 15/15 | 15/15, tests, fmt, Clippy, WASM | Done |
| `en/ezmanga` | EZmanga | 16/16 | 16/16, tests, fmt, Clippy, WASM | Done |
| `en/qiscans` | Qi Scans | 16/16 | 16/16, tests, fmt, Clippy, WASM | Done |
| `tr/hayalistic` | Hayalistic | 16/16 | 16/16, tests, fmt, Clippy, WASM | Done |
| `en/magusmanga` | Magus Manga | 17/17 | 17/17, tests, fmt, Clippy, WASM | Done |
| `tr/okutoon` | OkuToon | 17/17 | 17/17, tests, fmt, Clippy, WASM | Done |
| `tr/piescans` | Piescans | 14/14 | 14/14, tests, fmt, Clippy, WASM | Done |
| `en/luminaretranslations` | Luminare Translations | 17/17 | 17/17, tests, fmt, Clippy, WASM | Done |
| `es/jeazscans` | Jeaz Scans | 19/19 | 19/19, tests, fmt, Clippy, WASM | Done |
| `all/lectorhentai` | Lector Hentai | 16/16 | 16/16, tests, fmt, Clippy, WASM | Done |
| `ar/hijala` | Hijala | 12/12 | 12/12, tests, fmt, Clippy, WASM | Done |
| `en/rizzcomic` | Rizz Comic | 13/13 | 13/13, tests, fmt, Clippy, WASM | Done |
| `th/mangakimi` | MangaKimi | 12/12 | 12/12, tests, fmt, Clippy, WASM | Done |
| `all/manhwadashraw` | Manhwa-raw | 19/19 | 19/19, tests, fmt, Clippy, WASM | Done |
| `en/setsuscans` | Setsu Scans | 19/19 | 19/19, tests, fmt, Clippy, WASM | Done |
| `es/manhwalatino` | Manhwa-Latino | 19/19 | 19/19, tests, fmt, Clippy, WASM | Done |
| `pt/portalyaoi` | Portal Yaoi | 14/14 | 14/14, tests, fmt, Clippy, WASM | Done |
| `pt/yaoifanclub` | Yaoi Fan Club | 19/19 | 19/19, tests, fmt, Clippy, WASM | Done |
| `th/doodmanga` | Doodmanga | 14/14 | 14/14, tests, fmt, Clippy, WASM | Done |
| `th/manhuabug` | ManhuaBug | 13/13 | 13/13, tests, fmt, Clippy, WASM | Done |
| `th/manhwabreakup` | ManhwaBreakup | 14/14 | 14/14, tests, fmt, Clippy, WASM | Done |

Known gaps: Cosmic Scans ID ports the new page list but not the sealed image-session flow (no recorded case exercises it). Pixiv Comic store volumes and Vomic related titles remain unsupported. Luminare Translations and Jeaz Scans build genre filters from the listing page the browse request already loads. Upstream removed HDoujin, SchaleNetwork (both replaced by Koakuma), MeTruyen18, MoeTruyen Suicao and TruyenTini; the last two had Rust ports, which this sync deletes.

CosplayTele, MangaOni, ManhwaRead and OrckuMangas use UTC+7 for chapter dates to match the recording host. Upstream uses the device time zone, so timestamps can differ on other hosts.

OrckuMangas can omit the genre parameter when the original loads filters slowly. Its original replay passed 17/17 in isolation after one parallel run missed the first search. The current WASM source interface cannot expose related titles from MiMiHentai, Inkwell, Dynasty Scans or VineTheme.

English Dynasty Scans uses the `dynastyscans` crate because `dynasty` already serves the Spanish extension. Buttsmithy renders text covers locally as SVG. The original uses Android text rendering.

Cookmana normalizes Hangul jamo in chapter titles. Other combining characters can differ from upstream. SinMH uses the refreshed category positions, so clients should reset filters before changing the sort order.

VineTheme searches use filter positions after the genre and tag lists load. The recorder refreshes the list before testing searches on those six sites.

Comico.moe, Dragon Ball Multiverse, Lector Hentai, Manga Club, Manga Million, Manga Multi and PornPics have English recordings only. Their descriptors list all upstream source IDs. Dragon Ball Multiverse includes two French sources, with a separate ID for the parody edition.

PornPics supports browsing and reading. Direct URL lookup is missing and preference changes last only for the current instance.

Manga Multi’s Portuguese language override remains untested. Mangaverse supports basic emphasis and line breaks in descriptions. Hentai Slayer and 90Manhua use site-specific crates.

Four ports remain deferred because of reader gaps. Three passed replay without exercising the missing image processing. Lector Hentai failed the page-list case. The missing list gives the reason for each deferral.

### Follow-up ports at `b33ebd8cff` (2026-12-15)

The 28 standalone ports and six sites on five new shared engines pass 948 recorded cases. Original replay results are from the December 14 run. FastScan loads genres on the first filter request and shows them after reset.

| Upstream path | Extension | Original replay | Rust verification | Status |
|---|---|---:|---|---|
| `all/cloudinsect` | CloudInsect | 12/12 | 12/12, tests, fmt, Clippy, WASM | Done |
| `all/comicomoe` | Comico.moe | 16/16 | 16/16, tests, fmt, Clippy, WASM | Done |
| `all/doudoudoujin` | DouDouDoujin | 12/12 | 12/12, tests, fmt, Clippy, WASM | Done |
| `all/dragonballmultiverse` | Dragon Ball Multiverse | 13/13 | 13/13, tests, fmt, Clippy, WASM | Done |
| `all/manhuarm` | Manhuarm | 20/20 | 20/20, tests, fmt, Clippy, WASM | Done |
| `all/novelcool` | NovelCool | 97/97 | 97/97, tests, fmt, Clippy, WASM | Done |
| `all/yaoime` | Yaoi.me | 437/437 | 437/437, tests, fmt, Clippy, WASM | Done |
| `ar/mangadar` | MangaDar | 13/13 | 13/13, tests, fmt, Clippy, WASM | Done |
| `en/bakaloli` | Bakaloli | 8/8 | 8/8, tests, fmt, Clippy, WASM | Done |
| `en/hentaifull` | HentaiFull | 15/15 | 15/15, tests, fmt, Clippy, WASM | Done |
| `en/mangamtl` | Manga MTL | 23/23 | 23/23, tests, fmt, Clippy, WASM | Done |
| `en/streamexunoriginal` | StreameX (unoriginal) | 9/9 | 9/9, tests, fmt, Clippy, WASM | Done |
| `en/toonz` | Toonz/Toonx | 15/15 | 15/15, tests, fmt, Clippy, WASM | Done |
| `en/visionhaze` | Vision Haze | 12/12 | 12/12, tests, fmt, Clippy, WASM | Done |
| `es/manhwaonline` | ManhwaOnline | 20/20 | 20/20, tests, fmt, Clippy, WASM | Done |
| `es/submanhwa` | Submanhwa | 16/16 | 16/16, tests, fmt, Clippy, WASM | Done |
| `es/tmohentaiunoriginal` | TMOHentai (unoriginal) | 8/8 | 8/8, tests, fmt, Clippy, WASM | Done |
| `es/zonatmoorgunoriginal` | ZonaTMO.org (unoriginal) | 15/15 | 15/15, tests, fmt, Clippy, WASM | Done |
| `fr/lelscanvf` | Lelscan-VF | 8/8 | 8/8, tests, fmt, Clippy, WASM | Done |
| `fr/yureiscan` | Yurei Scan | 8/8 | 8/8, tests, fmt, Clippy, WASM | Done |
| `id/kiryuu` | Kiryuu | 13/13 | 13/13, tests, fmt, Clippy, WASM | Done |
| `id/komiknesia` | KomikNesia | 12/12 | 12/12, tests, fmt, Clippy, WASM | Done |
| `id/omicaso` | Omicaso | 9/9 | 9/9, tests, fmt, Clippy, WASM | Done |
| `ja/comicgrast` | Comic Grast | 7/7 | 7/7, tests, fmt, Clippy, WASM | Done |
| `pt/apecomics` | Capitoons | 12/12 | 12/12, tests, fmt, Clippy, WASM | Done |
| `pt/mangaflix` | Manga Flix | 8/8 | 8/8, tests, fmt, Clippy, WASM | Done |
| `pt/mangastop` | Manga Stop | 10/10 | 10/10, tests, fmt, Clippy, WASM | Done |
| `pt/sssscanlator` | Yomu Comics | 11/11 | 11/11, tests, fmt, Clippy, WASM | Done |
| `pt/yomumangas` | Yomu Mangás | 12/12 | 12/12, tests, fmt, Clippy, WASM | Done |
| `ru/mangachan` | MangaChan | 17/17 | 17/17, tests, fmt, Clippy, WASM | Done |
| `tr/mangaportali` | Manga Portalı | 13/13 | 13/13, tests, fmt, Clippy, WASM | Done |
| `vi/fastscan` | FastScan | 19/19 | 19/19, tests, fmt, Clippy, WASM | Done |
| `vi/vietmanhwa` | VietManhwa | 17/17 | 17/17, tests, fmt, Clippy, WASM | Done |
| `zh/cmanhua` | CManhua | 11/11 | 11/11, tests, fmt, Clippy, WASM | Done |

### Recording recovery ports at `b33ebd8cff` (2026-12-15)

The 16 packages from the 2026-12-15 recording check now have Rust ports that pass the same 592 recorded cases: nine standalone crates, two new shared engines (`mangak` for Comizy, MangaK and ToonTop; `scanreader` for Scan Reader and Hentai Scan Reader) and new sites on `mangawork` (PizzariaScan) and `mangathemesia` (Goon Scans).

| Upstream path | Extension | Original replay | Rust verification | Status |
|---|---|---:|---|---|
| `all/achymanga` | AchyManga | 214/214 | 214/214, tests, fmt, Clippy, WASM | Done |
| `all/comicklive` | Comick (Unoriginal) | 17/17 | 17/17, tests, fmt, Clippy, WASM | Done |
| `all/mangamillion` | Manga Million | 13/13 | 13/13, tests, fmt, Clippy, WASM | Done |
| `all/xasiatalbums` | Xasiat Albums | 71/71 | 71/71, tests, fmt, Clippy, WASM | Done |
| `ar/goonscans` | Goon Scans | 13/13 | 13/13, tests, fmt, Clippy, WASM | Done |
| `en/comizy` | Comizy | 25/25 | 25/25, tests, fmt, Clippy, WASM | Done |
| `en/hiveworks` | Hiveworks Comics | 20/20 | 20/20, tests, fmt, Clippy, WASM | Done |
| `en/mangabuddy` | MangaK | 25/25 | 25/25, tests, fmt, Clippy, WASM | Done |
| `en/toonilyme` | ToonTop | 25/25 | 25/25, tests, fmt, Clippy, WASM | Done |
| `es/fokascans` | FokaScans | 12/12 | 12/12, tests, fmt, Clippy, WASM | Done |
| `es/ichijou` | Ichijou Translations | 17/17 | 17/17, tests, fmt, Clippy, WASM | Done |
| `fr/hentaiscanreader` | Hentai Scan Reader | 13/13 | 13/13, tests, fmt, Clippy, WASM | Done |
| `fr/scanreader` | Scan Reader | 13/13 | 13/13, tests, fmt, Clippy, WASM | Done |
| `id/komikucom` | Komiku.com | 17/17 | 17/17, tests, fmt, Clippy, WASM | Done |
| `pt/pizzariascan` | PizzariaScan | 17/17 | 17/17, tests, fmt, Clippy, WASM | Done |
| `zh/mh160` | Manhua160 | 80/80 | 80/80, tests, fmt, Clippy, WASM | Done |

The Rust tape player now matches the host recorder: multipart form bodies are hashed with the fixed `recorded-form-boundary`, and the 13-digit cache-buster parameter is ignored for the hosts `HttpTape.kt` lists (`cv` on the MangaK API hosts, `_` on Xasiat and Astral Manga). MangaWork now marks details as initialized after a manga update and decodes percent-encoded URL paths like the Kotlin `urlWithoutDomain`. Hiveworks and Komiku.com use UTC+7 for absolute dates to match the recording host. Komiku.com flattens its genre group into checkboxes. Comick (Unoriginal) keeps search and latest cursors per instance like the original; a fresh instance asked for page N walks pages 1 to N-1 to recover the cursor.

## Package IDs to reconcile

These three sites match by name and base URL. Check package identity before treating them as drop-in updates. The table omits the common `eu.kanade.tachiyomi.extension.` prefix.

| Upstream path | Upstream package | Rust package | Rust descriptor |
|---|---|---|---|
| `en/brainrotcomics` | `en.aryascans` | `en.brainrotcomics` | [brainrotcomics.json](../sources/madara/sites/brainrotcomics.json) |
| `en/rackus` | `en.pmscans` | `en.rackus` | [rackus.json](../sources/mangathemesia/sites/rackus.json) |
| `en/violetscans` | `en.shojoscans` | `en.violetscans` | [violetscans.json](../sources/mangathemesia/sites/violetscans.json) |

## How to count ports

Count each upstream `src/<lang>/<slug>/build.gradle.kts` once, including multilingual packages. Use its `pkgName` override when present, otherwise use `<lang>.<slug>`. Match against `package.pkg` in `sources/*/extension.json` and `sources/*/sites/*.json` with a Rust crate behind each descriptor. Review unmatched IDs for renamed packages before counting missing ports.

Four local descriptors have no counterpart on this upstream revision and are excluded from coverage — `en/jinmangas`, `es/infrafandub`, `id/luvyaa` and `pt/bladetoons`.

Recordings alone do not count as implementations. This inventory measures code coverage by package. It does not verify build success, feature parity, live availability or Cloudflare access.

## Missing ports by upstream directory

**Recording check, 2026-12-15:** 16 unported packages replayed all 592 original cases offline and returned nonempty page lists (513 page entries). Four used existing recordings and 12 were newly recorded. These are original-extension results, not Rust verification; all 16 now have Rust ports (see the port log). A replayed HTTP error can match its recording; it does not prove the operation succeeded. The local run used Suwayomi v2.4.2373 without a challenge solver.

`all` is the multilingual directory. Each directory lists candidates first and blockers last. Recording notes reflect the 2026-12-12 run, updated by the 2026-12-14 run at `b33ebd8cff`. An empty page list means the recording could not prove reading works. The theme comes from upstream Gradle. A missing site may already have a shared Rust engine.

| Directory | Upstream | Implemented | Missing standalone | Missing theme sites | Total missing |
|---|---:|---:|---:|---:|---:|
| [all](#all-33) | 196 | 163 | 33 | 0 | 33 |
| [ar](#ar-3) | 62 | 59 | 3 | 0 | 3 |
| bg | 1 | 1 | 0 | 0 | 0 |
| bn | 1 | 1 | 0 | 0 | 0 |
| ca | 2 | 2 | 0 | 0 | 0 |
| cs | 2 | 2 | 0 | 0 | 0 |
| [de](#de-1) | 2 | 1 | 1 | 0 | 1 |
| [en](#en-48) | 479 | 431 | 33 | 15 | 48 |
| [es](#es-23) | 134 | 111 | 18 | 5 | 23 |
| [fr](#fr-14) | 63 | 49 | 9 | 5 | 14 |
| hi | 1 | 1 | 0 | 0 | 0 |
| [id](#id-9) | 96 | 87 | 7 | 2 | 9 |
| [it](#it-1) | 20 | 19 | 1 | 0 | 1 |
| [ja](#ja-28) | 158 | 130 | 26 | 2 | 28 |
| [ko](#ko-9) | 19 | 10 | 9 | 0 | 9 |
| [pt](#pt-29) | 133 | 104 | 21 | 8 | 29 |
| [ru](#ru-16) | 33 | 17 | 5 | 11 | 16 |
| [th](#th-3) | 54 | 51 | 2 | 1 | 3 |
| [tr](#tr-15) | 98 | 83 | 8 | 7 | 15 |
| [uk](#uk-1) | 7 | 6 | 0 | 1 | 1 |
| [vi](#vi-13) | 84 | 71 | 11 | 2 | 13 |
| [zh](#zh-22) | 83 | 61 | 14 | 8 | 22 |
| **Total** | **1,728** | **1,460** | **201** | **67** | **268** |

### all (33)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`all/danbooru`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/danbooru) | Danbooru | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`all/freeadultcomix`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/freeadultcomix) | Free Adult Comix | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`all/hennojin`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/hennojin) | Hennojin | Standalone | Doable | Recheck 2026-12-15: no usable page list. Replay alone does not establish reading coverage. |
| [`all/koakuma`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/koakuma) | Koakuma | Standalone | Doable | Replaces HDoujin and SchaleNetwork upstream. Original replay failed at `b33ebd8c`: the page-list request differs from the recording. |
| [`all/mangatoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/mangatoon) | MangaToon (Limited) | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`all/myreadingmanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/myreadingmanga) | MyReadingManga | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`all/swarm`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/swarm) | Swarm | Standalone | Doable | Recheck 2026-12-15: empty or absent page lists; replay misses POST /api/sp. |
| [`all/xcomic`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/xcomic) | XCOMIC | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`all/akuma`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/akuma) | Akuma | Standalone | Limited | Account-only filters, library or extra results |
| [`all/cubari`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/cubari) | Cubari | Standalone | Limited | WebView history lists, direct lookup separate |
| [`all/dlsite`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/dlsite) | DLsite | Standalone | Limited | Account-only filters, library or extra results |
| [`all/globalcomix`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/globalcomix) | GlobalComix | Standalone | Limited | Restricted titles or chapters |
| [`all/honeytoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/honeytoon) | Honeytoon | Standalone | Limited | Locked, paid or VIP content |
| [`all/hotcomics`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/hotcomics) | HotComics | Standalone | Limited | Locked, paid or VIP content |
| [`all/luscious`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/luscious) | Luscious | Standalone | Limited | Account-only filters, library or extra results |
| [`all/mangadotnet`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/mangadotnet) | MangaDot | Standalone | Limited | Account-only filters, library or extra results |
| [`all/mangasincensura`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/mangasincensura) | Mangas Sin Censura | Standalone | Limited | Restricted titles or chapters |
| [`all/mangaup`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/mangaup) | Manga UP! | Standalone | Limited | Browser account state for extra access |
| [`all/namicomi`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/namicomi) | NamiComi | Standalone | Limited | Browser account state for extra access |
| [`all/onisaga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/onisaga) | OniSaga | Standalone | Limited | Restricted titles or chapters |
| [`all/tappytoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/tappytoon) | Tappytoon | Standalone | Limited | Restricted titles or chapters |
| [`all/webcomics`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/webcomics) | Webcomics | Standalone | Limited | Browser account state for extra access |
| [`all/komga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/komga) | Komga | Standalone | Check | Private server or share setup and access policy |
| [`all/lanraragi`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/lanraragi) | LANraragi | Standalone | Check | Private server or share setup and access policy |
| [`all/mango`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/mango) | Mango | Standalone | Check | Private server or share setup and access policy |
| [`all/networkshare`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/networkshare) | Network Share | Standalone | Check | Private server or share setup and access policy |
| [`all/seanime`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/seanime) | Seanime | Standalone | Check | Private server or share setup and access policy |
| [`all/stashapp`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/stashapp) | StashApp | Standalone | Check | Private server or share setup and access policy |
| [`all/toonsutra`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/toonsutra) | Toonsutra | Standalone | Check | Guest session also uses browser storage |
| [`all/yabai`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/yabai) | Yabai | Standalone | Check | Browser challenge fallback |
| [`all/bookorbit`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/bookorbit) | BookOrbit | Standalone | Account | API credentials required |
| [`all/jellyfin`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/jellyfin) | Jellyfin | Standalone | Account | API credentials required |
| [`all/lunaranime`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/lunaranime) | Lunar Manga | Standalone | WebView | Blocked 2026-12-27: headless JVM recording hangs in `runWebViewBlocking` interceptor. |

### ar (3)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`ar/stellarsaber`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ar/stellarsaber) | StellarSaber | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`ar/duskoryvile`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ar/duskoryvile) | Duskoryvile | Standalone | Check | Session or credential check on request |
| [`ar/mangatek`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ar/mangatek) | MangaTek | Standalone | Check | Turnstile on protected overlays |

### de (1)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`de/mangatube`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/de/mangatube) | Manga Tube | Standalone | Doable | Retry 2026-12-15: HTTP 503 and an unexpected response on popular. |

### en (48)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`en/atsumaru`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/atsumaru) | Atsumaru | Standalone | Doable | Retry 2026-12-15: 27/28 replayed after loading filters. Random sort generates a fresh shuffle seed. |
| [`en/digitalcomicmuseum`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/digitalcomicmuseum) | Digital Comic Museum | Standalone | Doable | Retry 2026-12-15: HTTP 403 on popular; no page list. |
| [`en/gwtb`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/gwtb) | Gone with the Blastwave | Standalone | Doable | Retry 2026-12-15: DNS lookup failed on manga update. |
| [`en/hentai4free`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/hentai4free) | Hentai4Free | madara | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/mangafoxfun`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangafoxfun) | MangaFox.fun | mangahub | Doable | Retry 2026-12-15: filter results differed and the reader reported an API rate limit. |
| [`en/mangahereonl`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangahereonl) | MangaHere.onl | mangahub | Doable | Retry 2026-12-15: filter results differed and the reader reported an API rate limit. |
| [`en/mangahubio`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangahubio) | MangaHub | mangahub | Doable | Retry 2026-12-15: filter results differed and the reader reported an API rate limit. |
| [`en/mangakakalotfun`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangakakalotfun) | Mangakakalot.fun | mangahub | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/mangalix`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangalix) | MangaLix | Standalone | Doable | Recheck 2026-12-15: no usable page list. Replay alone does not establish reading coverage. |
| [`en/mangamob`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangamob) | Comivex | Standalone | Doable | Recheck 2026-12-15: HTTP 522 on popular. Replay alone does not establish reading coverage. |
| [`en/manganel`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/manganel) | MangaNel | mangahub | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/mangaonlinefun`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangaonlinefun) | MangaOnline.fun | mangahub | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/mangapandaonl`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangapandaonl) | MangaPanda.onl | mangahub | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/mangareadersite`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangareadersite) | MangaReader.site | mangahub | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/mangataro`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangataro) | MangaTaro | mangataro | Doable | Retry 2026-12-15: chapter request parameters changed during replay. |
| [`en/mangatoday`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangatoday) | MangaToday | mangahub | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/manhwaz`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/manhwaz) | ManhwaZ | Standalone | Doable | Recheck 2026-12-15: no usable page list. Replay alone does not establish reading coverage. |
| [`en/onemangaco`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/onemangaco) | 1Manga.co | mangahub | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/onemangainfo`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/onemangainfo) | OneManga.info | mangahub | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/oppaistream`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/oppaistream) | Oppai Stream | Standalone | Doable | Recheck 2026-12-15: HTTP 404 on popular. Replay alone does not establish reading coverage. |
| [`en/roliascan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/roliascan) | Rolia Scan | mangataro | Doable | Retry 2026-12-15: chapter request parameters changed during replay. |
| [`en/vyvymanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/vyvymanga) | VyvyManga | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/alphamanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/alphamanga) | Alpha Manga | Standalone | Limited | Restricted titles or chapters |
| [`en/bookwalker`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/bookwalker) | BookWalker | Standalone | Limited | Restricted titles or chapters |
| [`en/ebookrenta`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/ebookrenta) | EbookRenta | Standalone | Limited | Locked, paid or VIP content |
| [`en/hentaitnt`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/hentaitnt) | HentaiTnT | Standalone | Limited | Locked, paid or VIP content |
| [`en/inkr`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/inkr) | INKR | Standalone | Limited | Browser account state for extra access |
| [`en/kmanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/kmanga) | K Manga | Standalone | Limited | Browser account state for extra access |
| [`en/kodansha`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/kodansha) | Kodansha | Standalone | Limited | Locked, paid or VIP content |
| [`en/mangaplaza`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangaplaza) | MangaPlaza | Standalone | Limited | Restricted titles or chapters |
| [`en/mehgazone`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mehgazone) | Mehgazone | Standalone | Limited | Optional credentials |
| [`en/omoi`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/omoi) | Omoi | Standalone | Limited | Restricted titles or chapters |
| [`en/tapastic`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/tapastic) | Tapas | Standalone | Limited | Restricted titles or chapters |
| [`en/vizshonenjump`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/vizshonenjump) | VIZ | Standalone | Limited | Restricted titles or chapters |
| [`en/xomanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/xomanga) | XoManga | Standalone | Limited | Locked, paid or VIP content |
| [`en/doujinio`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/doujinio) | Doujin.io - J18 | Standalone | Check | Login redirect or access guard, test guest reading |
| [`en/rosesquadscans`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/rosesquadscans) | Rose Squad Scans | madara | Check | Login redirect or access guard, test guest reading |
| [`en/webnovel`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/webnovel) | WebNovel | Standalone | Check | Manual browser or cookie prompt |
| [`en/xlecx`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/xlecx) | XlecX | Standalone | Check | Manual browser or cookie prompt |
| [`en/madokami`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/madokami) | Madokami | Standalone | Account | API credentials required |
| [`en/batcave`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/batcave) | BatCave | Standalone | WebView | Blocked 2026-12-27: headless JVM recording hangs in DLE Guard `runWebViewBlocking` interceptor. |
| [`en/dreammanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/dreammanga) | Dream-Manga | Standalone | WebView | Blocked 2026-12-27: headless JVM recording hangs in guard `runWebViewBlocking` interceptor. |
| [`en/infinityscans`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/infinityscans) | InfinityScans | Standalone | WebView | Blocked 2026-12-27: headless JVM recording hangs in `runWebViewBlocking` interceptor. |
| [`en/mangabay`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangabay) | Manga-Bay | Standalone | WebView | Blocked 2026-12-27: headless JVM recording hangs in DLE Guard `runWebViewBlocking` interceptor. |
| [`en/mangacloud`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangacloud) | MangaCloud | Standalone | WebView | Blocked 2026-12-27: `NullPointerException` on popular during recording. |
| [`en/templescan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/templescan) | Temple Scan | Standalone | WebView | Blocked 2026-12-27: headless JVM recording hangs in `SitePages` WebView loader. |
| [`en/theblank`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/theblank) | The Blank | Standalone | Both | Signed-in WebView session for API calls |
| [`en/toptoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/toptoon) | Toptoon | Standalone | Both | Reader needs session and browser device ID |

### es (23)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`es/aquellosquetraducen`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/aquellosquetraducen) | Aquellos Que Traducen Scan | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`es/barmanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/barmanga) | BarManga | madara | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`es/dragontranslationorg`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/dragontranslationorg) | DragonTranslation.org | madara | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`es/lectorjpg`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/lectorjpg) | LectorJPG | Standalone | Doable | Retry 2026-12-15: latest uses a time-dependent cursor. |
| [`es/lectorxd`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/lectorxd) | LectorXD | Standalone | Doable | Recheck 2026-12-15: HTTP 403 on popular. Replay alone does not establish reading coverage. |
| [`es/mangasin`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/mangasin) | Mangas.in | mmrcms | Doable | Recheck 2026-12-15: HTTP 403 on popular. Replay alone does not establish reading coverage. |
| [`es/mangasnosekai`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/mangasnosekai) | Mangas No Sekai | madara | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`es/mangavault`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/mangavault) | MangaVault | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`es/mantrazscan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/mantrazscan) | Mantraz Scan | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`es/plottwistnofansub`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/plottwistnofansub) | Plot Twist No Fansub | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`es/tenkaiscan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/tenkaiscan) | Falco Scan | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`es/mangacrab`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/mangacrab) | Manga Crab | Standalone | Limited | Locked, paid or VIP content |
| [`es/mangako`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/mangako) | MangaKo | Standalone | Limited | Locked, paid or VIP content |
| [`es/mhscans`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/mhscans) | MHScans | Standalone | Limited | Locked, paid or VIP content |
| [`es/nexusscanlation`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/nexusscanlation) | NexusScanlation | Standalone | Limited | Restricted titles or chapters |
| [`es/ritto`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/ritto) | Ritto | Standalone | Limited | Restricted titles or chapters |
| [`es/taurusfansub`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/taurusfansub) | Taurus Fansub | madara | Limited | Restricted titles or chapters |
| [`es/onfmangas`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/onfmangas) | ONF MANGAS | Standalone | Check | Manual browser or cookie prompt |
| [`es/capibaratraductor`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/capibaratraductor) | CapibaraTraductor | Standalone | WebView | Blocked 2026-12-27: missing from upstream `extensions-source` at `216ab6d473`. |
| [`es/catmanhwas`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/catmanhwas) | Catoons | Standalone | WebView | Blocked 2026-12-27: headless JVM recording hangs in `runWebView` chunk discovery on latest and manga updates. |
| [`es/ikigaimangas`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/ikigaimangas) | Ikigai Mangas | Standalone | WebView | Blocked 2026-12-27: DNS resolution failed for `visor.ikigaiweb.lat`. |
| [`es/komiwa`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/komiwa) | Komiwa | Standalone | WebView | Blocked 2026-12-27: Cloudflare WAF hard block (`Attention Required!`) even with Byparr. |
| [`es/kumanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/kumanga) | Kumanga | Standalone | WebView | Blocked 2026-12-27: Cloudflare WAF hard block (`Attention Required!`) even with Byparr. |

### fr (14)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`fr/animesama`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/animesama) | AnimeSama | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`fr/astralmanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/astralmanga) | Astral-Manga | Standalone | Doable | Retry 2026-12-15: two different responses for the missing-title URL. Replay cannot select one by cache timestamp alone. |
| [`fr/hentaizonebeta`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/hentaizonebeta) | HentaiZone (Beta) | Standalone | Doable | Recheck 2026-12-15: HTTP 403 on the page list. |
| [`fr/manganova`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/manganova) | MangaNova | Standalone | Doable | Recheck 2026-12-15: HTTP 403 on popular. Replay alone does not establish reading coverage. |
| [`fr/aniverse`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/aniverse) | Aniverse | Standalone | Limited | Restricted titles or chapters |
| [`fr/mangahubfr`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/mangahubfr) | MangaHub.fr | madara | Limited | Locked, paid or VIP content |
| [`fr/poseidonscans`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/poseidonscans) | Poseidon Scans | Standalone | Limited | Restricted titles or chapters |
| [`fr/solarisscans`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/solarisscans) | Solaris Scans | Standalone | Limited | Restricted titles or chapters |
| [`fr/epsilonscan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/epsilonscan) | Epsilon Scan | pam | WebView | Blocked 2026-12-27: `pam` theme requires Android `DisplayManager` virtual displays and touch `MotionEvent` swipes unsupported by CDP WebView WIT. |
| [`fr/onlyyaoiscantrad`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/onlyyaoiscantrad) | Only Yaoi Scan Trad | oyst | WebView | Blocked 2026-12-27: HTTP 451 geo-blocked from recording egress IP. |
| [`fr/onlyyuriscantrad`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/onlyyuriscantrad) | Only Yuri Scan Trad | oyst | WebView | Blocked 2026-12-27: HTTP 451 geo-blocked from recording egress IP. |
| [`fr/ono`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/ono) | Ono | Standalone | WebView | Blocked 2026-12-27: headless JVM recording hangs in WAF `runWebViewBlocking` interceptor. |
| [`fr/scanmanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/scanmanga) | Scan-Manga | Standalone | WebView | Blocked 2026-12-27: HTTP 404 on popular. |
| [`fr/softepsilonscan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/softepsilonscan) | Soft Epsilon Scan | pam | WebView | Blocked 2026-12-27: `pam` theme requires Android `DisplayManager` virtual displays and touch `MotionEvent` swipes unsupported by CDP WebView WIT. |

### id (9)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`id/Luvyaa`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/id/Luvyaa) | Luvyaa | mangathemesia | Doable |  |
| [`id/cgbum`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/id/cgbum) | CGBUM | Standalone | Doable | Retry 2026-12-15: page-list POST did not match the saved request. |
| [`id/holotoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/id/holotoon) | Holotoon | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`id/mikoroku`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/id/mikoroku) | MikoRoku | Standalone | Doable | Retry 2026-12-15: recording timed out before the full scenario finished. |
| [`id/natsu`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/id/natsu) | Natsu | natsuid | Doable | Retry 2026-12-15: `10-manga-update` request not found in tape. |
| [`id/pramramadhan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/id/pramramadhan) | Pramramadhan | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`id/westmanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/id/westmanga) | West Manga | Standalone | Limited | Browser account state for extra access |
| [`id/softkomik`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/id/softkomik) | Softkomik | Standalone | WebView | Blocked 2026-12-27: headless JVM recording hangs in `runWebViewBlocking` API auth interceptor. |
| [`id/voratoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/id/voratoon) | VoraToon | Standalone | WebView | Blocked 2026-12-27: absent from Keiyoushi repo index (no official JAR). |

### it (1)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`it/hentaizone`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/it/hentaizone) | Hentai Zone | Standalone | Limited | Restricted titles or chapters |

### ja (28)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`ja/gaugaumonsterplus`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/gaugaumonsterplus) | Gaugau Monster Plus | Standalone | Doable | Retry 2026-12-15: recording timed out before the full scenario finished. |
| [`ja/klto9`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/klto9) | Klto9 | Standalone | Doable | Retry 2026-12-15: `10-manga-update` request not found in tape. |
| [`ja/miuraw`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/miuraw) | RawNaver | Standalone | Doable | Recheck 2026-12-15: HTTP 403 on popular. Replay alone does not establish reading coverage. |
| [`ja/ohtawebcomic`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/ohtawebcomic) | Ohta Web Comic | Standalone | Doable | Retry 2026-12-15: page-list request parameters changed during replay. |
| [`ja/piecomics`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/piecomics) | PIE COMICS | Standalone | Doable | Retry 2026-12-15: page-list request parameters changed during replay. |
| [`ja/rawkuma`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/rawkuma) | Rawkuma | natsuid | Doable | Retry 2026-12-15: `10-manga-update` request not found in tape. |
| [`ja/spoilerplus`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/spoilerplus) | SpoilerPlus | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`ja/yomonga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/yomonga) | Yomonga | Standalone | Doable | Retry 2026-12-15: `12-page-list` request not found in tape. |
| [`ja/alphapolis`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/alphapolis) | Alphapolis | Standalone | Limited | Restricted titles or chapters |
| [`ja/amebamanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/amebamanga) | Ameba Manga | Standalone | Limited | Restricted titles or chapters |
| [`ja/booklive`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/booklive) | BookLive | Standalone | Limited | Restricted titles or chapters |
| [`ja/cmoa`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/cmoa) | C'moA | Standalone | Limited | Restricted titles or chapters |
| [`ja/dmm`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/dmm) | DMM/FANZA | Standalone | Limited | Restricted titles or chapters |
| [`ja/ebookjapan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/ebookjapan) | eBookJapan | Standalone | Limited | Restricted titles or chapters |
| [`ja/firecross`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/firecross) | FireCross | Standalone | Limited | Restricted titles or chapters |
| [`ja/fodfuji`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/fodfuji) | FOD | Standalone | Limited | Restricted titles or chapters |
| [`ja/hakusensha`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/hakusensha) | Hakusensha e-net | Standalone | Limited | Browser account state for extra access |
| [`ja/honto`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/honto) | Honto | Standalone | Limited | Restricted titles or chapters |
| [`ja/linemanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/linemanga) | Line Manga | Standalone | Limited | Restricted titles or chapters |
| [`ja/magazinepocket`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/magazinepocket) | Magazine Pocket | Standalone | Limited | Restricted titles or chapters |
| [`ja/mangaupjapan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/mangaupjapan) | Manga UP! (Japan) | Standalone | Limited | Locked, paid or VIP content |
| [`ja/musicbookjp`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/musicbookjp) | Music Book Japan | Standalone | Limited | Locked, paid or VIP content |
| [`ja/readerstore`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/readerstore) | Reader Store | Standalone | Limited | Restricted titles or chapters |
| [`ja/sokuyomi`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/sokuyomi) | Sokuyomi | Standalone | Limited | Optional credentials |
| [`ja/yanmaga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/yanmaga) | Weekly Young Magazine | Standalone | Limited | Restricted titles or chapters |
| [`ja/zebrack`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/zebrack) | Zebrack | Standalone | Limited | Browser account state for extra access |
| [`ja/rawfree`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/rawfree) | Rawfree | zing | Check | Manual browser or cookie prompt |
| [`ja/bookwalkerjp`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/bookwalkerjp) | BookWalker Japan | Standalone | WebView | Blocked 2026-12-27: HTTP 202 AWS WAF challenge (`x-amzn-waf-action: challenge`) returns empty listings even with Byparr. |

### ko (9)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`ko/blacktoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ko/blacktoon) | BlackToon | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`ko/ddtoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ko/ddtoon) | DDToon | Standalone | Doable | Retry 2026-12-15: `06-latest-1` request not found in tape. |
| [`ko/jjaptoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ko/jjaptoon) | Jjaptoon | Standalone | Doable | Recheck 2026-12-15: HTTP 522 on popular. Replay alone does not establish reading coverage. |
| [`ko/marumaru`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ko/marumaru) | Marumaru | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`ko/toonkor`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ko/toonkor) | Toonkor | Standalone | Doable | Retry 2026-12-15: `06-latest-1` request not found in tape. |
| [`ko/wolfdotcom`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ko/wolfdotcom) | Wolf.com | Standalone | Doable | Retry 2026-12-15: `04-popular-1` request not found in tape. |
| [`ko/lezhincomics`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ko/lezhincomics) | Lezhin Comics | Standalone | Limited | Restricted titles or chapters |
| [`ko/ridibooks`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ko/ridibooks) | RidiBooks | Standalone | Limited | Restricted titles or chapters |
| [`ko/sbxh`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ko/sbxh) | Newtoki (SBXH) | Standalone | WebView | Blocked 2026-12-27: TLS hostname mismatch (`sbxh9.com`). |

### pt (29)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`pt/blitztoons`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/blitztoons) | Blitz Toons | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/brasilhentai`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/brasilhentai) | Brasil Hentai | Standalone | Doable | Retry 2026-12-15: `07-search-query` request not found in tape. |
| [`pt/hentaitecanet`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/hentaitecanet) | Hentai Teca.net | madara | Doable | Recheck 2026-12-15: HTTP 403 on popular. Replay alone does not establish reading coverage. |
| [`pt/leitordemangas`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/leitordemangas) | Leitor de Mangas | aurora | Doable | Recheck 2026-12-15: HTTP 403 on popular. Replay alone does not establish reading coverage. |
| [`pt/littletyrant`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/littletyrant) | Little Tyrant | madara | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/lycantoons`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/lycantoons) | Lycan Toons | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/manganyx`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/manganyx) | Manga NXY | aurora | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/mangasbrasuka`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/mangasbrasuka) | Mangas Brasuka | aurora | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/mangeek`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/mangeek) | ManGeek | Standalone | Doable | Retry 2026-12-15: `04-popular-1` request not found in tape. |
| [`pt/mugiwarasoficial`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/mugiwarasoficial) | Mugiwaras Oficial | aurora | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/muitohentai`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/muitohentai) | Muito Hentai | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/plumacomics`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/plumacomics) | Pluma Comics | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/remangas`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/remangas) | NoxManga | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/saikaiscan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/saikaiscan) | Saikai Scan | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/spectralscan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/spectralscan) | Nexus Toons | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/blackoutcomics`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/blackoutcomics) | Blackout Comics | Standalone | Check | Login redirect or access guard, test guest reading |
| [`pt/funktoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/funktoon) | Funktoon | Standalone | Check | Browser token refresh in reader |
| [`pt/huntersscans`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/huntersscans) | Hunters Scans | madara | Check | Login redirect or access guard, test guest reading |
| [`pt/leituramanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/leituramanga) | Leitura Manga | Standalone | Check | Manual browser or cookie prompt |
| [`pt/pinkseaunicorn`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/pinkseaunicorn) | Pink Sea Unicorn | madara | Check | Login redirect or access guard, test guest reading |
| [`pt/randomscan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/randomscan) | Lura Toon | Standalone | Check | Login redirect or access guard, test guest reading |
| [`pt/rfdragonscan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/rfdragonscan) | RF Dragon Scan | Standalone | Check | Login redirect or access guard, test guest reading |
| [`pt/kuromangas`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/kuromangas) | KuroMangas | Standalone | Account | Login via settings or browser |
| [`pt/mediocretoons`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/mediocretoons) | Mediocre Toons | Standalone | Account | API credentials required |
| [`pt/mangadash`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/mangadash) | MangaDash | Standalone | WebView | Blocked 2026-12-27: Cloudflare WAF hard block (`Attention Required!`) on `/manga/` detail pages even with Byparr. |
| [`pt/mangalivre`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/mangalivre) | ToonLivre | Standalone | WebView | Blocked 2026-12-27: `RuntimeException` on popular during recording. |
| [`pt/xxxyaoi`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/xxxyaoi) | XXX Yaoi | Standalone | WebView | Blocked 2026-12-27: geo-restricted to BR/PT/AO/MZ/CV even with Byparr. |
| [`pt/argosscan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/argosscan) | Argos Scan | Standalone | Both | Discord login through WebView for API access |
| [`pt/gibiverso`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/gibiverso) | Gibiverso | Standalone | Both | Catalog and reader API require a WebView login session |

### ru (16)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`ru/henchan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ru/henchan) | HenChan | multichan | Doable | Retry 2026-12-15: `05-popular-2` request not found in tape. |
| [`ru/mangamen`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ru/mangamen) | MangaMen | Standalone | Doable | Recheck 2026-12-15: HTTP 403 on popular. Replay alone does not establish reading coverage. |
| [`ru/yagamiproject`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ru/yagamiproject) | YagamiProject | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`ru/yaoichan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ru/yaoichan) | YaoiChan | multichan | Doable | Retry 2026-12-15: Timed out twice fetching popular listings. Stopped the retry; no usable page list. |
| [`ru/hentailib`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ru/hentailib) | HentaiLib | libgroup | Limited | Manual token or browser login for protected requests |
| [`ru/mangabuff`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ru/mangabuff) | MangaBuff | Standalone | Limited | Restricted titles or chapters |
| [`ru/mangalib`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ru/mangalib) | MangaLib | libgroup | Limited | Manual token or browser login for protected requests |
| [`ru/mintmanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ru/mintmanga) | MintManga | grouple | Limited | Protected chapters may require login or unlock |
| [`ru/readmanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ru/readmanga) | ReadManga | grouple | Limited | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`ru/seimanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ru/seimanga) | SeiManga | grouple | Limited | Protected chapters may require login or unlock |
| [`ru/selfmanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ru/selfmanga) | SelfManga | grouple | Limited | Protected chapters may require login or unlock |
| [`ru/slashlib`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ru/slashlib) | SlashLib | libgroup | Limited | Manual token or browser login for protected requests |
| [`ru/usagi`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ru/usagi) | Usagi | grouple | Limited | Protected chapters may require login or unlock |
| [`ru/allhentai`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ru/allhentai) | AllHentai | grouple | Check | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`ru/rutoki`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ru/rutoki) | Rutoki | Standalone | Check | Manual browser or cookie prompt |
| [`ru/comx`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ru/comx) | Com-X | Standalone | WebView | Blocked 2026-12-27: headless JVM recording hangs in DLE Guard `runWebViewBlocking` interceptor. |

### th (3)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`th/manhuathai`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/th/manhuathai) | ManhuaThai | madara | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`th/whytoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/th/whytoon) | WhyToon | Standalone | Limited | Restricted titles or chapters |
| [`th/readtoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/th/readtoon) | ReadToon | Standalone | Check | Manual browser or cookie prompt |

### tr (15)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`tr/averisfansub`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/tr/averisfansub) | Averis Fansub | madara | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`tr/juratempest`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/tr/juratempest) | JuraTempest | Standalone | Doable | Recheck 2026-12-15: no usable page list. Replay alone does not establish reading coverage. |
| [`tr/mangitto`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/tr/mangitto) | Mangitto | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`tr/ailurascans`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/tr/ailurascans) | Ailura Scans | duckscans | Limited | Protected chapters may require login or unlock |
| [`tr/duckscans`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/tr/duckscans) | Duck Scans | duckscans | Limited | Protected chapters may require login or unlock |
| [`tr/mangatr`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/tr/mangatr) | Manga-TR | Standalone | Limited | Restricted titles or chapters |
| [`tr/milasub`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/tr/milasub) | MilaSub | madara | Limited | Restricted titles or chapters |
| [`tr/oblivionscans`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/tr/oblivionscans) | Oblivion Scans | duckscans | Limited | Protected chapters may require login or unlock |
| [`tr/seitoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/tr/seitoon) | Seitoon | Standalone | Limited | Locked, paid or VIP content |
| [`tr/hattorimanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/tr/hattorimanga) | Hattori Manga | Standalone | Check | Reader may ask user to open site |
| [`tr/mangadusleri`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/tr/mangadusleri) | Mangadusleri | Standalone | Check | Reader may ask user to open site |
| [`tr/mangakutuphanem`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/tr/mangakutuphanem) | Manga Kütüphanem | Standalone | Check | Reader may ask user to open site |
| [`tr/niverafansub`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/tr/niverafansub) | Nivera Fansub | madara | Check | Login redirect or access guard, test guest reading |
| [`tr/opiatoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/tr/opiatoon) | Opiatoon | madara | Check | Login redirect or access guard, test guest reading |
| [`tr/golgebahcesi`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/tr/golgebahcesi) | Gölge Bahçesi | Standalone | WebView | Blocked 2026-12-27: Cloudflare WAF hard block (`Attention Required!`) even with Byparr. |

### uk (1)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`uk/mangarama`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/uk/mangarama) | Mangarama | madara | Limited | Locked, paid or VIP content |

### vi (13)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`vi/hentaivnx`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/hentaivnx) | HentaiVNx | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`vi/ariverse`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/ariverse) | Ariverse | Standalone | Limited | Browser account state for extra access |
| [`vi/lavibitwindroom`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/lavibitwindroom) | LavibitWindroom | Standalone | Limited | Locked, paid or VIP content |
| [`vi/moetruyen`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/moetruyen) | MoeTruyen | bfang | Limited | Protected chapters may require login or unlock |
| [`vi/truyenqqvn`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/truyenqqvn) | TruyenQQ VN | Standalone | Limited | Restricted titles or chapters |
| [`vi/tuitruyen`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/tuitruyen) | TuiTruyen | bfang | Limited | Protected chapters may require login or unlock |
| [`vi/vitruyen`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/vitruyen) | ViTruyen | Standalone | Limited | Browser account state for extra access |
| [`vi/damconuong`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/damconuong) | DamCoNuong | Standalone | WebView | Blocked 2026-12-27: connection failed during recording. |
| [`vi/dualeotruyen`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/dualeotruyen) | Dua Leo Truyen | Standalone | WebView | Blocked 2026-12-27: connection failed during recording. |
| [`vi/goctruyentranhvui`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/goctruyentranhvui) | Goc Truyen Tranh Vui | Standalone | WebView | Blocked 2026-12-27: Cloudflare WAF hard block (`Attention Required!`) even with Byparr. |
| [`vi/hv2tcomics`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/hv2tcomics) | Học Viện 2Ten | Standalone | WebView | Blocked 2026-12-27: Cloudflare WAF hard block (`Attention Required!`) even with Byparr. |
| [`vi/yurigarden`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/yurigarden) | YuriGarden | Standalone | Both | Reader needs browser account token |
| [`vi/yurineko`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/yurineko) | YuriNeko | Standalone | Both | Reader needs browser account token |

### zh (22)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`zh/iqiyi`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/iqiyi) | Iqiyi | Standalone | Doable | Retry 2026-12-15: `04-popular-1` request not found in tape. |
| [`zh/manwamanhua`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/manwamanhua) | Manwa Manhua | Standalone | Doable | Retry 2026-12-15: Popular returned HTTP 405. Replay reproduced the error but there was no page list. |
| [`zh/mhkami`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/mhkami) | MHkami | Standalone | Doable | Recheck 2026-12-15: HTTP 403 on popular and a replay mismatch on latest. |
| [`zh/rumanhuaunoriginal`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/rumanhuaunoriginal) | Rumanhua (unoriginal) | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`zh/bakamh`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/bakamh) | Baka Manhua | madara | Limited | Restricted titles or chapters |
| [`zh/bilibilimanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/bilibilimanga) | BILIBILI MANGA | Standalone | Limited | Restricted titles or chapters |
| [`zh/creativecomic`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/creativecomic) | Creative Comic Collection | Standalone | Limited | Browser account state for extra access |
| [`zh/hanabimanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/hanabimanga) | HanabiManga | Standalone | Limited | Optional credentials |
| [`zh/jinmantiantang`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/jinmantiantang) | Jinman Tiantang | Standalone | Limited | Account-only filters, library or extra results |
| [`zh/tongli`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/tongli) | Tongli | Standalone | Limited | Optional credentials |
| [`zh/bikamanhua`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/bikamanhua) | Bika Manhua (unoriginal) | mccms | Check | Search may prompt for browser CAPTCHA |
| [`zh/manhuamanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/manhuamanga) | Manhua Manga | mccms | Check | Search may prompt for browser CAPTCHA |
| [`zh/manhuaren`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/manhuaren) | Manhuaren | Standalone | Check | App token fallback if anonymous registration fails |
| [`zh/manhuawu`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/manhuawu) | Manhuawu | mccms | Check | Search may prompt for browser CAPTCHA |
| [`zh/miaoqu`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/miaoqu) | Miaoqu Manhua | mccms | Check | Search may prompt for browser CAPTCHA |
| [`zh/noyacg`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/noyacg) | NoyAcg | Standalone | Check | Session or credential check on request |
| [`zh/qimanwu`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/qimanwu) | Qimanwu | mccms | Check | Search may prompt for browser CAPTCHA |
| [`zh/sixmh`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/sixmh) | 6Manhua | mccms | Check | Search may prompt for browser CAPTCHA |
| [`zh/tibiucomics`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/tibiucomics) | TIBIU Comics | mccms | Check | Search may prompt for browser CAPTCHA |
| [`zh/wnacg`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/wnacg) | WNACG | Standalone | Check | Reader may ask user to open site |
| [`zh/picacomic`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/picacomic) | Picacomic | Standalone | Account | API credentials required |
| [`zh/bookwalkertw`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/bookwalkertw) | BookWalker Taiwan | Standalone | WebView | Blocked 2026-12-27: headless JVM recording hangs in AWS WAF `runWebViewBlocking` search interceptor. |
