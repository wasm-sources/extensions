# Unported upstream extensions

**342 of 1,728 upstream extensions still need a Rust implementation.** The other 1,386 have a Rust port (80.2%). Three of those use a different package ID, so 345 upstream packages lack an exact ID match.

Compared [upstream main at `b33ebd8cff`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d) with local `sources/` on 2026-12-15, after the sync from `755aba3059` (23 upstream commits).

| Implementation status | Extensions |
|---|---:|
| Standalone Rust port with matching package ID | 723 |
| Shared Rust engine with matching package ID | 660 |
| Shared Rust engine with a different package ID | 3 |
| Missing standalone port | 252 |
| Missing theme site | 90 |
| **Total** | **1,728** |

## Port feasibility

**Start with the 145 Doable extensions.** Another 88 are candidates for partial ports. Check guest access on 41 before committing to a port. The remaining 68 have an account or browser dependency in the upstream workflow.

| Status | Count | What to do |
|---|---:|---|
| Doable | 145 | Try recording and replay first. No account or WebView requirement was found for ordinary use. |
| Limited | 88 | Target public content first. Expect gaps such as locked chapters, bookmarks or browser history. |
| Check | 41 | Verify guest access, server setup or a conditional challenge before deciding. |
| Account | 6 | Defer anonymous use. The source expects credentials or a signed-in session. |
| WebView | 56 | Defer full parity without browser support. The source uses browser rendering, storage or verification. |
| Both | 6 | Defer until both account access and a browser session are available. |
| **Total** | **342** | |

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

`all` is the multilingual directory. Each directory lists candidates first and blockers last. Recording notes reflect the 2026-12-12 run, updated by the 2026-12-14 run at `b33ebd8cff`. An empty page list means the recording could not prove reading works. The theme comes from upstream Gradle. A missing site may already have a shared Rust engine.

| Directory | Upstream | Implemented | Missing standalone | Missing theme sites | Total missing |
|---|---:|---:|---:|---:|---:|
| [all](#all-45) | 196 | 151 | 44 | 1 | 45 |
| [ar](#ar-7) | 62 | 55 | 6 | 1 | 7 |
| bg | 1 | 1 | 0 | 0 | 0 |
| bn | 1 | 1 | 0 | 0 | 0 |
| ca | 2 | 2 | 0 | 0 | 0 |
| cs | 2 | 2 | 0 | 0 | 0 |
| [de](#de-1) | 2 | 1 | 1 | 0 | 1 |
| [en](#en-63) | 479 | 416 | 43 | 20 | 63 |
| [es](#es-32) | 134 | 102 | 26 | 6 | 32 |
| [fr](#fr-26) | 63 | 37 | 11 | 15 | 26 |
| hi | 1 | 1 | 0 | 0 | 0 |
| [id](#id-13) | 96 | 83 | 10 | 3 | 13 |
| [it](#it-1) | 20 | 19 | 1 | 0 | 1 |
| [ja](#ja-30) | 158 | 128 | 28 | 2 | 30 |
| [ko](#ko-9) | 19 | 10 | 9 | 0 | 9 |
| [pt](#pt-35) | 133 | 98 | 25 | 10 | 35 |
| [ru](#ru-17) | 33 | 16 | 5 | 12 | 17 |
| [th](#th-3) | 54 | 51 | 2 | 1 | 3 |
| [tr](#tr-17) | 98 | 81 | 10 | 7 | 17 |
| [uk](#uk-1) | 7 | 6 | 0 | 1 | 1 |
| [vi](#vi-17) | 84 | 67 | 14 | 3 | 17 |
| [zh](#zh-25) | 83 | 58 | 17 | 8 | 25 |
| **Total** | **1,728** | **1,386** | **252** | **90** | **342** |

### all (45)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`all/achymanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/achymanga) | AchyManga | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`all/cloudinsect`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/cloudinsect) | CloudInsect | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`all/comicklive`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/comicklive) | Comick (Unoriginal) | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`all/comicomoe`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/comicomoe) | Comico.moe | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`all/danbooru`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/danbooru) | Danbooru | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`all/doudoudoujin`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/doudoudoujin) | DouDouDoujin | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`all/dragonballmultiverse`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/dragonballmultiverse) | Dragon Ball Multiverse | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`all/freeadultcomix`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/freeadultcomix) | Free Adult Comix | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`all/hennojin`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/hennojin) | Hennojin | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`all/koakuma`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/koakuma) | Koakuma | Standalone | Doable | Replaces HDoujin and SchaleNetwork upstream. Original replay failed at `b33ebd8c`: the page-list request differs from the recording. |
| [`all/mangamillion`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/mangamillion) | Manga Million | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`all/mangatoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/mangatoon) | MangaToon (Limited) | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`all/manhuarm`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/manhuarm) | Manhuarm | manhuarm | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`all/myreadingmanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/myreadingmanga) | MyReadingManga | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`all/novelcool`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/novelcool) | NovelCool | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`all/swarm`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/swarm) | Swarm | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`all/xasiatalbums`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/xasiatalbums) | Xasiat Albums | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`all/xcomic`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/xcomic) | XCOMIC | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`all/yaoime`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/yaoime) | Yaoi.me | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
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
| [`all/comikey`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/comikey) | Comikey | Standalone | WebView | Browser rendering or verification |
| [`all/lunaranime`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/all/lunaranime) | Lunar Manga | Standalone | WebView | Browser rendering or verification |

### ar (7)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`ar/goonscans`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ar/goonscans) | Goon Scans | mangathemesia | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`ar/mangadar`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ar/mangadar) | MangaDar | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`ar/stellarsaber`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ar/stellarsaber) | StellarSaber | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`ar/duskoryvile`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ar/duskoryvile) | Duskoryvile | Standalone | Check | Session or credential check on request |
| [`ar/mangatek`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ar/mangatek) | MangaTek | Standalone | Check | Turnstile on protected overlays |
| [`ar/dilar`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ar/dilar) | Dilar | Standalone | WebView | Browser rendering or verification |
| [`ar/procomic`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ar/procomic) | ProComic | Standalone | WebView | Turnstile verification |

### de (1)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`de/mangatube`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/de/mangatube) | Manga Tube | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |

### en (63)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`en/atsumaru`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/atsumaru) | Atsumaru | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/bakaloli`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/bakaloli) | Bakaloli | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`en/comizy`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/comizy) | Comizy | mangak | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/digitalcomicmuseum`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/digitalcomicmuseum) | Digital Comic Museum | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/gwtb`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/gwtb) | Gone with the Blastwave | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/hentai4free`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/hentai4free) | Hentai4Free | madara | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/hentaifull`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/hentaifull) | HentaiFull | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`en/hiveworks`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/hiveworks) | Hiveworks Comics | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/mangabuddy`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangabuddy) | MangaK | mangak | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/mangafoxfun`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangafoxfun) | MangaFox.fun | mangahub | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/mangahereonl`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangahereonl) | MangaHere.onl | mangahub | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/mangahubio`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangahubio) | MangaHub | mangahub | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/mangakakalotfun`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangakakalotfun) | Mangakakalot.fun | mangahub | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/mangalix`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangalix) | MangaLix | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`en/mangamob`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangamob) | Comivex | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`en/mangamtl`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangamtl) | Manga MTL | manhuarm | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`en/manganel`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/manganel) | MangaNel | mangahub | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/mangaonlinefun`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangaonlinefun) | MangaOnline.fun | mangahub | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/mangapandaonl`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangapandaonl) | MangaPanda.onl | mangahub | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/mangareadersite`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangareadersite) | MangaReader.site | mangahub | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/mangataro`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangataro) | MangaTaro | mangataro | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/mangatoday`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangatoday) | MangaToday | mangahub | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/manhwaz`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/manhwaz) | ManhwaZ | Standalone | Doable | Original replay passes at `b33ebd8c`. Port deferred: the crate name `manhwaz` is taken by the ManhwaZ theme engine. |
| [`en/onemangaco`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/onemangaco) | 1Manga.co | mangahub | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/onemangainfo`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/onemangainfo) | OneManga.info | mangahub | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/oppaistream`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/oppaistream) | Oppai Stream | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`en/roliascan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/roliascan) | Rolia Scan | mangataro | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/streamexunoriginal`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/streamexunoriginal) | StreameX (unoriginal) | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`en/toonilyme`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/toonilyme) | ToonTop | mangak | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`en/toonz`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/toonz) | Toonz/Toonx | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`en/visionhaze`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/visionhaze) | Vision Haze | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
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
| [`en/allanime`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/allanime) | AllManga | Standalone | WebView | Browser rendering or verification |
| [`en/batcave`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/batcave) | BatCave | Standalone | WebView | Browser rendering or verification |
| [`en/coffeemangaunoriginal`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/coffeemangaunoriginal) | Coffee Manga (Unoriginal) | imperiomanhwa | WebView | Turnstile verification |
| [`en/dreammanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/dreammanga) | Dream-Manga | Standalone | WebView | Browser rendering or verification |
| [`en/infinityscans`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/infinityscans) | InfinityScans | Standalone | WebView | Browser rendering or verification |
| [`en/mangabay`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangabay) | Manga-Bay | Standalone | WebView | Browser rendering or verification |
| [`en/mangacloud`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/mangacloud) | MangaCloud | Standalone | WebView | Turnstile verification |
| [`en/reimanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/reimanga) | ReiManga | Standalone | WebView | Turnstile verification |
| [`en/spyfakku`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/spyfakku) | SpyFakku | Standalone | WebView | Browser rendering or verification |
| [`en/templescan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/templescan) | Temple Scan | Standalone | WebView | Browser rendering or verification |
| [`en/webtoonlib`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/webtoonlib) | WebtoonLib | Standalone | WebView | Turnstile verification |
| [`en/theblank`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/theblank) | The Blank | Standalone | Both | Signed-in WebView session for API calls |
| [`en/toptoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/en/toptoon) | Toptoon | Standalone | Both | Reader needs session and browser device ID |

### es (32)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`es/aquellosquetraducen`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/aquellosquetraducen) | Aquellos Que Traducen Scan | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`es/barmanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/barmanga) | BarManga | madara | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`es/dragontranslationorg`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/dragontranslationorg) | DragonTranslation.org | madara | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`es/fokascans`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/fokascans) | FokaScans | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`es/ichijou`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/ichijou) | Ichijou Translations | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`es/lectorjpg`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/lectorjpg) | LectorJPG | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`es/lectorxd`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/lectorxd) | LectorXD | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`es/mangasin`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/mangasin) | Mangas.in | mmrcms | Doable | Original replay passes at `b33ebd8c`. Port deferred: the chapter list needs the synchrony JS deobfuscator and CryptoJS AES, which need a shared port first. |
| [`es/mangasnosekai`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/mangasnosekai) | Mangas No Sekai | madara | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`es/mangavault`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/mangavault) | MangaVault | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`es/manhwaonline`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/manhwaonline) | ManhwaOnline | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`es/mantrazscan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/mantrazscan) | Mantraz Scan | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`es/plottwistnofansub`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/plottwistnofansub) | Plot Twist No Fansub | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`es/submanhwa`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/submanhwa) | Submanhwa | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`es/tenkaiscan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/tenkaiscan) | Falco Scan | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`es/tmohentaiunoriginal`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/tmohentaiunoriginal) | TMOHentai (unoriginal) | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`es/zonatmoorgunoriginal`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/zonatmoorgunoriginal) | ZonaTMO.org (unoriginal) | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`es/mangacrab`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/mangacrab) | Manga Crab | Standalone | Limited | Locked, paid or VIP content |
| [`es/mangako`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/mangako) | MangaKo | Standalone | Limited | Locked, paid or VIP content |
| [`es/mhscans`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/mhscans) | MHScans | Standalone | Limited | Locked, paid or VIP content |
| [`es/nexusscanlation`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/nexusscanlation) | NexusScanlation | Standalone | Limited | Restricted titles or chapters |
| [`es/ritto`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/ritto) | Ritto | Standalone | Limited | Restricted titles or chapters |
| [`es/taurusfansub`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/taurusfansub) | Taurus Fansub | madara | Limited | Restricted titles or chapters |
| [`es/onfmangas`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/onfmangas) | ONF MANGAS | Standalone | Check | Manual browser or cookie prompt |
| [`es/capibaratraductor`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/capibaratraductor) | CapibaraTraductor | Standalone | WebView | Browser rendering or verification |
| [`es/catmanhwas`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/catmanhwas) | Catoons | Standalone | WebView | Browser rendering or verification |
| [`es/codearc`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/codearc) | Code Arc Mangas | Standalone | WebView | Turnstile verification |
| [`es/emperorscan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/emperorscan) | Emperor Scan | imperiomanhwa | WebView | Turnstile verification |
| [`es/ikigaimangas`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/ikigaimangas) | Ikigai Mangas | Standalone | WebView | Browser rendering or verification |
| [`es/komiwa`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/komiwa) | Komiwa | Standalone | WebView | Browser rendering or verification |
| [`es/kumanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/kumanga) | Kumanga | Standalone | WebView | Browser rendering or verification |
| [`es/yupmanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/es/yupmanga) | Yupmanga | Standalone | WebView | Browser rendering or verification |

### fr (26)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`fr/animesama`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/animesama) | AnimeSama | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`fr/astralmanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/astralmanga) | Astral-Manga | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`fr/hentaiscanreader`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/hentaiscanreader) | Hentai Scan Reader | scanreader | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`fr/hentaizonebeta`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/hentaizonebeta) | HentaiZone (Beta) | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`fr/lelscanvf`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/lelscanvf) | Lelscan-VF | fuzzydoodle | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`fr/manganova`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/manganova) | MangaNova | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`fr/scanreader`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/scanreader) | Scan Reader | scanreader | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`fr/yureiscan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/yureiscan) | Yurei Scan | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`fr/aniverse`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/aniverse) | Aniverse | Standalone | Limited | Restricted titles or chapters |
| [`fr/mangahubfr`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/mangahubfr) | MangaHub.fr | madara | Limited | Locked, paid or VIP content |
| [`fr/poseidonscans`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/poseidonscans) | Poseidon Scans | Standalone | Limited | Restricted titles or chapters |
| [`fr/solarisscans`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/solarisscans) | Solaris Scans | Standalone | Limited | Restricted titles or chapters |
| [`fr/crunchyscanunoriginal`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/crunchyscanunoriginal) | CrunchyScan (unoriginal) | crunchyscanst | WebView | Turnstile verification |
| [`fr/epsilonscan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/epsilonscan) | Epsilon Scan | pam | WebView | Browser rendering or verification |
| [`fr/japscan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/japscan) | Japscan | Standalone | WebView | Browser rendering or verification |
| [`fr/japscanst`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/japscanst) | Japscan (unoriginal) | crunchyscanst | WebView | Turnstile verification |
| [`fr/kanakonohast`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/kanakonohast) | Kana Konoha (unoriginal) | crunchyscanst | WebView | Turnstile verification |
| [`fr/mangadraftst`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/mangadraftst) | Mangadraft (unoriginal) | crunchyscanst | WebView | Turnstile verification |
| [`fr/mangasoriginesst`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/mangasoriginesst) | Mangas Origines (unoriginal) | crunchyscanst | WebView | Turnstile verification |
| [`fr/onlyyaoiscantrad`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/onlyyaoiscantrad) | Only Yaoi Scan Trad | oyst | WebView | Turnstile verification |
| [`fr/onlyyuriscantrad`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/onlyyuriscantrad) | Only Yuri Scan Trad | oyst | WebView | Turnstile verification |
| [`fr/ono`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/ono) | Ono | Standalone | WebView | Browser rendering or verification |
| [`fr/scanmanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/scanmanga) | Scan-Manga | Standalone | WebView | Browser rendering or verification |
| [`fr/softepsilonscan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/softepsilonscan) | Soft Epsilon Scan | pam | WebView | Browser rendering or verification |
| [`fr/sushiscanst`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/sushiscanst) | Sushiscan (unoriginal) | crunchyscanst | WebView | Turnstile verification |
| [`fr/universotakust`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/fr/universotakust) | Univers Otaku (unoriginal) | crunchyscanst | WebView | Turnstile verification |

### id (13)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`id/Luvyaa`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/id/Luvyaa) | Luvyaa | mangathemesia | Doable |  |
| [`id/cgbum`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/id/cgbum) | CGBUM | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`id/holotoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/id/holotoon) | Holotoon | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`id/kiryuu`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/id/kiryuu) | Kiryuu | natsuid | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`id/komiknesia`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/id/komiknesia) | KomikNesia | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`id/komikucom`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/id/komikucom) | Komiku.com | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`id/mikoroku`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/id/mikoroku) | MikoRoku | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`id/natsu`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/id/natsu) | Natsu | natsuid | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`id/omicaso`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/id/omicaso) | Omicaso | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`id/pramramadhan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/id/pramramadhan) | Pramramadhan | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`id/westmanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/id/westmanga) | West Manga | Standalone | Limited | Browser account state for extra access |
| [`id/softkomik`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/id/softkomik) | Softkomik | Standalone | WebView | Browser rendering or verification |
| [`id/voratoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/id/voratoon) | VoraToon | Standalone | WebView | Browser rendering or verification |

### it (1)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`it/hentaizone`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/it/hentaizone) | Hentai Zone | Standalone | Limited | Restricted titles or chapters |

### ja (30)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`ja/comicgrast`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/comicgrast) | Comic Grast | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`ja/gaugaumonsterplus`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/gaugaumonsterplus) | Gaugau Monster Plus | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`ja/klto9`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/klto9) | Klto9 | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`ja/miuraw`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/miuraw) | RawNaver | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`ja/ohtawebcomic`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/ohtawebcomic) | Ohta Web Comic | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`ja/piecomics`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/piecomics) | PIE COMICS | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`ja/rawkuma`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/rawkuma) | Rawkuma | natsuid | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`ja/spoilerplus`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/spoilerplus) | SpoilerPlus | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`ja/yomonga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/yomonga) | Yomonga | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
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
| [`ja/bookwalkerjp`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/bookwalkerjp) | BookWalker Japan | Standalone | WebView | Browser rendering or verification |
| [`ja/mangarawbest`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ja/mangarawbest) | Mangaraw.best | Standalone | WebView | Browser rendering or verification |

### ko (9)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`ko/blacktoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ko/blacktoon) | BlackToon | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`ko/ddtoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ko/ddtoon) | DDToon | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`ko/jjaptoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ko/jjaptoon) | Jjaptoon | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`ko/marumaru`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ko/marumaru) | Marumaru | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`ko/toonkor`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ko/toonkor) | Toonkor | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`ko/wolfdotcom`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ko/wolfdotcom) | Wolf.com | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`ko/lezhincomics`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ko/lezhincomics) | Lezhin Comics | Standalone | Limited | Restricted titles or chapters |
| [`ko/ridibooks`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ko/ridibooks) | RidiBooks | Standalone | Limited | Restricted titles or chapters |
| [`ko/sbxh`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ko/sbxh) | Newtoki (SBXH) | Standalone | WebView | Browser rendering or verification |

### pt (35)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`pt/apecomics`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/apecomics) | Capitoons | mangawork | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`pt/blitztoons`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/blitztoons) | Blitz Toons | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/brasilhentai`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/brasilhentai) | Brasil Hentai | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/hentaitecanet`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/hentaitecanet) | Hentai Teca.net | madara | Doable | Original replay passes at `b33ebd8c`. Port deferred: the site class overrides filters, search, details and a re-upload preference, beyond what a Madara descriptor can express. |
| [`pt/leitordemangas`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/leitordemangas) | Leitor de Mangas | aurora | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`pt/littletyrant`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/littletyrant) | Little Tyrant | madara | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/lycantoons`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/lycantoons) | Lycan Toons | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/mangaflix`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/mangaflix) | Manga Flix | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`pt/manganyx`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/manganyx) | Manga NXY | aurora | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/mangasbrasuka`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/mangasbrasuka) | Mangas Brasuka | aurora | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/mangastop`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/mangastop) | Manga Stop | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`pt/mangeek`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/mangeek) | ManGeek | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/mugiwarasoficial`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/mugiwarasoficial) | Mugiwaras Oficial | aurora | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/muitohentai`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/muitohentai) | Muito Hentai | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/pizzariascan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/pizzariascan) | PizzariaScan | mangawork | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/plumacomics`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/plumacomics) | Pluma Comics | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/remangas`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/remangas) | NoxManga | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/saikaiscan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/saikaiscan) | Saikai Scan | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/spectralscan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/spectralscan) | Nexus Toons | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`pt/sssscanlator`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/sssscanlator) | Yomu Comics | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`pt/yomumangas`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/yomumangas) | Yomu Mangás | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`pt/blackoutcomics`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/blackoutcomics) | Blackout Comics | Standalone | Check | Login redirect or access guard, test guest reading |
| [`pt/funktoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/funktoon) | Funktoon | Standalone | Check | Browser token refresh in reader |
| [`pt/huntersscans`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/huntersscans) | Hunters Scans | madara | Check | Login redirect or access guard, test guest reading |
| [`pt/leituramanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/leituramanga) | Leitura Manga | Standalone | Check | Manual browser or cookie prompt |
| [`pt/pinkseaunicorn`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/pinkseaunicorn) | Pink Sea Unicorn | madara | Check | Login redirect or access guard, test guest reading |
| [`pt/randomscan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/randomscan) | Lura Toon | Standalone | Check | Login redirect or access guard, test guest reading |
| [`pt/rfdragonscan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/rfdragonscan) | RF Dragon Scan | Standalone | Check | Login redirect or access guard, test guest reading |
| [`pt/kuromangas`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/kuromangas) | KuroMangas | Standalone | Account | Login via settings or browser |
| [`pt/mediocretoons`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/mediocretoons) | Mediocre Toons | Standalone | Account | API credentials required |
| [`pt/mangadash`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/mangadash) | MangaDash | Standalone | WebView | Turnstile verification |
| [`pt/mangalivre`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/mangalivre) | ToonLivre | Standalone | WebView | Turnstile verification |
| [`pt/xxxyaoi`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/xxxyaoi) | XXX Yaoi | Standalone | WebView | Turnstile verification |
| [`pt/argosscan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/argosscan) | Argos Scan | Standalone | Both | Discord login through WebView for API access |
| [`pt/gibiverso`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/pt/gibiverso) | Gibiverso | Standalone | Both | Catalog and reader API require a WebView login session |

### ru (17)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`ru/henchan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ru/henchan) | HenChan | multichan | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`ru/mangachan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ru/mangachan) | MangaChan | multichan | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`ru/mangamen`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ru/mangamen) | MangaMen | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`ru/yagamiproject`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ru/yagamiproject) | YagamiProject | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`ru/yaoichan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ru/yaoichan) | YaoiChan | multichan | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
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
| [`ru/comx`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/ru/comx) | Com-X | Standalone | WebView | Browser rendering or verification |

### th (3)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`th/manhuathai`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/th/manhuathai) | ManhuaThai | madara | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`th/whytoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/th/whytoon) | WhyToon | Standalone | Limited | Restricted titles or chapters |
| [`th/readtoon`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/th/readtoon) | ReadToon | Standalone | Check | Manual browser or cookie prompt |

### tr (17)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`tr/averisfansub`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/tr/averisfansub) | Averis Fansub | madara | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`tr/juratempest`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/tr/juratempest) | JuraTempest | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`tr/mangaportali`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/tr/mangaportali) | Manga Portalı | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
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
| [`tr/araznovel`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/tr/araznovel) | ArazNovel | Standalone | WebView | Browser rendering or verification |
| [`tr/golgebahcesi`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/tr/golgebahcesi) | Gölge Bahçesi | Standalone | WebView | Turnstile verification |

### uk (1)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`uk/mangarama`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/uk/mangarama) | Mangarama | madara | Limited | Locked, paid or VIP content |

### vi (17)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`vi/fastscan`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/fastscan) | FastScan | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`vi/hentaivnx`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/hentaivnx) | HentaiVNx | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`vi/vietmanhwa`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/vietmanhwa) | VietManhwa | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`vi/ariverse`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/ariverse) | Ariverse | Standalone | Limited | Browser account state for extra access |
| [`vi/lavibitwindroom`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/lavibitwindroom) | LavibitWindroom | Standalone | Limited | Locked, paid or VIP content |
| [`vi/moetruyen`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/moetruyen) | MoeTruyen | bfang | Limited | Protected chapters may require login or unlock |
| [`vi/truyenqqvn`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/truyenqqvn) | TruyenQQ VN | Standalone | Limited | Restricted titles or chapters |
| [`vi/tuitruyen`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/tuitruyen) | TuiTruyen | bfang | Limited | Protected chapters may require login or unlock |
| [`vi/vitruyen`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/vitruyen) | ViTruyen | Standalone | Limited | Browser account state for extra access |
| [`vi/damconuong`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/damconuong) | DamCoNuong | Standalone | WebView | Browser rendering or verification |
| [`vi/dualeotruyen`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/dualeotruyen) | Dua Leo Truyen | Standalone | WebView | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`vi/goctruyentranhvui`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/goctruyentranhvui) | Goc Truyen Tranh Vui | Standalone | WebView | Browser rendering or verification |
| [`vi/hentaicube`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/hentaicube) | CBHentai | madara | WebView | Turnstile verification |
| [`vi/hv2tcomics`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/hv2tcomics) | Học Viện 2Ten | Standalone | WebView | Browser rendering or verification |
| [`vi/lxhentai`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/lxhentai) | LXManga | Standalone | WebView | Turnstile verification |
| [`vi/yurigarden`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/yurigarden) | YuriGarden | Standalone | Both | Reader needs browser account token |
| [`vi/yurineko`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/vi/yurineko) | YuriNeko | Standalone | Both | Reader needs browser account token |

### zh (25)

| Upstream path | Extension | Upstream theme | Status | Access constraint or latest recording result |
|---|---|---|---|---|
| [`zh/cmanhua`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/cmanhua) | CManhua | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`zh/iqiyi`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/iqiyi) | Iqiyi | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`zh/manwamanhua`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/manwamanhua) | Manwa Manhua | Standalone | Doable | Original replay failed on the 2026-12-14 recording at `b33ebd8c`: the replayed requests differ from the recording. |
| [`zh/mh160`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/mh160) | Manhua160 | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
| [`zh/mhkami`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/mhkami) | MHkami | Standalone | Doable | Original replay passes at `b33ebd8c` (recorded 2026-12-14). Rust port pending. |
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
| [`zh/bilimanga`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/bilimanga) | BiliManga | Standalone | WebView | Browser rendering or verification |
| [`zh/bookwalkertw`](https://github.com/keiyoushi/extensions-source/tree/b33ebd8cff0d5440163423af8fc7cec31258e18d/src/zh/bookwalkertw) | BookWalker Taiwan | Standalone | WebView | Browser rendering or verification |
