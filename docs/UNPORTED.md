# Unported upstream extensions

**360 of 1,732 upstream extensions still need a Rust implementation.** The other 1,372 have a Rust port (79.2%). Three of those use a different package ID, so 363 upstream packages lack an exact ID match.

Compared [upstream main at `755aba3059`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032) with local `sources/` at `840b7f0d7` plus the completed ports below on 2026-12-12. The upstream checkout was on `rust-port`, so this inventory uses its `main` branch, which matched local `origin/main`.

| Implementation status | Extensions |
|---|---:|
| Standalone Rust port with matching package ID | 718 |
| Shared Rust engine with matching package ID | 651 |
| Shared Rust engine with a different package ID | 3 |
| Missing standalone port | 258 |
| Missing theme site | 102 |
| **Total** | **1,732** |

## Port feasibility

**Start with the 158 Doable extensions.** Another 90 are candidates for partial ports. Check guest access on 41 before committing to a port. The remaining 71 have an account or browser dependency in the upstream workflow.

| Status | Count | What to do |
|---|---:|---|
| Doable | 158 | Try recording and replay first. No account or WebView requirement was found for ordinary use. |
| Limited | 90 | Target public content first. Expect gaps such as locked chapters, bookmarks or browser history. |
| Check | 41 | Verify guest access, server setup or a conditional challenge before deciding. |
| Account | 6 | Defer anonymous use. The source expects credentials or a signed-in session. |
| WebView | 59 | Defer full parity without browser support. The source uses browser rendering, storage or verification. |
| Both | 6 | Defer until both account access and a browser session are available. |
| **Total** | **360** | |

These are estimates from the upstream Kotlin code and shared themes. “Doable” means no identified account or browser blocker. The site may still be offline or fail replay. A browser challenge may only occur on some requests. FlareSolverr does not provide account access or replace browser-dependent readers.

A login prompt for a paid chapter does not by itself block public chapters. Similarly, only sites that use a shared browser helper inherit that dependency. For example, `all/manhwadashraw` calls Madara’s `renderChapterDocument`. Other Madara sites do not automatically get the WebView label.

## Port log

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
| `all/lectorhentai` | Lector Hentai | 16/16 | 15/16, page list failed | Deferred |

CosplayTele, MangaOni, ManhwaRead and OrckuMangas use UTC+7 for chapter dates to match the recording host. Upstream uses the device time zone, so timestamps can differ on other hosts.

OrckuMangas can omit the genre parameter when the original loads filters slowly. Its original replay passed 17/17 in isolation after one parallel run missed the first search. The current WASM source interface cannot expose related titles from MiMiHentai, Inkwell, Dynasty Scans or VineTheme.

English Dynasty Scans uses the `dynastyscans` crate because `dynasty` already serves the Spanish extension. Buttsmithy renders text covers locally as SVG. The original uses Android text rendering.

Cookmana normalizes Hangul jamo in chapter titles. Other combining characters can differ from upstream. SinMH uses the refreshed category positions, so clients should reset filters before changing the sort order.

VineTheme searches use filter positions after the genre and tag lists load. The recorder refreshes the list before testing searches on those six sites.

Comico.moe, Dragon Ball Multiverse, Lector Hentai, Manga Club, Manga Million, Manga Multi and PornPics have English recordings only. Their descriptors list all upstream source IDs. Dragon Ball Multiverse includes two French sources, with a separate ID for the parody edition.

PornPics supports browsing and reading. Direct URL lookup is missing and preference changes last only for the current instance.

Manga Multi’s Portuguese language override remains untested. Mangaverse supports basic emphasis and line breaks in descriptions. Hentai Slayer and 90Manhua use site-specific crates.

Four ports remain deferred because of reader gaps. Three passed replay without exercising the missing image processing. Lector Hentai failed the page-list case. The missing list gives the reason for each deferral.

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

`all` is the multilingual directory. Each directory lists candidates first and blockers last. Recording notes reflect the 2026-12-12 run. An empty page list means the recording could not prove reading works. The theme comes from upstream Gradle. A missing site may already have a shared Rust engine.

| Directory | Upstream | Implemented | Missing standalone | Missing theme sites | Total missing |
|---|---:|---:|---:|---:|---:|
| [all](#all-48) | 197 | 149 | 45 | 3 | 48 |
| [ar](#ar-8) | 62 | 54 | 6 | 2 | 8 |
| bg | 1 | 1 | 0 | 0 | 0 |
| bn | 1 | 1 | 0 | 0 | 0 |
| ca | 2 | 2 | 0 | 0 | 0 |
| cs | 2 | 2 | 0 | 0 | 0 |
| [de](#de-1) | 2 | 1 | 1 | 0 | 1 |
| [en](#en-66) | 479 | 413 | 44 | 22 | 66 |
| [es](#es-34) | 134 | 100 | 27 | 7 | 34 |
| [fr](#fr-26) | 63 | 37 | 11 | 15 | 26 |
| hi | 1 | 1 | 0 | 0 | 0 |
| [id](#id-13) | 96 | 83 | 10 | 3 | 13 |
| [it](#it-1) | 20 | 19 | 1 | 0 | 1 |
| [ja](#ja-30) | 158 | 128 | 28 | 2 | 30 |
| [ko](#ko-9) | 19 | 10 | 9 | 0 | 9 |
| [pt](#pt-37) | 133 | 96 | 25 | 12 | 37 |
| [ru](#ru-17) | 33 | 16 | 5 | 12 | 17 |
| [th](#th-7) | 54 | 47 | 2 | 5 | 7 |
| [tr](#tr-19) | 98 | 79 | 12 | 7 | 19 |
| [uk](#uk-1) | 7 | 6 | 0 | 1 | 1 |
| [vi](#vi-18) | 87 | 69 | 15 | 3 | 18 |
| [zh](#zh-25) | 83 | 58 | 17 | 8 | 25 |
| **Total** | **1,732** | **1,372** | **258** | **102** | **360** |

### all (48)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`all/achymanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/achymanga) | AchyManga | Standalone | Doable | Original replay failed. The first unmatched request occurred in `07-search-query`. |
| [`all/cloudinsect`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/cloudinsect) | CloudInsect | Standalone | Doable | Recording returned no pages. |
| [`all/comicklive`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/comicklive) | Comick (Unoriginal) | Standalone | Doable | Original replay failed. The first unmatched request occurred in `07-search-query`. |
| [`all/comicomoe`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/comicomoe) | Comico.moe | Standalone | Doable | Deferred after replay. Scrambled CuuTruyen images fail. Reader sessions do not reopen on HTTP 410. Author URL lookup and some translated language names are missing. |
| [`all/danbooru`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/danbooru) | Danbooru | Standalone | Doable | No pages returned with FlareSolverr. |
| [`all/doudoudoujin`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/doudoudoujin) | DouDouDoujin | Standalone | Doable | Recording returned no pages. |
| [`all/dragonballmultiverse`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/dragonballmultiverse) | Dragon Ball Multiverse | Standalone | Doable | Deferred after replay. Pages display the raw image without the speech balloon text overlay. |
| [`all/freeadultcomix`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/freeadultcomix) | Free Adult Comix | Standalone | Doable | Recording returned no pages. |
| [`all/hennojin`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/hennojin) | Hennojin | Standalone | Doable | Recording returned no pages. |
| [`all/lectorhentai`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/lectorhentai) | Lector Hentai | mangathemesia | Doable | Deferred. The reader needs script unpacking and AES-GCM decryption. Genre filters are missing and search supports only type and sorting. |
| [`all/mangamillion`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/mangamillion) | Manga Million | Standalone | Doable | Deferred after replay. Encrypted page images cannot be read. AES-CBC decryption is missing. |
| [`all/mangatoon`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/mangatoon) | MangaToon (Limited) | Standalone | Doable | English sample. Original replay failed. The first unmatched request occurred in `10-manga-update`. |
| [`all/manhuarm`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/manhuarm) | Manhuarm | manhuarm | Doable | English sample. Recording returned no pages. |
| [`all/myreadingmanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/myreadingmanga) | MyReadingManga | Standalone | Doable | English sample. Recording returned no pages. |
| [`all/novelcool`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/novelcool) | NovelCool | Standalone | Doable | English sample. Recording returned no pages. |
| [`all/swarm`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/swarm) | Swarm | Standalone | Doable | English sample. Original replay failed. The first unmatched request occurred in `12-page-list`. |
| [`all/xasiatalbums`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/xasiatalbums) | Xasiat Albums | Standalone | Doable | Original replay failed. The first unmatched request occurred in `04-popular-1`. |
| [`all/xcomic`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/xcomic) | XCOMIC | Standalone | Doable | Original replay failed on the chapter cache timestamp. |
| [`all/yaoime`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/yaoime) | Yaoi.me | Standalone | Doable | English sample. Recording returned no pages. |
| [`all/akuma`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/akuma) | Akuma | Standalone | Limited | Account-only filters, library or extra results |
| [`all/cubari`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/cubari) | Cubari | Standalone | Limited | WebView history lists, direct lookup separate |
| [`all/dlsite`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/dlsite) | DLsite | Standalone | Limited | Account-only filters, library or extra results |
| [`all/globalcomix`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/globalcomix) | GlobalComix | Standalone | Limited | Restricted titles or chapters |
| [`all/honeytoon`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/honeytoon) | Honeytoon | Standalone | Limited | Locked, paid or VIP content |
| [`all/hotcomics`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/hotcomics) | HotComics | Standalone | Limited | Locked, paid or VIP content |
| [`all/luscious`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/luscious) | Luscious | Standalone | Limited | Account-only filters, library or extra results |
| [`all/mangadotnet`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/mangadotnet) | MangaDot | Standalone | Limited | Account-only filters, library or extra results |
| [`all/mangasincensura`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/mangasincensura) | Mangas Sin Censura | Standalone | Limited | Restricted titles or chapters |
| [`all/mangaup`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/mangaup) | Manga UP! | Standalone | Limited | Browser account state for extra access |
| [`all/namicomi`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/namicomi) | NamiComi | Standalone | Limited | Browser account state for extra access |
| [`all/onisaga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/onisaga) | OniSaga | Standalone | Limited | Restricted titles or chapters |
| [`all/tappytoon`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/tappytoon) | Tappytoon | Standalone | Limited | Restricted titles or chapters |
| [`all/webcomics`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/webcomics) | Webcomics | Standalone | Limited | Browser account state for extra access |
| [`all/komga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/komga) | Komga | Standalone | Check | Private server or share setup and access policy |
| [`all/lanraragi`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/lanraragi) | LANraragi | Standalone | Check | Private server or share setup and access policy |
| [`all/mango`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/mango) | Mango | Standalone | Check | Private server or share setup and access policy |
| [`all/networkshare`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/networkshare) | Network Share | Standalone | Check | Private server or share setup and access policy |
| [`all/seanime`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/seanime) | Seanime | Standalone | Check | Private server or share setup and access policy |
| [`all/stashapp`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/stashapp) | StashApp | Standalone | Check | Private server or share setup and access policy |
| [`all/toonsutra`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/toonsutra) | Toonsutra | Standalone | Check | Guest session also uses browser storage |
| [`all/yabai`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/yabai) | Yabai | Standalone | Check | Browser challenge fallback |
| [`all/bookorbit`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/bookorbit) | BookOrbit | Standalone | Account | API credentials required |
| [`all/jellyfin`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/jellyfin) | Jellyfin | Standalone | Account | API credentials required |
| [`all/comikey`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/comikey) | Comikey | Standalone | WebView | Browser rendering or verification |
| [`all/hdoujin`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/hdoujin) | HDoujin | Standalone | WebView | Browser storage |
| [`all/lunaranime`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/lunaranime) | Lunar Manga | Standalone | WebView | Browser rendering or verification |
| [`all/manhwadashraw`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/manhwadashraw) | Manhwa-raw | madara | WebView | Calls Madara browser renderer |
| [`all/schalenetwork`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/all/schalenetwork) | SchaleNetwork | Standalone | WebView | Turnstile verification |

### ar (8)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`ar/goonscans`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ar/goonscans) | Goon Scans | mangathemesia | Doable | Original replay failed. The first unmatched request occurred in `07-search-query`. |
| [`ar/hijala`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ar/hijala) | Hijala | mangathemesia | Doable | No pages returned with FlareSolverr. |
| [`ar/mangadar`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ar/mangadar) | MangaDar | Standalone | Doable | No pages returned with FlareSolverr. |
| [`ar/stellarsaber`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ar/stellarsaber) | StellarSaber | Standalone | Doable | Original replay failed. The first unmatched request occurred in `07-search-query`. |
| [`ar/duskoryvile`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ar/duskoryvile) | Duskoryvile | Standalone | Check | Session or credential check on request |
| [`ar/mangatek`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ar/mangatek) | MangaTek | Standalone | Check | Turnstile on protected overlays |
| [`ar/dilar`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ar/dilar) | Dilar | Standalone | WebView | Browser rendering or verification |
| [`ar/procomic`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ar/procomic) | ProComic | Standalone | WebView | Turnstile verification |

### de (1)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`de/mangatube`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/de/mangatube) | Manga Tube | Standalone | Doable | Recording returned no pages. |

### en (66)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`en/atsumaru`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/atsumaru) | Atsumaru | Standalone | Doable | Original replay failed on randomized sorting. |
| [`en/bakaloli`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/bakaloli) | Bakaloli | Standalone | Doable | Recording returned no pages. |
| [`en/comizy`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/comizy) | Comizy | mangak | Doable | Original replay missed a timestamped chapter request. |
| [`en/digitalcomicmuseum`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/digitalcomicmuseum) | Digital Comic Museum | Standalone | Doable | No pages returned with FlareSolverr. |
| [`en/gwtb`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/gwtb) | Gone with the Blastwave | Standalone | Doable | Recording returned no pages. |
| [`en/hentai4free`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/hentai4free) | Hentai4Free | madara | Doable | No pages returned with FlareSolverr. |
| [`en/hentaifull`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/hentaifull) | HentaiFull | Standalone | Doable | Recording returned no pages. |
| [`en/hiveworks`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/hiveworks) | Hiveworks Comics | Standalone | Doable | Recording returned no pages. |
| [`en/luminaretranslations`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/luminaretranslations) | Luminare Translations | Standalone | Doable | Recording returned no pages. |
| [`en/mangabuddy`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/mangabuddy) | MangaK | mangak | Doable | Original replay missed a timestamped chapter request. |
| [`en/mangafoxfun`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/mangafoxfun) | MangaFox.fun | mangahub | Doable | The shared API reported a rate limit on page requests. |
| [`en/mangahereonl`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/mangahereonl) | MangaHere.onl | mangahub | Doable | The shared API reported a rate limit on page requests. |
| [`en/mangahubio`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/mangahubio) | MangaHub | mangahub | Doable | The shared API reported a rate limit on page requests. |
| [`en/mangakakalotfun`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/mangakakalotfun) | Mangakakalot.fun | mangahub | Doable | The shared API reported a rate limit on page requests. |
| [`en/mangalix`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/mangalix) | MangaLix | Standalone | Doable | Recording returned no pages. |
| [`en/mangamob`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/mangamob) | Comivex | Standalone | Doable | Recording returned no pages. |
| [`en/mangamtl`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/mangamtl) | Manga MTL | manhuarm | Doable | No pages returned with FlareSolverr. |
| [`en/manganel`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/manganel) | MangaNel | mangahub | Doable | The shared API reported a rate limit on page requests. |
| [`en/mangaonlinefun`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/mangaonlinefun) | MangaOnline.fun | mangahub | Doable | The shared API reported a rate limit on page requests. |
| [`en/mangapandaonl`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/mangapandaonl) | MangaPanda.onl | mangahub | Doable | The shared API reported a rate limit on page requests. |
| [`en/mangareadersite`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/mangareadersite) | MangaReader.site | mangahub | Doable | The shared API reported a rate limit on page requests. |
| [`en/mangataro`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/mangataro) | MangaTaro | mangataro | Doable | Recording returned no pages. |
| [`en/mangatoday`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/mangatoday) | MangaToday | mangahub | Doable | The shared API reported a rate limit on page requests. |
| [`en/manhwaz`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/manhwaz) | ManhwaZ | Standalone | Doable | Recording returned no pages. |
| [`en/onemangaco`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/onemangaco) | 1Manga.co | mangahub | Doable | The shared API reported a rate limit on page requests. |
| [`en/onemangainfo`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/onemangainfo) | OneManga.info | mangahub | Doable | The shared API reported a rate limit on page requests. |
| [`en/oppaistream`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/oppaistream) | Oppai Stream | Standalone | Doable | Recording returned no pages. |
| [`en/rizzcomic`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/rizzcomic) | Rizz Comic | mangathemesia | Doable | Recording returned no pages. |
| [`en/roliascan`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/roliascan) | Rolia Scan | mangataro | Doable | Original replay failed. The first unmatched request occurred in `10-manga-update`. |
| [`en/setsuscans`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/setsuscans) | Setsu Scans | madara | Doable | No pages returned with FlareSolverr. |
| [`en/streamexunoriginal`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/streamexunoriginal) | StreameX (unoriginal) | Standalone | Doable | No pages returned with FlareSolverr. |
| [`en/toonilyme`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/toonilyme) | ToonTop | mangak | Doable | Original replay failed. The first unmatched request occurred in `10-manga-update`. |
| [`en/toonz`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/toonz) | Toonz/Toonx | Standalone | Doable | No pages returned with FlareSolverr. |
| [`en/visionhaze`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/visionhaze) | Vision Haze | Standalone | Doable | No pages returned with FlareSolverr. |
| [`en/vyvymanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/vyvymanga) | VyvyManga | Standalone | Doable | Recording returned no pages. |
| [`en/alphamanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/alphamanga) | Alpha Manga | Standalone | Limited | Restricted titles or chapters |
| [`en/bookwalker`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/bookwalker) | BookWalker | Standalone | Limited | Restricted titles or chapters |
| [`en/ebookrenta`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/ebookrenta) | EbookRenta | Standalone | Limited | Locked, paid or VIP content |
| [`en/hentaitnt`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/hentaitnt) | HentaiTnT | Standalone | Limited | Locked, paid or VIP content |
| [`en/inkr`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/inkr) | INKR | Standalone | Limited | Browser account state for extra access |
| [`en/kmanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/kmanga) | K Manga | Standalone | Limited | Browser account state for extra access |
| [`en/kodansha`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/kodansha) | Kodansha | Standalone | Limited | Locked, paid or VIP content |
| [`en/mangaplaza`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/mangaplaza) | MangaPlaza | Standalone | Limited | Restricted titles or chapters |
| [`en/mehgazone`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/mehgazone) | Mehgazone | Standalone | Limited | Optional credentials |
| [`en/omoi`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/omoi) | Omoi | Standalone | Limited | Restricted titles or chapters |
| [`en/tapastic`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/tapastic) | Tapas | Standalone | Limited | Restricted titles or chapters |
| [`en/vizshonenjump`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/vizshonenjump) | VIZ | Standalone | Limited | Restricted titles or chapters |
| [`en/xomanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/xomanga) | XoManga | Standalone | Limited | Locked, paid or VIP content |
| [`en/doujinio`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/doujinio) | Doujin.io - J18 | Standalone | Check | Login redirect or access guard, test guest reading |
| [`en/rosesquadscans`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/rosesquadscans) | Rose Squad Scans | madara | Check | Login redirect or access guard, test guest reading |
| [`en/webnovel`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/webnovel) | WebNovel | Standalone | Check | Manual browser or cookie prompt |
| [`en/xlecx`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/xlecx) | XlecX | Standalone | Check | Manual browser or cookie prompt |
| [`en/madokami`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/madokami) | Madokami | Standalone | Account | API credentials required |
| [`en/allanime`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/allanime) | AllManga | Standalone | WebView | Browser rendering or verification |
| [`en/batcave`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/batcave) | BatCave | Standalone | WebView | Browser rendering or verification |
| [`en/coffeemangaunoriginal`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/coffeemangaunoriginal) | Coffee Manga (Unoriginal) | imperiomanhwa | WebView | Turnstile verification |
| [`en/dreammanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/dreammanga) | Dream-Manga | Standalone | WebView | Browser rendering or verification |
| [`en/infinityscans`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/infinityscans) | InfinityScans | Standalone | WebView | Browser rendering or verification |
| [`en/mangabay`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/mangabay) | Manga-Bay | Standalone | WebView | Browser rendering or verification |
| [`en/mangacloud`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/mangacloud) | MangaCloud | Standalone | WebView | Turnstile verification |
| [`en/reimanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/reimanga) | ReiManga | Standalone | WebView | Turnstile verification |
| [`en/spyfakku`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/spyfakku) | SpyFakku | Standalone | WebView | Browser rendering or verification |
| [`en/templescan`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/templescan) | Temple Scan | Standalone | WebView | Browser rendering or verification |
| [`en/webtoonlib`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/webtoonlib) | WebtoonLib | Standalone | WebView | Turnstile verification |
| [`en/theblank`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/theblank) | The Blank | Standalone | Both | Signed-in WebView session for API calls |
| [`en/toptoon`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/en/toptoon) | Toptoon | Standalone | Both | Reader needs session and browser device ID |

### es (34)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`es/aquellosquetraducen`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/aquellosquetraducen) | Aquellos Que Traducen Scan | Standalone | Doable | Original failed to load. |
| [`es/barmanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/barmanga) | BarManga | madara | Doable | No pages returned with FlareSolverr. |
| [`es/dragontranslationorg`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/dragontranslationorg) | DragonTranslation.org | madara | Doable | No pages returned with FlareSolverr. |
| [`es/fokascans`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/fokascans) | FokaScans | Standalone | Doable | Recording returned no pages. |
| [`es/ichijou`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/ichijou) | Ichijou Translations | Standalone | Doable | Original replay failed. The first unmatched request occurred in `15-chapters-missing`. |
| [`es/lectorjpg`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/lectorjpg) | LectorJPG | Standalone | Doable | Original replay failed. The first unmatched request occurred in `06-latest-1`. |
| [`es/lectorxd`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/lectorxd) | LectorXD | Standalone | Doable | No pages returned with FlareSolverr. |
| [`es/mangasin`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/mangasin) | Mangas.in | mmrcms | Doable | No pages returned with FlareSolverr. |
| [`es/mangasnosekai`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/mangasnosekai) | Mangas No Sekai | madara | Doable | No pages returned with FlareSolverr. |
| [`es/mangavault`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/mangavault) | MangaVault | Standalone | Doable | No pages returned with FlareSolverr. |
| [`es/manhwalatino`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/manhwalatino) | Manhwa-Latino | madara | Doable | No pages returned with FlareSolverr. |
| [`es/manhwaonline`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/manhwaonline) | ManhwaOnline | Standalone | Doable | No pages returned with FlareSolverr. |
| [`es/mantrazscan`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/mantrazscan) | Mantraz Scan | Standalone | Doable | Recording returned no pages. |
| [`es/plottwistnofansub`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/plottwistnofansub) | Plot Twist No Fansub | Standalone | Doable | Recording returned no pages. |
| [`es/submanhwa`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/submanhwa) | Submanhwa | Standalone | Doable | Original replay failed. The first unmatched request occurred in `07-search-query`. |
| [`es/tenkaiscan`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/tenkaiscan) | Falco Scan | Standalone | Doable | Original failed to load. |
| [`es/tmohentaiunoriginal`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/tmohentaiunoriginal) | TMOHentai (unoriginal) | Standalone | Doable | Recording returned no pages. |
| [`es/zonatmoorgunoriginal`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/zonatmoorgunoriginal) | ZonaTMO.org (unoriginal) | Standalone | Doable | Recording returned no pages. |
| [`es/jeazscans`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/jeazscans) | Jeaz Scans | Standalone | Limited | Locked, paid or VIP content |
| [`es/mangacrab`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/mangacrab) | Manga Crab | Standalone | Limited | Locked, paid or VIP content |
| [`es/mangako`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/mangako) | MangaKo | Standalone | Limited | Locked, paid or VIP content |
| [`es/mhscans`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/mhscans) | MHScans | Standalone | Limited | Locked, paid or VIP content |
| [`es/nexusscanlation`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/nexusscanlation) | NexusScanlation | Standalone | Limited | Restricted titles or chapters |
| [`es/ritto`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/ritto) | Ritto | Standalone | Limited | Restricted titles or chapters |
| [`es/taurusfansub`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/taurusfansub) | Taurus Fansub | madara | Limited | Restricted titles or chapters |
| [`es/onfmangas`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/onfmangas) | ONF MANGAS | Standalone | Check | Manual browser or cookie prompt |
| [`es/capibaratraductor`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/capibaratraductor) | CapibaraTraductor | Standalone | WebView | Browser rendering or verification |
| [`es/catmanhwas`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/catmanhwas) | Catoons | Standalone | WebView | Browser rendering or verification |
| [`es/codearc`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/codearc) | Code Arc Mangas | Standalone | WebView | Turnstile verification |
| [`es/emperorscan`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/emperorscan) | Emperor Scan | imperiomanhwa | WebView | Turnstile verification |
| [`es/ikigaimangas`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/ikigaimangas) | Ikigai Mangas | Standalone | WebView | Browser rendering or verification |
| [`es/komiwa`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/komiwa) | Komiwa | Standalone | WebView | Browser rendering or verification |
| [`es/kumanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/kumanga) | Kumanga | Standalone | WebView | Browser rendering or verification |
| [`es/yupmanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/es/yupmanga) | Yupmanga | Standalone | WebView | Browser rendering or verification |

### fr (26)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`fr/animesama`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/animesama) | AnimeSama | Standalone | Doable | No pages returned with FlareSolverr. |
| [`fr/astralmanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/astralmanga) | Astral-Manga | Standalone | Doable | Original replay failed. The first unmatched request occurred in `10-manga-update`. |
| [`fr/hentaiscanreader`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/hentaiscanreader) | Hentai Scan Reader | scanreader | Doable | Original replay failed. The first unmatched request occurred in `10-manga-update`. |
| [`fr/hentaizonebeta`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/hentaizonebeta) | HentaiZone (Beta) | Standalone | Doable | Recording returned no pages. |
| [`fr/lelscanvf`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/lelscanvf) | Lelscan-VF | fuzzydoodle | Doable | No pages returned with FlareSolverr. |
| [`fr/manganova`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/manganova) | MangaNova | Standalone | Doable | Recording returned no pages. |
| [`fr/scanreader`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/scanreader) | Scan Reader | scanreader | Doable | Original replay failed. The first unmatched request occurred in `10-manga-update`. |
| [`fr/yureiscan`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/yureiscan) | Yurei Scan | Standalone | Doable | No pages returned with FlareSolverr. |
| [`fr/aniverse`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/aniverse) | Aniverse | Standalone | Limited | Restricted titles or chapters |
| [`fr/mangahubfr`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/mangahubfr) | MangaHub.fr | madara | Limited | Locked, paid or VIP content |
| [`fr/poseidonscans`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/poseidonscans) | Poseidon Scans | Standalone | Limited | Restricted titles or chapters |
| [`fr/solarisscans`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/solarisscans) | Solaris Scans | Standalone | Limited | Restricted titles or chapters |
| [`fr/crunchyscanunoriginal`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/crunchyscanunoriginal) | CrunchyScan (unoriginal) | crunchyscanst | WebView | Turnstile verification |
| [`fr/epsilonscan`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/epsilonscan) | Epsilon Scan | pam | WebView | Browser rendering or verification |
| [`fr/japscan`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/japscan) | Japscan | Standalone | WebView | Browser rendering or verification |
| [`fr/japscanst`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/japscanst) | Japscan (unoriginal) | crunchyscanst | WebView | Turnstile verification |
| [`fr/kanakonohast`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/kanakonohast) | Kana Konoha (unoriginal) | crunchyscanst | WebView | Turnstile verification |
| [`fr/mangadraftst`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/mangadraftst) | Mangadraft (unoriginal) | crunchyscanst | WebView | Turnstile verification |
| [`fr/mangasoriginesst`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/mangasoriginesst) | Mangas Origines (unoriginal) | crunchyscanst | WebView | Turnstile verification |
| [`fr/onlyyaoiscantrad`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/onlyyaoiscantrad) | Only Yaoi Scan Trad | oyst | WebView | Turnstile verification |
| [`fr/onlyyuriscantrad`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/onlyyuriscantrad) | Only Yuri Scan Trad | oyst | WebView | Turnstile verification |
| [`fr/ono`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/ono) | Ono | Standalone | WebView | Browser rendering or verification |
| [`fr/scanmanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/scanmanga) | Scan-Manga | Standalone | WebView | Browser rendering or verification |
| [`fr/softepsilonscan`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/softepsilonscan) | Soft Epsilon Scan | pam | WebView | Browser rendering or verification |
| [`fr/sushiscanst`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/sushiscanst) | Sushiscan (unoriginal) | crunchyscanst | WebView | Turnstile verification |
| [`fr/universotakust`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/fr/universotakust) | Univers Otaku (unoriginal) | crunchyscanst | WebView | Turnstile verification |

### id (13)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`id/cgbum`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/id/cgbum) | CGBUM | Standalone | Doable | Original replay failed. The first unmatched request occurred in `12-page-list`. |
| [`id/holotoon`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/id/holotoon) | Holotoon | Standalone | Doable | No pages returned with FlareSolverr. |
| [`id/kiryuu`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/id/kiryuu) | Kiryuu | natsuid | Doable | Original replay failed. The first unmatched request occurred in `04-popular-1`. |
| [`id/komiknesia`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/id/komiknesia) | KomikNesia | Standalone | Doable | Recording returned no pages. |
| [`id/komikucom`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/id/komikucom) | Komiku.com | Standalone | Doable | Original replay failed. The first unmatched request occurred in `07-search-query`. |
| [`id/mikoroku`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/id/mikoroku) | MikoRoku | Standalone | Doable | Recording returned no pages. |
| [`id/natsu`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/id/natsu) | Natsu | natsuid | Doable | Original replay failed. The first unmatched request occurred in `04-popular-1`. |
| [`id/omicaso`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/id/omicaso) | Omicaso | Standalone | Doable | Recording returned no pages. |
| [`id/pramramadhan`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/id/pramramadhan) | Pramramadhan | Standalone | Doable | Recording returned no pages. |
| [`id/Luvyaa`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/id/Luvyaa) | Luvyaa | mangathemesia | Limited | Restricted titles or chapters |
| [`id/westmanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/id/westmanga) | West Manga | Standalone | Limited | Browser account state for extra access |
| [`id/softkomik`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/id/softkomik) | Softkomik | Standalone | WebView | Browser rendering or verification |
| [`id/voratoon`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/id/voratoon) | VoraToon | Standalone | WebView | Browser rendering or verification |

### it (1)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`it/hentaizone`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/it/hentaizone) | Hentai Zone | Standalone | Limited | Restricted titles or chapters |

### ja (30)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`ja/comicgrast`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/comicgrast) | Comic Grast | Standalone | Doable | Recording returned no pages. |
| [`ja/gaugaumonsterplus`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/gaugaumonsterplus) | Gaugau Monster Plus | Standalone | Doable | Original replay failed. The first unmatched request occurred in `12-page-list`. |
| [`ja/klto9`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/klto9) | Klto9 | Standalone | Doable | Original replay failed. The first unmatched request occurred in `10-manga-update`. |
| [`ja/miuraw`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/miuraw) | RawNaver | Standalone | Doable | No pages returned with FlareSolverr. |
| [`ja/ohtawebcomic`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/ohtawebcomic) | Ohta Web Comic | Standalone | Doable | Original replay failed. The first unmatched request occurred in `12-page-list`. |
| [`ja/piecomics`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/piecomics) | PIE COMICS | Standalone | Doable | Original replay failed. The first unmatched request occurred in `12-page-list`. |
| [`ja/rawkuma`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/rawkuma) | Rawkuma | natsuid | Doable | Original replay failed. The first unmatched request occurred in `04-popular-1`. |
| [`ja/spoilerplus`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/spoilerplus) | SpoilerPlus | Standalone | Doable | No pages returned with FlareSolverr. |
| [`ja/yomonga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/yomonga) | Yomonga | Standalone | Doable | Original replay failed. The first unmatched request occurred in `12-page-list`. |
| [`ja/alphapolis`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/alphapolis) | Alphapolis | Standalone | Limited | Restricted titles or chapters |
| [`ja/amebamanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/amebamanga) | Ameba Manga | Standalone | Limited | Restricted titles or chapters |
| [`ja/booklive`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/booklive) | BookLive | Standalone | Limited | Restricted titles or chapters |
| [`ja/cmoa`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/cmoa) | C'moA | Standalone | Limited | Restricted titles or chapters |
| [`ja/dmm`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/dmm) | DMM/FANZA | Standalone | Limited | Restricted titles or chapters |
| [`ja/ebookjapan`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/ebookjapan) | eBookJapan | Standalone | Limited | Restricted titles or chapters |
| [`ja/firecross`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/firecross) | FireCross | Standalone | Limited | Restricted titles or chapters |
| [`ja/fodfuji`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/fodfuji) | FOD | Standalone | Limited | Restricted titles or chapters |
| [`ja/hakusensha`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/hakusensha) | Hakusensha e-net | Standalone | Limited | Browser account state for extra access |
| [`ja/honto`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/honto) | Honto | Standalone | Limited | Restricted titles or chapters |
| [`ja/linemanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/linemanga) | Line Manga | Standalone | Limited | Restricted titles or chapters |
| [`ja/magazinepocket`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/magazinepocket) | Magazine Pocket | Standalone | Limited | Restricted titles or chapters |
| [`ja/mangaupjapan`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/mangaupjapan) | Manga UP! (Japan) | Standalone | Limited | Locked, paid or VIP content |
| [`ja/musicbookjp`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/musicbookjp) | Music Book Japan | Standalone | Limited | Locked, paid or VIP content |
| [`ja/readerstore`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/readerstore) | Reader Store | Standalone | Limited | Restricted titles or chapters |
| [`ja/sokuyomi`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/sokuyomi) | Sokuyomi | Standalone | Limited | Optional credentials |
| [`ja/yanmaga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/yanmaga) | Weekly Young Magazine | Standalone | Limited | Restricted titles or chapters |
| [`ja/zebrack`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/zebrack) | Zebrack | Standalone | Limited | Browser account state for extra access |
| [`ja/rawfree`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/rawfree) | Rawfree | zing | Check | Manual browser or cookie prompt |
| [`ja/bookwalkerjp`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/bookwalkerjp) | BookWalker Japan | Standalone | WebView | Browser rendering or verification |
| [`ja/mangarawbest`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ja/mangarawbest) | Mangaraw.best | Standalone | WebView | Browser rendering or verification |

### ko (9)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`ko/blacktoon`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ko/blacktoon) | BlackToon | Standalone | Doable | Recording returned no pages. |
| [`ko/ddtoon`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ko/ddtoon) | DDToon | Standalone | Doable | Recording returned no pages. |
| [`ko/jjaptoon`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ko/jjaptoon) | Jjaptoon | Standalone | Doable | Recording returned no pages. |
| [`ko/marumaru`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ko/marumaru) | Marumaru | Standalone | Doable | Original replay failed. The first unmatched request occurred in `05-popular-2`. |
| [`ko/toonkor`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ko/toonkor) | Toonkor | Standalone | Doable | Original replay failed. The first unmatched request occurred in `06-latest-1`. |
| [`ko/wolfdotcom`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ko/wolfdotcom) | Wolf.com | Standalone | Doable | Original replay failed. The first unmatched request occurred in `05-popular-2`. |
| [`ko/lezhincomics`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ko/lezhincomics) | Lezhin Comics | Standalone | Limited | Restricted titles or chapters |
| [`ko/ridibooks`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ko/ridibooks) | RidiBooks | Standalone | Limited | Restricted titles or chapters |
| [`ko/sbxh`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ko/sbxh) | Newtoki (SBXH) | Standalone | WebView | Browser rendering or verification |

### pt (37)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`pt/apecomics`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/apecomics) | Capitoons | mangawork | Doable | Original replay failed. The first unmatched request occurred in `10-manga-update`. |
| [`pt/blitztoons`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/blitztoons) | Blitz Toons | Standalone | Doable | No pages returned with FlareSolverr. |
| [`pt/brasilhentai`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/brasilhentai) | Brasil Hentai | Standalone | Doable | Recording returned no pages. |
| [`pt/hentaitecanet`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/hentaitecanet) | Hentai Teca.net | madara | Doable | No pages returned with FlareSolverr. |
| [`pt/leitordemangas`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/leitordemangas) | Leitor de Mangas | aurora | Doable | No pages returned with FlareSolverr. |
| [`pt/littletyrant`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/littletyrant) | Little Tyrant | madara | Doable | No pages returned with FlareSolverr. |
| [`pt/lycantoons`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/lycantoons) | Lycan Toons | Standalone | Doable | No pages returned with FlareSolverr. |
| [`pt/mangaflix`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/mangaflix) | Manga Flix | Standalone | Doable | No pages returned with FlareSolverr. |
| [`pt/manganyx`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/manganyx) | Manga NXY | aurora | Doable | No pages returned with FlareSolverr. |
| [`pt/mangasbrasuka`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/mangasbrasuka) | Mangas Brasuka | aurora | Doable | No pages returned with FlareSolverr. |
| [`pt/mangastop`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/mangastop) | Manga Stop | Standalone | Doable | No pages returned with FlareSolverr. |
| [`pt/mangeek`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/mangeek) | ManGeek | Standalone | Doable | Original replay failed. The first unmatched request occurred in `04-popular-1`. |
| [`pt/mugiwarasoficial`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/mugiwarasoficial) | Mugiwaras Oficial | aurora | Doable | No pages returned with FlareSolverr. |
| [`pt/muitohentai`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/muitohentai) | Muito Hentai | Standalone | Doable | No pages returned with FlareSolverr. |
| [`pt/pizzariascan`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/pizzariascan) | PizzariaScan | mangawork | Doable | Original replay failed. The first unmatched request occurred in `10-manga-update`. |
| [`pt/plumacomics`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/plumacomics) | Pluma Comics | Standalone | Doable | No pages returned with FlareSolverr. |
| [`pt/portalyaoi`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/portalyaoi) | Portal Yaoi | madara | Doable | No pages returned with FlareSolverr. |
| [`pt/remangas`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/remangas) | NoxManga | Standalone | Doable | No pages returned with FlareSolverr. |
| [`pt/saikaiscan`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/saikaiscan) | Saikai Scan | Standalone | Doable | No pages returned with FlareSolverr. |
| [`pt/spectralscan`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/spectralscan) | Nexus Toons | Standalone | Doable | No pages returned with FlareSolverr. |
| [`pt/sssscanlator`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/sssscanlator) | Yomu Comics | Standalone | Doable | Recording returned no pages. |
| [`pt/yaoifanclub`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/yaoifanclub) | Yaoi Fan Club | madara | Doable | No pages returned with FlareSolverr. |
| [`pt/yomumangas`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/yomumangas) | Yomu Mangás | Standalone | Doable | No pages returned with FlareSolverr. |
| [`pt/blackoutcomics`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/blackoutcomics) | Blackout Comics | Standalone | Check | Login redirect or access guard, test guest reading |
| [`pt/funktoon`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/funktoon) | Funktoon | Standalone | Check | Browser token refresh in reader |
| [`pt/huntersscans`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/huntersscans) | Hunters Scans | madara | Check | Login redirect or access guard, test guest reading |
| [`pt/leituramanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/leituramanga) | Leitura Manga | Standalone | Check | Manual browser or cookie prompt |
| [`pt/pinkseaunicorn`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/pinkseaunicorn) | Pink Sea Unicorn | madara | Check | Login redirect or access guard, test guest reading |
| [`pt/randomscan`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/randomscan) | Lura Toon | Standalone | Check | Login redirect or access guard, test guest reading |
| [`pt/rfdragonscan`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/rfdragonscan) | RF Dragon Scan | Standalone | Check | Login redirect or access guard, test guest reading |
| [`pt/kuromangas`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/kuromangas) | KuroMangas | Standalone | Account | Login via settings or browser |
| [`pt/mediocretoons`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/mediocretoons) | Mediocre Toons | Standalone | Account | API credentials required |
| [`pt/mangadash`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/mangadash) | MangaDash | Standalone | WebView | Turnstile verification |
| [`pt/mangalivre`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/mangalivre) | ToonLivre | Standalone | WebView | Turnstile verification |
| [`pt/xxxyaoi`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/xxxyaoi) | XXX Yaoi | Standalone | WebView | Turnstile verification |
| [`pt/argosscan`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/argosscan) | Argos Scan | Standalone | Both | Discord login through WebView for API access |
| [`pt/gibiverso`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/pt/gibiverso) | Gibiverso | Standalone | Both | Catalog and reader API require a WebView login session |

### ru (17)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`ru/henchan`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ru/henchan) | HenChan | multichan | Doable | Recording returned no pages. |
| [`ru/mangachan`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ru/mangachan) | MangaChan | multichan | Doable | Recording returned no pages. |
| [`ru/mangamen`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ru/mangamen) | MangaMen | Standalone | Doable | Recording returned no pages. |
| [`ru/yagamiproject`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ru/yagamiproject) | YagamiProject | Standalone | Doable | Recording returned no pages. |
| [`ru/yaoichan`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ru/yaoichan) | YaoiChan | multichan | Doable | Recording returned no pages. |
| [`ru/hentailib`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ru/hentailib) | HentaiLib | libgroup | Limited | Manual token or browser login for protected requests |
| [`ru/mangabuff`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ru/mangabuff) | MangaBuff | Standalone | Limited | Restricted titles or chapters |
| [`ru/mangalib`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ru/mangalib) | MangaLib | libgroup | Limited | Manual token or browser login for protected requests |
| [`ru/mintmanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ru/mintmanga) | MintManga | grouple | Limited | Protected chapters may require login or unlock |
| [`ru/readmanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ru/readmanga) | ReadManga | grouple | Limited | Protected chapters may require login or unlock |
| [`ru/seimanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ru/seimanga) | SeiManga | grouple | Limited | Protected chapters may require login or unlock |
| [`ru/selfmanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ru/selfmanga) | SelfManga | grouple | Limited | Protected chapters may require login or unlock |
| [`ru/slashlib`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ru/slashlib) | SlashLib | libgroup | Limited | Manual token or browser login for protected requests |
| [`ru/usagi`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ru/usagi) | Usagi | grouple | Limited | Protected chapters may require login or unlock |
| [`ru/allhentai`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ru/allhentai) | AllHentai | grouple | Check | Login redirect or access guard, test guest reading |
| [`ru/rutoki`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ru/rutoki) | Rutoki | Standalone | Check | Manual browser or cookie prompt |
| [`ru/comx`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/ru/comx) | Com-X | Standalone | WebView | Browser rendering or verification |

### th (7)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`th/doodmanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/th/doodmanga) | Doodmanga | madara | Doable | No pages returned with FlareSolverr. |
| [`th/mangakimi`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/th/mangakimi) | MangaKimi | mangathemesia | Doable | No pages returned with FlareSolverr. |
| [`th/manhuabug`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/th/manhuabug) | ManhuaBug | madara | Doable | No pages returned with FlareSolverr. |
| [`th/manhuathai`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/th/manhuathai) | ManhuaThai | madara | Doable | Recording returned no pages. |
| [`th/manhwabreakup`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/th/manhwabreakup) | ManhwaBreakup | madara | Doable | No pages returned with FlareSolverr. |
| [`th/whytoon`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/th/whytoon) | WhyToon | Standalone | Limited | Restricted titles or chapters |
| [`th/readtoon`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/th/readtoon) | ReadToon | Standalone | Check | Manual browser or cookie prompt |

### tr (19)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`tr/averisfansub`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/tr/averisfansub) | Averis Fansub | madara | Doable | Recording returned no pages. |
| [`tr/juratempest`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/tr/juratempest) | JuraTempest | Standalone | Doable | Recording returned no pages. |
| [`tr/mangaportali`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/tr/mangaportali) | Manga Portalı | Standalone | Doable | No pages returned with FlareSolverr. |
| [`tr/mangitto`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/tr/mangitto) | Mangitto | Standalone | Doable | No pages returned with FlareSolverr. |
| [`tr/okutoon`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/tr/okutoon) | OkuToon | Standalone | Doable | No pages returned with FlareSolverr. |
| [`tr/piescans`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/tr/piescans) | Piescans | Standalone | Doable | Recording returned no pages. |
| [`tr/ailurascans`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/tr/ailurascans) | Ailura Scans | duckscans | Limited | Protected chapters may require login or unlock |
| [`tr/duckscans`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/tr/duckscans) | Duck Scans | duckscans | Limited | Protected chapters may require login or unlock |
| [`tr/mangatr`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/tr/mangatr) | Manga-TR | Standalone | Limited | Restricted titles or chapters |
| [`tr/milasub`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/tr/milasub) | MilaSub | madara | Limited | Restricted titles or chapters |
| [`tr/oblivionscans`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/tr/oblivionscans) | Oblivion Scans | duckscans | Limited | Protected chapters may require login or unlock |
| [`tr/seitoon`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/tr/seitoon) | Seitoon | Standalone | Limited | Locked, paid or VIP content |
| [`tr/hattorimanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/tr/hattorimanga) | Hattori Manga | Standalone | Check | Reader may ask user to open site |
| [`tr/mangadusleri`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/tr/mangadusleri) | Mangadusleri | Standalone | Check | Reader may ask user to open site |
| [`tr/mangakutuphanem`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/tr/mangakutuphanem) | Manga Kütüphanem | Standalone | Check | Reader may ask user to open site |
| [`tr/niverafansub`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/tr/niverafansub) | Nivera Fansub | madara | Check | Login redirect or access guard, test guest reading |
| [`tr/opiatoon`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/tr/opiatoon) | Opiatoon | madara | Check | Login redirect or access guard, test guest reading |
| [`tr/araznovel`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/tr/araznovel) | ArazNovel | Standalone | WebView | Browser rendering or verification |
| [`tr/golgebahcesi`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/tr/golgebahcesi) | Gölge Bahçesi | Standalone | WebView | Turnstile verification |

### uk (1)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`uk/mangarama`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/uk/mangarama) | Mangarama | madara | Limited | Locked, paid or VIP content |

### vi (18)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`vi/fastscan`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/vi/fastscan) | FastScan | Standalone | Doable | No pages returned with FlareSolverr. |
| [`vi/hentaivnx`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/vi/hentaivnx) | HentaiVNx | Standalone | Doable | No pages returned with FlareSolverr. |
| [`vi/metruyen18sbs`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/vi/metruyen18sbs) | MeTruyen18 | Standalone | Doable | Recording returned no pages. |
| [`vi/vietmanhwa`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/vi/vietmanhwa) | VietManhwa | Standalone | Doable | Recording returned no pages. |
| [`vi/ariverse`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/vi/ariverse) | Ariverse | Standalone | Limited | Browser account state for extra access |
| [`vi/lavibitwindroom`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/vi/lavibitwindroom) | LavibitWindroom | Standalone | Limited | Locked, paid or VIP content |
| [`vi/moetruyen`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/vi/moetruyen) | MoeTruyen | bfang | Limited | Protected chapters may require login or unlock |
| [`vi/truyenqqvn`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/vi/truyenqqvn) | TruyenQQ VN | Standalone | Limited | Restricted titles or chapters |
| [`vi/tuitruyen`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/vi/tuitruyen) | TuiTruyen | bfang | Limited | Protected chapters may require login or unlock |
| [`vi/vitruyen`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/vi/vitruyen) | ViTruyen | Standalone | Limited | Browser account state for extra access |
| [`vi/damconuong`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/vi/damconuong) | DamCoNuong | Standalone | WebView | Browser rendering or verification |
| [`vi/dualeotruyen`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/vi/dualeotruyen) | Dua Leo Truyen | Standalone | WebView | Browser rendering or verification |
| [`vi/goctruyentranhvui`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/vi/goctruyentranhvui) | Goc Truyen Tranh Vui | Standalone | WebView | Browser rendering or verification |
| [`vi/hentaicube`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/vi/hentaicube) | CBHentai | madara | WebView | Turnstile verification |
| [`vi/hv2tcomics`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/vi/hv2tcomics) | Học Viện 2Ten | Standalone | WebView | Browser rendering or verification |
| [`vi/lxhentai`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/vi/lxhentai) | LXManga | Standalone | WebView | Turnstile verification |
| [`vi/yurigarden`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/vi/yurigarden) | YuriGarden | Standalone | Both | Reader needs browser account token |
| [`vi/yurineko`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/vi/yurineko) | YuriNeko | Standalone | Both | Reader needs browser account token |

### zh (25)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`zh/cmanhua`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/cmanhua) | CManhua | Standalone | Doable | Recording returned no pages. |
| [`zh/iqiyi`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/iqiyi) | Iqiyi | Standalone | Doable | Original replay failed. The first unmatched request occurred in `04-popular-1`. |
| [`zh/manwamanhua`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/manwamanhua) | Manwa Manhua | Standalone | Doable | Original replay failed. The first unmatched request occurred in `05-popular-2`. |
| [`zh/mh160`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/mh160) | Manhua160 | Standalone | Doable | Original replay failed. The first unmatched request occurred in `07-search-query`. |
| [`zh/mhkami`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/mhkami) | MHkami | Standalone | Doable | Recording returned no pages. |
| [`zh/rumanhuaunoriginal`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/rumanhuaunoriginal) | Rumanhua (unoriginal) | Standalone | Doable | Recording returned no pages. |
| [`zh/bakamh`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/bakamh) | Baka Manhua | madara | Limited | Restricted titles or chapters |
| [`zh/bilibilimanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/bilibilimanga) | BILIBILI MANGA | Standalone | Limited | Restricted titles or chapters |
| [`zh/creativecomic`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/creativecomic) | Creative Comic Collection | Standalone | Limited | Browser account state for extra access |
| [`zh/hanabimanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/hanabimanga) | HanabiManga | Standalone | Limited | Optional credentials |
| [`zh/jinmantiantang`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/jinmantiantang) | Jinman Tiantang | Standalone | Limited | Account-only filters, library or extra results |
| [`zh/tongli`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/tongli) | Tongli | Standalone | Limited | Optional credentials |
| [`zh/bikamanhua`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/bikamanhua) | Bika Manhua (unoriginal) | mccms | Check | Search may prompt for browser CAPTCHA |
| [`zh/manhuamanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/manhuamanga) | Manhua Manga | mccms | Check | Search may prompt for browser CAPTCHA |
| [`zh/manhuaren`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/manhuaren) | Manhuaren | Standalone | Check | App token fallback if anonymous registration fails |
| [`zh/manhuawu`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/manhuawu) | Manhuawu | mccms | Check | Search may prompt for browser CAPTCHA |
| [`zh/miaoqu`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/miaoqu) | Miaoqu Manhua | mccms | Check | Search may prompt for browser CAPTCHA |
| [`zh/noyacg`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/noyacg) | NoyAcg | Standalone | Check | Session or credential check on request |
| [`zh/qimanwu`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/qimanwu) | Qimanwu | mccms | Check | Search may prompt for browser CAPTCHA |
| [`zh/sixmh`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/sixmh) | 6Manhua | mccms | Check | Search may prompt for browser CAPTCHA |
| [`zh/tibiucomics`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/tibiucomics) | TIBIU Comics | mccms | Check | Search may prompt for browser CAPTCHA |
| [`zh/wnacg`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/wnacg) | WNACG | Standalone | Check | Reader may ask user to open site |
| [`zh/picacomic`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/picacomic) | Picacomic | Standalone | Account | API credentials required |
| [`zh/bilimanga`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/bilimanga) | BiliManga | Standalone | WebView | Browser rendering or verification |
| [`zh/bookwalkertw`](https://github.com/keiyoushi/extensions-source/tree/755aba3059995425eeab7353ea83990c944e5032/src/zh/bookwalkertw) | BookWalker Taiwan | Standalone | WebView | Browser rendering or verification |
