# Unported Upstream Extensions Audit

Scanned `D:\Documents\Github\extensions-source` (`main` @ `36b742c665`, 2026-12-08) against `sources/` in this repo, cross-referenced with [MAP.md](MAP.md), `keiyoushi/extensions` `index.pb`, and a plain HTTP probe of each unported `baseUrl`.

> [!NOTE]
> **How Cloudflare is detected vs dead/404 sites:** Cloudflare anti-bot challenges do **not** return `404`. They return `403` or `503` (occasionally `429`/`200`) with header `cf-mitigated: challenge` or Cloudflare challenge HTML (`Just a moment...`, `/cdn-cgi/challenge-platform`, `cf-turnstile`, `_cf_chl_opt`). Those are marked `CF-Challenge` (candidates for FlareSolverr per ADR-020). Plain `CF-403-WAF` (403 with `server: cloudflare` and no challenge), `HTTP 404/410/5xx`, `CF-Origin-Down (520–530)`, and `DNS-Fail`/`Timeout` indicate geo-blocks or down/dead sites that FlareSolverr will not fix.

## Summary

| Category | Count |
|---|---:|
| Total upstream (`keiyoushi/extensions-source` `main`) | 1726 |
| Ported in `sources/` | 1276 |
| Total unported | 460 |
| **Portable now (directly reachable, no WebView/CF)** | **94** |
| **Portable with FlareSolverr (`CF-Challenge`, no WebView)** | **113** |
| Unsupported: WebView / Turnstile / localStorage-WebView | 159 |
| Unsupported: Dead / Unreachable / HTTP Error / WAF / FlareSolverr-failed | 38 |
| Blocked in MAP.md (replay-fail) or missing jar in `index.pb` | 56 |

---

## 1. Portable / Should Be Able To Do (207 total)

### 1A. Directly Reachable Now (94)

No WebView/Turnstile, plain HTTP probe returned reachable (`200 OK` or dynamic URL), official jar present in `index.pb`, and not marked replay-failing in `MAP.md`. Caveats (`quickjs`, `image-processing`, `login/auth`, `prefs`) are tagged in `notes`.

### 1A — Theme sites on already-ported engines (2)

| id | name | theme / type | Kotlin LOC | HTTP probe | jar in index.pb | notes |
|---|---|---|---:|---|---|---|
| `ja/rawfree` | Rawfree | zing (ported) | 141 | `OK (200)` | yes | clean |
| `ja/rawlazy` | RawLazy | zing (ported) | 200 | `OK (200)` | yes | clean |

### 1A — Unported theme engines (1 engines, 7 sites)

| id | name | theme / type | Kotlin LOC | HTTP probe | jar in index.pb | notes |
|---|---|---|---:|---|---|---|
| `all/hniscantrad` | HNI-Scantrad | pizzareader (unported, 163 LOC) | 7 | `OK (200)` | yes | clean |
| `fr/mangacorporation` | Manga-Corporation | pizzareader (unported, 163 LOC) | 7 | `OK (200)` | yes | clean |
| `it/gto` | GTO The Great Site | pizzareader (unported, 163 LOC) | 7 | `OK (200)` | yes | clean |
| `it/lupiteam` | LupiTeam | pizzareader (unported, 163 LOC) | 7 | `OK (200)` | yes | clean |
| `it/phoenixscans` | Phoenix Scans | pizzareader (unported, 163 LOC) | 7 | `OK (200)` | yes | clean |
| `it/tuttoanimemanga` | TuttoAnimeManga | pizzareader (unported, 163 LOC) | 7 | `OK (200)` | yes | clean |
| `fr/fmteam` | FMTEAM | pizzareader (unported, 163 LOC) | 10 | `OK (200)` | yes | clean |

### 1A — Standalone (85)

| id | name | theme / type | Kotlin LOC | HTTP probe | jar in index.pb | notes |
|---|---|---|---:|---|---|---|
| `ja/ohtawebcomic` | Ohta Web Comic | standalone | 121 | `OK (200)` | yes | clean |
| `en/mangabolt` | MangaBolt | standalone | 129 | `OK (200)` | yes | clean |
| `es/fokascans` | FokaScans | standalone | 138 | `OK (200)` | yes | clean |
| `all/hennojin` | Hennojin | standalone | 140 | `OK (200)` | yes | clean |
| `it/hentaiarchive` | HentaiArchive | standalone | 140 | `OK (200)` | yes | clean |
| `pt/brasilhentai` | Brasil Hentai | standalone | 140 | `OK (200)` | yes | clean |
| `ja/mangaupjapan` | Manga UP! (Japan) | standalone | 168 | `OK (200)` | yes | clean |
| `en/buttsmithy` | buttsmithy | standalone | 169 | `OK (200)` | yes | clean |
| `en/manhwaz` | ManhwaZ | standalone | 170 | `OK (200)` | yes | clean |
| `ko/ddtoon` | DDToon | standalone | 173 | `OK (200)` | yes | clean |
| `pt/plumacomics` | Pluma Comics | standalone | 186 | `OK (200)` | yes | clean |
| `ja/piecomics` | PIE COMICS | standalone | 198 | `OK (200)` | yes | clean |
| `all/mangasincensura` | Mangas Sin Censura | standalone | 201 | `OK (200)` | yes | quickjs |
| `ja/yomonga` | Yomonga | standalone | 204 | `OK (200)` | yes | clean |
| `ar/duskoryvile` | Duskoryvile | standalone | 210 | `OK (200)` | yes | login/auth, prefs |
| `th/bullymanga` | Bully Manga | standalone | 210 | `OK (200)` | yes | clean |
| `en/hentaifull` | HentaiFull | standalone | 211 | `OK (200)` | yes | clean |
| `es/mhscans` | MHScans | standalone | 213 | `OK (200)` | yes | login/auth |
| `all/inkrush` | INKRUSH | standalone | 216 | `OK (200)` | yes | clean |
| `es/mantrazscan` | Mantraz Scan | standalone | 217 | `OK (200)` | yes | clean |
| `zh/iqiyi` | Iqiyi | standalone | 221 | `OK (200)` | yes | clean |
| `ko/pandatoons` | PandaToons | standalone | 224 | `OK (200)` | yes | clean |
| `ko/toonkor` | Toonkor | standalone | 227 | `No-URL` | yes | clean |
| `all/cosplaytele` | CosplayTele | standalone | 231 | `OK (200)` | yes | clean |
| `all/doudoudoujin` | DouDouDoujin | standalone | 231 | `OK (200)` | yes | clean |
| `es/mangavault` | MangaVault | standalone | 233 | `OK (200)` | yes | clean |
| `all/dragonballmultiverse` | Dragon Ball Multiverse | standalone | 235 | `No-URL` | yes | image-processing |
| `es/aquellosquetraducen` | Aquellos Que Traducen Scan | standalone | 239 | `OK (200)` | yes | login/auth |
| `all/mangatoon` | MangaToon (Limited) | standalone | 241 | `OK (200)` | yes | clean |
| `en/manhwalike` | Manhwalike | standalone | 248 | `OK (200)` | yes | clean |
| `en/kemonocafe` | Kemono Café | standalone | 250 | `OK (200)` | yes | clean |
| `en/luminaretranslations` | Luminare Translations | standalone | 254 | `OK (200)` | yes | clean |
| `all/achymanga` | AchyManga | standalone | 262 | `OK (200)` | yes | image-processing |
| `en/oppaistream` | Oppai Stream | standalone | 266 | `OK (200)` | yes | clean |
| `tr/piescans` | Piescans | standalone | 270 | `OK (200)` | yes | clean |
| `es/lmtoonline` | Lmtos | standalone | 273 | `OK (200)` | yes | clean |
| `es/submanhwa` | Submanhwa | standalone | 275 | `OK (200)` | yes | clean |
| `zh/mh160` | Manhua160 | standalone | 275 | `OK (200)` | yes | clean |
| `ja/gaugaumonsterplus` | Gaugau Monster Plus | standalone | 278 | `OK (200)` | yes | clean |
| `pt/mangeek` | ManGeek | standalone | 278 | `OK (200)` | yes | clean |
| `ko/wolfdotcom` | Wolf.com | standalone | 283 | `OK (200)` | yes | clean |
| `fr/manganova` | MangaNova | standalone | 289 | `OK (200)` | yes | clean |
| `all/honeytoon` | Honeytoon | standalone | 291 | `OK (200)` | yes | image-processing, prefs |
| `pt/astratoons` | Astratoons | standalone | 292 | `OK (200)` | yes | clean |
| `ko/cookmana` | Cookmana | standalone | 299 | `OK (200)` | yes | clean |
| `es/lectorjpg` | LectorJPG | standalone | 306 | `OK (200)` | yes | clean |
| `ja/klto9` | Klto9 | standalone | 307 | `OK (200)` | yes | clean |
| `vi/lavibitwindroom` | LavibitWindroom | standalone | 318 | `OK (200)` | yes | login/auth |
| `es/mangako` | MangaKo | standalone | 322 | `OK (200)` | yes | clean |
| `en/pornhwadbreader` | PornhwaDB Reader | standalone | 329 | `OK (200)` | yes | clean |
| `id/cgbum` | CGBUM | standalone | 334 | `OK (200)` | yes | clean |
| `ko/marumaru` | Marumaru | standalone | 337 | `OK (200)` | yes | clean |
| `es/jeazscans` | Jeaz Scans | standalone | 339 | `OK (200)` | yes | clean |
| `en/toonz` | Toonz/Toonx | standalone | 341 | `OK (200)` | yes | clean |
| `pt/yomumangas` | Yomu Mangás | standalone | 342 | `OK (200)` | yes | clean |
| `en/kodansha` | Kodansha | standalone | 343 | `OK (200)` | yes | prefs |
| `es/tenkaiscan` | Falco Scan | standalone | 344 | `OK (200)` | yes | image-processing |
| `zh/tongli` | Tongli | standalone | 345 | `OK (200)` | yes | login/auth, prefs |
| `en/mehgazone` | Mehgazone | standalone | 364 | `OK (200)` | yes | login/auth, prefs |
| `id/komikucom` | Komiku.com | standalone | 366 | `OK (200)` | yes | clean |
| `all/akuma` | Akuma | standalone | 398 | `OK (200)` | yes | login/auth, prefs |
| `vi/hangtruyenonline` | HangTruyenOnline | standalone | 411 | `OK (200)` | yes | clean |
| `all/globalcomix` | GlobalComix | standalone | 415 | `OK (200)` | yes | prefs |
| `ja/musicbookjp` | Music Book Japan | standalone | 422 | `OK (200)` | yes | image-processing, prefs |
| `en/tapastic` | Tapas | standalone | 432 | `OK (200)` | yes | login/auth, prefs |
| `all/yaoime` | Yaoi.me | standalone | 436 | `OK (200)` | yes | prefs |
| `all/mangamillion` | Manga Million | standalone | 443 | `OK (200)` | yes | clean |
| `tr/seitoon` | Seitoon | standalone | 450 | `OK (200)` | yes | clean |
| `en/hiveworks` | Hiveworks Comics | standalone | 460 | `OK (200)` | yes | clean |
| `all/stashapp` | StashApp | standalone | 465 | `OK (200)` | yes | prefs |
| `id/holotoon` | Holotoon | standalone | 465 | `OK (200)` | yes | clean |
| `all/pornpics` | PornPics | standalone | 466 | `OK (200)` | yes | prefs |
| `id/mikoroku` | MikoRoku | standalone | 481 | `OK (200)` | yes | login/auth |
| `all/swarm` | Swarm | standalone | 523 | `OK (200)` | yes | prefs |
| `en/infinityscans` | InfinityScans | standalone | 540 | `OK (200)` | yes | clean |
| `en/mangalix` | MangaLix | standalone | 595 | `OK (200)` | yes | clean |
| `zh/picacomic` | Picacomic | standalone | 617 | `OK (200)` | yes | login/auth, prefs |
| `zh/manhuaren` | Manhuaren | standalone | 682 | `OK (200)` | yes | prefs |
| `all/comicomoe` | Comico.moe | standalone | 687 | `OK (200)` | yes | image-processing, prefs |
| `all/comicklive` | Comick (Unoriginal) | standalone | 705 | `OK (200)` | yes | prefs |
| `es/nexusscanlation` | NexusScanlation | standalone | 729 | `OK (200)` | yes | image-processing |
| `ja/sokuyomi` | Sokuyomi | standalone | 762 | `HTTP 405` | yes | image-processing, login/auth, prefs |
| `zh/jinmantiantang` | Jinman Tiantang | standalone | 886 | `No-URL` | yes | image-processing, login/auth, prefs |
| `all/networkshare` | Network Share | standalone | 976 | `No-URL` | yes | login/auth, prefs |
| `en/dynasty` | Dynasty Scans | standalone | 1014 | `OK (200)` | yes | prefs |

### 1B. Cloudflare-Challenged — FlareSolverr Candidates (113)

No WebView/Turnstile in Kotlin code, but plain HTTP probe hit `CF-Challenge` (`cf-mitigated: challenge` / challenge page) or listed as Cloudflare-blocked in `MAP.md`. These are candidates for recording/browsing with FlareSolverr (ADR-020).

### 1B — Theme sites on already-ported engines (22)

| id | name | theme / type | Kotlin LOC | HTTP probe | jar in index.pb | notes |
|---|---|---|---:|---|---|---|
| `pt/portalyaoi` | Portal Yaoi | madara (ported) | 27 | `CF-Challenge (403)` | yes | login/auth; MAP.md: CF-blocked |
| `fr/mangahubfr` | MangaHub.fr | madara (ported) | 30 | `CF-Challenge (403)` | yes | login/auth; MAP.md: CF-blocked |
| `ar/anyonemanga` | Anyone Manga | madara (ported) | 36 | `OK (200)` | yes | login/auth; MAP.md: CF-blocked |
| `tr/averisfansub` | Averis Fansub | madara (ported) | 49 | `Net-Err ([SSL: TLSV1_ALERT_INTERNAL_ERROR] tlsv1 )` | yes | login/auth; MAP.md: CF-blocked |
| `es/manhwalatino` | Manhwa-Latino | madara (ported) | 50 | `CF-Challenge (403)` | yes | login/auth; MAP.md: CF-blocked |
| `all/manhwadashraw` | Manhwa-raw | madara (ported) | 55 | `CF-Challenge (403)` | yes | login/auth; MAP.md: CF-blocked |
| `en/setsuscans` | Setsu Scans | madara (ported) | 66 | `CF-Challenge (403)` | yes | login/auth; MAP.md: CF-blocked |
| `es/taurusfansub` | Taurus Fansub | madara (ported) | 73 | `CF-Challenge (403)` | yes | login/auth, prefs; MAP.md: CF-blocked |
| `es/barmanga` | BarManga | madara (ported) | 75 | `CF-Challenge (403)` | yes | login/auth; MAP.md: CF-blocked |
| `es/dragontranslationorg` | DragonTranslation.org | madara (ported) | 84 | `CF-Challenge (403)` | yes | login/auth; MAP.md: CF-blocked |
| `th/doodmanga` | Doodmanga | madara (ported) | 100 | `CF-Challenge (403)` | yes | image-processing, login/auth, quickjs; MAP.md: CF-blocked |
| `th/manhwabreakup` | ManhwaBreakup | madara (ported) | 105 | `CF-Challenge (403)` | yes | image-processing, login/auth; MAP.md: CF-blocked |
| `th/manhuabug` | ManhuaBug | madara (ported) | 110 | `CF-Challenge (403)` | yes | image-processing, login/auth; MAP.md: CF-blocked |
| `th/manhuathai` | ManhuaThai | madara (ported) | 111 | `DNS-Fail` | yes | image-processing, login/auth; MAP.md: CF-blocked |
| `fr/toonfr` | Toon FR | madara (ported) | 138 | `CF-Challenge (403)` | yes | login/auth; MAP.md: CF-blocked |
| `es/mangasnosekai` | Mangas No Sekai | madara (ported) | 139 | `CF-Challenge (403)` | yes | login/auth; MAP.md: replay-fail |
| `pt/hentaitecanet` | Hentai Teca.net | madara (ported) | 177 | `CF-Challenge (403)` | yes | login/auth, prefs; MAP.md: CF-blocked |
| `pt/littletyrant` | Little Tyrant | madara (ported) | 219 | `CF-Challenge (403)` | yes | image-processing, login/auth; MAP.md: CF-blocked |
| `id/Luvyaa` | Luvyaa | mangathemesia (ported) | 104 | `CF-Challenge (403)` | no | prefs; no jar in index.pb |
| `ar/hijala` | Hijala | mangathemesia (ported) | 118 | `CF-Challenge (403)` | yes | image-processing, prefs; MAP.md: CF-blocked |
| `th/mangakimi` | MangaKimi | mangathemesia (ported) | 138 | `CF-Challenge (403)` | yes | image-processing, prefs; MAP.md: CF-blocked |
| `es/mangasin` | Mangas.in | mmrcms (ported) | 191 | `CF-Challenge (403)` | yes | clean |

### 1B — Unported theme engines (8 engines, 20 sites)

| id | name | theme / type | Kotlin LOC | HTTP probe | jar in index.pb | notes |
|---|---|---|---:|---|---|---|
| `vi/nettruyenx` | NetTruyenX (unoriginal) | wpcomics (unported, 413 LOC) | 12 | `CF-Challenge (403)` | yes | MAP.md: replay-fail |
| `vi/nhattruyen` | NhatTruyen | wpcomics (unported, 413 LOC) | 16 | `CF-Challenge (403)` | yes | MAP.md: replay-fail |
| `vi/nettruyenco` | NetTruyenCO (unoriginal) | wpcomics (unported, 413 LOC) | 29 | `CF-Challenge (403)` | yes | MAP.md: replay-fail |
| `vi/nettruyenviet` | NetTruyenViet (unoriginal) | wpcomics (unported, 413 LOC) | 118 | `CF-Challenge (403)` | yes | MAP.md: replay-fail |
| `vi/doctruyen3q` | DocTruyen3Q | wpcomics (unported, 413 LOC) | 136 | `CF-Challenge (403)` | yes | prefs; MAP.md: replay-fail |
| `vi/toptruyen` | Top Truyen | wpcomics (unported, 413 LOC) | 194 | `CF-Challenge (403)` | yes | prefs; MAP.md: replay-fail |
| `pt/leitordemangas` | Leitor de Mangas | aurora (unported, 330 LOC) | 7 | `CF-Challenge (403)` | yes | MAP.md: replay-fail |
| `pt/manganyx` | Manga NXY | aurora (unported, 330 LOC) | 7 | `CF-Challenge (403)` | yes | MAP.md: replay-fail |
| `pt/mangasbrasuka` | Mangas Brasuka | aurora (unported, 330 LOC) | 7 | `CF-Challenge (403)` | yes | MAP.md: replay-fail |
| `pt/mugiwarasoficial` | Mugiwaras Oficial | aurora (unported, 330 LOC) | 7 | `CF-Challenge (403)` | yes | MAP.md: replay-fail |
| `id/komikzoid` | Komikzoid | colorlibanime (unported, 143 LOC) | 7 | `CF-Challenge (403)` | yes | MAP.md: replay-fail |
| `id/sektekomik` | Sekte Komik | colorlibanime (unported, 143 LOC) | 7 | `CF-Challenge (403)` | yes | MAP.md: replay-fail |
| `all/nhentaicom` | nHentai.com (unoriginal) | hentaihand (unported, 501 LOC) | 33 | `CF-Challenge (403)` | yes | login/auth, prefs; MAP.md: replay-fail |
| `all/hentaihand` | HentaiHand | hentaihand (unported, 501 LOC) | 48 | `CF-Challenge (403)` | yes | login/auth, prefs; MAP.md: replay-fail |
| `all/manhuarm` | Manhuarm | manhuarm (unported, 1437 LOC) | 7 | `CF-Challenge (403)` | yes | image-processing, prefs; MAP.md: replay-fail |
| `en/mangamtl` | Manga MTL | manhuarm (unported, 1437 LOC) | 102 | `CF-Challenge (403)` | yes | image-processing, prefs; MAP.md: replay-fail |
| `it/ddtteam` | DDT Team | pizzareader (unported, 163 LOC) | 24 | `CF-Challenge (403)` | yes | clean |
| `it/hastateam` | Hasta Team | pizzareader (unported, 163 LOC) | 24 | `CF-Challenge (403)` | yes | clean |
| `vi/moetruyen` | MoeTruyen | bfang (unported, 1330 LOC) | 7 | `CF-Challenge (403)` | yes | MAP.md: replay-fail |
| `fr/lelscanvf` | Lelscan-VF | fuzzydoodle (unported, 356 LOC) | 10 | `CF-Challenge (403)` | yes | MAP.md: replay-fail |

### 1B — Standalone (71)

| id | name | theme / type | Kotlin LOC | HTTP probe | jar in index.pb | notes |
|---|---|---|---:|---|---|---|
| `en/visionhaze` | Vision Haze | standalone | 82 | `CF-Challenge (403)` | yes | clean |
| `en/digitalcomicmuseum` | Digital Comic Museum | standalone | 119 | `CF-Challenge (403)` | yes | clean |
| `pt/muitohentai` | Muito Hentai | standalone | 132 | `CF-Challenge (403)` | yes | clean |
| `ja/miuraw` | RawNaver | standalone | 141 | `CF-Challenge (403)` | no | no jar in index.pb |
| `es/tmohentaiunoriginal` | TMOHentai (unoriginal) | standalone | 154 | `CF-Challenge (403)` | yes | clean |
| `en/bakaloli` | Bakaloli | standalone | 159 | `CF-Challenge (403)` | yes | clean |
| `fr/yureiscan` | Yurei Scan | standalone | 162 | `CF-Challenge (403)` | yes | clean |
| `en/babesrater` | Babes Rater | standalone | 171 | `CF-Challenge (403)` | yes | clean |
| `fr/bigsolo` | BigSolo | standalone | 201 | `CF-Challenge (403)` | yes | clean |
| `en/heytoon` | ToonHey | standalone | 210 | `CF-Challenge (403)` | yes | clean |
| `ar/arabshentai` | Arabs Hentai | standalone | 216 | `CF-Challenge (403)` | yes | clean |
| `zh/cmanhua` | CManhua | standalone | 217 | `CF-Challenge (200)` | no | no jar in index.pb |
| `vi/thegioitruyen` | TheGioiTruyen | standalone | 226 | `CF-Challenge (403)` | yes | clean |
| `en/xomanga` | XoManga | standalone | 229 | `CF-Challenge (403)` | yes | prefs |
| `en/zipcomic` | ZipComic | standalone | 233 | `CF-Challenge (403)` | yes | clean |
| `ja/hachiraw` | Hachiraw | standalone | 243 | `CF-Challenge (403)` | yes | clean |
| `ja/kumaraw` | Kumaraw | standalone | 246 | `CF-Challenge (403)` | yes | clean |
| `es/lectortmoonlineunoriginal` | LectorTmo.online (unoriginal) | standalone | 254 | `CF-Challenge (403)` | yes | clean |
| `th/nekohentai` | Neko Hentai | standalone | 260 | `CF-Challenge (403)` | yes | clean |
| `en/teamshadowi` | Team Shadowi | standalone | 265 | `CF-Challenge (403)` | yes | clean |
| `es/plottwistnofansub` | Plot Twist No Fansub | standalone | 265 | `CF-Challenge (403)` | yes | clean |
| `all/doujiva` | Doujiva | standalone | 270 | `CF-Challenge (403)` | yes | clean |
| `es/orckumangas` | OrckuMangas | standalone | 271 | `CF-Challenge (403)` | yes | clean |
| `pt/mangaflix` | Manga Flix | standalone | 275 | `CF-Challenge (403)` | yes | clean |
| `fr/mangamoins` | MangaMoins | standalone | 280 | `CF-Challenge (403)` | yes | clean |
| `all/hotcomics` | HotComics | standalone | 281 | `CF-Challenge (403)` | no | login/auth, prefs; no jar in index.pb |
| `tr/mangitto` | Mangitto | standalone | 281 | `CF-Challenge (403)` | yes | clean |
| `vi/mimihentai` | MiMiHentai | standalone | 284 | `CF-Challenge (403)` | yes | clean |
| `all/danbooru` | Danbooru | standalone | 292 | `CF-Challenge (403)` | yes | prefs |
| `tr/mangawt` | MangaWT | standalone | 293 | `CF-Challenge (403)` | yes | clean |
| `th/whytoon` | WhyToon | standalone | 298 | `CF-Challenge (403)` | yes | clean |
| `pt/lycantoons` | Lycan Toons | standalone | 299 | `CF-Challenge (403)` | yes | clean |
| `vi/truyenqq` | TruyenQQ | standalone | 300 | `CF-Challenge (403)` | yes | clean |
| `fr/aniverse` | Aniverse | standalone | 301 | `CF-Challenge (403)` | yes | clean |
| `vi/fastscan` | FastScan | standalone | 307 | `CF-Challenge (403)` | yes | clean |
| `vi/truyenggvn` | TruyenGGVN | standalone | 308 | `CF-Challenge (403)` | yes | clean |
| `es/mangamx` | MangaOni | standalone | 310 | `CF-Challenge (403)` | yes | prefs |
| `ja/spoilerplus` | SpoilerPlus | standalone | 310 | `CF-Challenge (403)` | yes | image-processing |
| `fr/blossomscans` | Blossom Scans | standalone | 311 | `CF-Challenge (403)` | yes | prefs |
| `vi/hentaivnx` | HentaiVNx | standalone | 311 | `CF-Challenge (403)` | yes | clean |
| `fr/animesama` | AnimeSama | standalone | 312 | `CF-Challenge (403)` | yes | clean |
| `ar/stellarsaber` | StellarSaber | standalone | 321 | `CF-Challenge (403)` | yes | clean |
| `all/myreadingmanga` | MyReadingManga | standalone | 326 | `CF-Challenge (403)` | yes | clean |
| `all/xasiatalbums` | Xasiat Albums | standalone | 326 | `CF-Challenge (403)` | yes | clean |
| `tr/okutoon` | OkuToon | standalone | 334 | `CF-Challenge (403)` | yes | clean |
| `vi/mimi` | MiMi | standalone | 334 | `CF-Challenge (403)` | yes | clean |
| `fr/banchanscan` | Banchan Scan | standalone | 344 | `CF-Challenge (403)` | yes | clean |
| `ar/mangadar` | MangaDar | standalone | 353 | `CF-Challenge (403)` | yes | clean |
| `es/manhwaonline` | ManhwaOnline | standalone | 358 | `CF-Challenge (403)` | yes | clean |
| `tr/juratempest` | JuraTempest | standalone | 358 | `CF-Challenge (200)` | yes | clean |
| `fr/solarisscans` | Solaris Scans | standalone | 359 | `CF-Challenge (403)` | yes | prefs |
| `pt/saikaiscan` | Saikai Scan | standalone | 365 | `CF-Challenge (403)` | yes | clean |
| `es/ichijou` | Ichijou Translations | standalone | 366 | `CF-Challenge (200)` | yes | clean |
| `th/readrealm` | ReadRealm | standalone | 371 | `CF-Challenge (403)` | yes | prefs |
| `pt/mangastop` | Manga Stop | standalone | 375 | `CF-Challenge (403)` | yes | clean |
| `tr/mangaportali` | Manga Portalı | standalone | 375 | `CF-Challenge (403)` | yes | clean |
| `fr/scanhentaimenu` | X-Manga | standalone | 376 | `CF-Challenge (403)` | yes | clean |
| `en/hentairead` | HentaiRead | standalone | 384 | `CF-Challenge (403)` | yes | prefs |
| `fr/hentaizonebeta` | HentaiZone (Beta) | standalone | 385 | `CF-Challenge (403)` | yes | clean |
| `tr/hattoriscans` | Hattori Scans | standalone | 388 | `CF-Challenge (403)` | yes | clean |
| `fr/astralmanga` | Astral-Manga | standalone | 400 | `CF-Challenge (403)` | yes | clean |
| `pt/remangas` | NoxManga | standalone | 460 | `CF-Challenge (403)` | yes | clean |
| `ja/mangaruu` | Mangaruu | standalone | 551 | `CF-Challenge (403)` | yes | image-processing, prefs |
| `all/onisaga` | OniSaga | standalone | 618 | `CF-Challenge (403)` | yes | clean |
| `pt/spectralscan` | Nexus Toons | standalone | 634 | `CF-Challenge (403)` | yes | prefs |
| `es/mangacrab` | Manga Crab | standalone | 682 | `CF-Challenge (403)` | yes | clean |
| `ja/soraraw` | SoraRaw | standalone | 715 | `CF-Challenge (403)` | yes | image-processing, prefs |
| `en/atsumaru` | Atsumaru | standalone | 745 | `CF-Challenge (403)` | yes | prefs |
| `es/lectorxd` | LectorXD | standalone | 813 | `CF-Challenge (403)` | yes | clean |
| `all/kagane` | Kagane | standalone | 1605 | `CF-Challenge (403)` | yes | prefs |
| `en/manhwaread` | ManhwaRead | standalone | 5088 | `CF-Challenge (403)` | yes | clean |

---

## 2. Unsupported / Blocked (253 total)

### 2A. WebView / Turnstile / localStorage-WebView (159)

Requires Android WebView, `runWebView`, `getLocalStorage`, or `getTurnstileToken` (not available in headless WASM; deferred per ADR-011).

| id | name | theme / type | Kotlin LOC | HTTP probe | jar in index.pb | notes |
|---|---|---|---:|---|---|---|
| `es/aedex` | Aedex | catharsis (ported) | 650 | `OK (200)` | no | uses webview; image-processing, login/auth; MAP.md: replay-fail; no jar in index.pb |
| `ja/championcross` | Champion Cross | comiciviewer (ported) | 7 | `HTTP 403` | no | uses webview; image-processing, login/auth, prefs; no jar in index.pb |
| `ja/gcomi` | G-Comi | comiciviewer (ported) | 7 | `HTTP 403` | no | uses webview; image-processing, login/auth, prefs; no jar in index.pb |
| `fr/crunchyscanunoriginal` | CrunchyScan (unoriginal) | crunchyscanst (unported, 351 LOC) | 7 | `CF-Challenge (403)` | no | uses turnstile; MAP.md: replay-fail; no jar in index.pb |
| `fr/japscanst` | Japscan (unoriginal) | crunchyscanst (unported, 351 LOC) | 7 | `CF-Challenge (403)` | yes | uses turnstile; MAP.md: replay-fail |
| `fr/kanakonohast` | Kana Konoha (unoriginal) | crunchyscanst (unported, 351 LOC) | 7 | `CF-Challenge (403)` | yes | uses turnstile; MAP.md: replay-fail |
| `fr/mangadraftst` | Mangadraft (unoriginal) | crunchyscanst (unported, 351 LOC) | 7 | `CF-Challenge (403)` | yes | uses turnstile; MAP.md: replay-fail |
| `fr/mangasoriginesst` | Mangas Origines (unoriginal) | crunchyscanst (unported, 351 LOC) | 7 | `CF-Challenge (403)` | yes | uses turnstile; MAP.md: replay-fail |
| `fr/sushiscanst` | Sushiscan (unoriginal) | crunchyscanst (unported, 351 LOC) | 7 | `CF-Challenge (403)` | yes | uses turnstile; MAP.md: replay-fail |
| `fr/universotakust` | Univers Otaku (unoriginal) | crunchyscanst (unported, 351 LOC) | 7 | `CF-Challenge (403)` | yes | uses turnstile; MAP.md: replay-fail |
| `tr/ailurascans` | Ailura Scans | duckscans (unported, 527 LOC) | 7 | `CF-Challenge (403)` | yes | uses webview; image-processing; MAP.md: replay-fail |
| `tr/duckscans` | Duck Scans | duckscans (unported, 527 LOC) | 7 | `OK (200)` | yes | uses webview; image-processing; MAP.md: replay-fail |
| `tr/oblivionscans` | Oblivion Scans | duckscans (unported, 527 LOC) | 7 | `OK (200)` | yes | uses webview; image-processing; MAP.md: replay-fail |
| `ru/allhentai` | AllHentai | grouple (unported, 847 LOC) | 175 | `OK (200)` | yes | uses webview; login/auth, prefs; MAP.md: replay-fail |
| `ru/mintmanga` | MintManga | grouple (unported, 847 LOC) | 9 | `HTTP 404` | yes | uses webview; login/auth, prefs; MAP.md: replay-fail |
| `ru/readmanga` | ReadManga | grouple (unported, 847 LOC) | 9 | `OK (200)` | yes | uses webview; login/auth, prefs; MAP.md: replay-fail |
| `ru/seimanga` | SeiManga | grouple (unported, 847 LOC) | 9 | `OK (200)` | yes | uses webview; login/auth, prefs; MAP.md: replay-fail |
| `ru/selfmanga` | SelfManga | grouple (unported, 847 LOC) | 9 | `OK (200)` | yes | uses webview; login/auth, prefs; MAP.md: replay-fail |
| `ru/usagi` | Usagi | grouple (unported, 847 LOC) | 9 | `HTTP 404` | yes | uses webview; login/auth, prefs; MAP.md: replay-fail |
| `en/coffeemangaunoriginal` | Coffee Manga (Unoriginal) | imperiomanhwa (unported, 523 LOC) | 7 | `OK (200)` | yes | uses turnstile, webview; prefs; MAP.md: replay-fail |
| `es/emperorscan` | Emperor Scan | imperiomanhwa (unported, 523 LOC) | 9 | `CF-Challenge (403)` | yes | uses turnstile, webview; prefs; MAP.md: replay-fail |
| `en/genztoons` | Genz Toons | keyoapp (ported) | 7 | `OK (200)` | no | uses webview; prefs, quickjs; no jar in index.pb |
| `ru/hentailib` | HentaiLib | libgroup (unported, 972 LOC) | 21 | `OK (200)` | yes | uses localstorage-webview, webview; prefs |
| `ru/mangalib` | MangaLib | libgroup (unported, 972 LOC) | 10 | `HTTP 403` | yes | uses localstorage-webview, webview; prefs |
| `ru/slashlib` | SlashLib | libgroup (unported, 972 LOC) | 10 | `OK (200)` | no | uses localstorage-webview, webview; prefs; no jar in index.pb |
| `en/rosesquadscans` | Rose Squad Scans | madara (ported) | 36 | `OK (200)` | yes | uses webview; login/auth; MAP.md: replay-fail |
| `pt/huntersscans` | Hunters Scans | madara (ported) | 42 | `CF-Challenge (403)` | yes | uses webview; login/auth; MAP.md: CF-blocked |
| `pt/pinkseaunicorn` | Pink Sea Unicorn | madara (ported) | 32 | `OK (200)` | yes | uses webview; login/auth; MAP.md: CF-blocked |
| `tr/milasub` | MilaSub | madara (ported) | 30 | `CF-Challenge (403)` | yes | uses webview; login/auth; MAP.md: CF-blocked |
| `tr/niverafansub` | Nivera Fansub | madara (ported) | 23 | `CF-Challenge (403)` | yes | uses webview; login/auth; MAP.md: CF-blocked |
| `tr/opiatoon` | Opiatoon | madara (ported) | 35 | `OK (200)` | yes | uses webview; login/auth; MAP.md: replay-fail |
| `vi/hentaicube` | CBHentai | madara (ported) | 229 | `CF-Challenge (403)` | yes | uses turnstile; login/auth; MAP.md: CF-blocked |
| `zh/bakamh` | Baka Manhua | madara (ported) | 172 | `CF-Challenge (403)` | yes | uses webview; login/auth; MAP.md: replay-fail |
| `en/rizzcomic` | Rizz Comic | mangathemesia (ported) | 285 | `OK (200)` | yes | uses webview; prefs; MAP.md: replay-fail |
| `zh/bikamanhua` | Bika Manhua (unoriginal) | mccms (unported, 576 LOC) | 141 | `DNS-Fail` | yes | uses webview; MAP.md: replay-fail |
| `zh/manhuamanga` | Manhua Manga | mccms (unported, 576 LOC) | 136 | `OK (200)` | yes | uses webview; MAP.md: replay-fail |
| `zh/manhuawu` | Manhuawu | mccms (unported, 576 LOC) | 7 | `OK (200)` | yes | uses webview; MAP.md: replay-fail |
| `zh/miaoqu` | Miaoqu Manhua | mccms (unported, 576 LOC) | 114 | `DNS-Fail` | yes | uses webview; MAP.md: replay-fail |
| `zh/qimanwu` | Qimanwu | mccms (unported, 576 LOC) | 172 | `DNS-Fail` | yes | uses webview; MAP.md: replay-fail |
| `zh/sixmh` | 6Manhua | mccms (unported, 576 LOC) | 49 | `DNS-Fail` | yes | uses webview; MAP.md: replay-fail |
| `zh/tibiucomics` | TIBIU Comics | mccms (unported, 576 LOC) | 124 | `OK (200)` | yes | uses webview; MAP.md: replay-fail |
| `fr/onlyyaoiscantrad` | Only Yaoi Scan Trad | oyst (unported, 309 LOC) | 7 | `CF-Challenge (403)` | yes | uses turnstile, webview; MAP.md: replay-fail |
| `fr/onlyyuriscantrad` | Only Yuri Scan Trad | oyst (unported, 309 LOC) | 7 | `CF-Challenge (403)` | yes | uses turnstile, webview; MAP.md: replay-fail |
| `fr/epsilonscan` | Epsilon Scan | pam (unported, 1316 LOC) | 186 | `CF-Challenge (403)` | yes | uses webview; image-processing, prefs; MAP.md: replay-fail |
| `fr/softepsilonscan` | Soft Epsilon Scan | pam (unported, 1316 LOC) | 180 | `CF-Challenge (403)` | yes | uses webview; image-processing, prefs; MAP.md: replay-fail |
| `vi/luottruyen` | LuotTruyen | wpcomics (unported, 413 LOC) | 135 | `OK (200)` | yes | uses webview; login/auth; MAP.md: replay-fail |
| `all/comikey` | Comikey | standalone | 598 | `OK (200)` | yes | uses webview; prefs |
| `all/cubari` | Cubari | standalone | 319 | `OK (200)` | yes | uses webview |
| `all/dlsite` | DLsite | standalone | 1052 | `OK (200)` | yes | uses webview; image-processing, login/auth |
| `all/hdoujin` | HDoujin | standalone | 601 | `OK (200)` | yes | uses localstorage-webview; prefs |
| `all/lanraragi` | LANraragi | standalone | 696 | `Conn-Refused` | yes | uses webview; login/auth, prefs |
| `all/lunaranime` | Lunar Manga | standalone | 837 | `OK (200)` | yes | uses webview; image-processing, login/auth, prefs |
| `all/luscious` | Luscious | standalone | 930 | `OK (200)` | yes | uses webview; prefs |
| `all/mangadotnet` | MangaDot | standalone | 1602 | `OK (200)` | no | uses webview; login/auth, prefs; no jar in index.pb |
| `all/mangaup` | Manga UP! | standalone | 451 | `OK (200)` | yes | uses localstorage-webview, webview; login/auth, prefs |
| `all/namicomi` | NamiComi | standalone | 952 | `OK (200)` | yes | uses localstorage-webview, webview; login/auth, prefs |
| `all/schalenetwork` | SchaleNetwork | standalone | 631 | `OK (200)` | no | uses localstorage-webview, turnstile, webview; prefs; no jar in index.pb |
| `all/tappytoon` | Tappytoon | standalone | 414 | `HTTP 404` | yes | uses webview; login/auth, prefs |
| `all/toonsutra` | Toonsutra | standalone | 559 | `OK (200)` | yes | uses localstorage-webview, webview; login/auth, prefs |
| `all/webcomics` | Webcomics | standalone | 434 | `OK (200)` | yes | uses localstorage-webview, webview; login/auth |
| `all/xcomic` | XCOMIC | standalone | 1921 | `OK (200)` | yes | uses webview; login/auth, prefs |
| `all/yabai` | Yabai | standalone | 489 | `CF-Challenge (403)` | yes | uses webview |
| `ar/dilar` | Dilar | standalone | 382 | `OK (200)` | yes | uses webview |
| `ar/mangatek` | MangaTek | standalone | 1303 | `CF-Challenge (403)` | yes | uses turnstile; image-processing, quickjs |
| `ar/procomic` | ProComic | standalone | 890 | `OK (200)` | yes | uses turnstile, webview; image-processing, login/auth, prefs |
| `en/allanime` | AllManga | standalone | 956 | `OK (200)` | yes | uses webview; prefs |
| `en/alphamanga` | Alpha Manga | standalone | 376 | `OK (202)` | yes | uses webview; image-processing, prefs |
| `en/batcave` | BatCave | standalone | 579 | `CF-Challenge (403)` | yes | uses webview |
| `en/bookwalker` | BookWalker | standalone | 555 | `OK (200)` | yes | uses webview; prefs |
| `en/doujinio` | Doujin.io - J18 | standalone | 434 | `OK (200)` | yes | uses webview; image-processing, login/auth |
| `en/dreammanga` | Dream-Manga | standalone | 300 | `HTTP 404` | yes | uses webview |
| `en/ebookrenta` | EbookRenta | standalone | 379 | `OK (200)` | yes | uses webview; image-processing, prefs |
| `en/inkr` | INKR | standalone | 1149 | `OK (200)` | yes | uses webview; login/auth, prefs |
| `en/kmanga` | K Manga | standalone | 635 | `OK (200)` | yes | uses localstorage-webview, webview; image-processing, prefs |
| `en/mangabay` | Manga-Bay | standalone | 502 | `CF-Challenge (403)` | yes | uses webview |
| `en/mangacloud` | MangaCloud | standalone | 531 | `CF-Challenge (200)` | yes | uses turnstile |
| `en/mangaplaza` | MangaPlaza | standalone | 252 | `OK (200)` | yes | uses webview; prefs |
| `en/omoi` | Omoi | standalone | 433 | `OK (200)` | no | uses webview; prefs; no jar in index.pb |
| `en/reimanga` | ReiManga | standalone | 733 | `OK (200)` | yes | uses turnstile; prefs |
| `en/spyfakku` | SpyFakku | standalone | 592 | `OK (200)` | yes | uses webview; prefs |
| `en/templescan` | Temple Scan | standalone | 443 | `OK (200)` | yes | uses webview; prefs |
| `en/theblank` | The Blank | standalone | 473 | `CF-Challenge (403)` | yes | uses webview; login/auth |
| `en/toptoon` | Toptoon | standalone | 412 | `OK (200)` | yes | uses localstorage-webview, webview; login/auth, prefs |
| `en/vizshonenjump` | VIZ | standalone | 360 | `OK (200)` | yes | uses webview; image-processing, login/auth, prefs |
| `en/webnovel` | WebNovel | standalone | 529 | `OK (200)` | yes | uses webview |
| `en/webtoonlib` | WebtoonLib | standalone | 597 | `OK (200)` | yes | uses turnstile, webview; image-processing, prefs |
| `en/xlecx` | XlecX | standalone | 197 | `OK (200)` | yes | uses webview |
| `es/capibaratraductor` | CapibaraTraductor | standalone | 554 | `CF-Challenge (403)` | yes | uses webview; login/auth |
| `es/catmanhwas` | Catoons | standalone | 509 | `OK (200)` | yes | uses webview |
| `es/codearc` | Code Arc Mangas | standalone | 719 | `OK (200)` | yes | uses turnstile |
| `es/ikigaimangas` | Ikigai Mangas | standalone | 503 | `DNS-Fail` | yes | uses webview |
| `es/komiwa` | Komiwa | standalone | 424 | `CF-Challenge (403)` | yes | uses webview |
| `es/kumanga` | Kumanga | standalone | 321 | `CF-Challenge (403)` | yes | uses webview |
| `es/onfmangas` | ONF MANGAS | standalone | 383 | `OK (200)` | yes | uses webview; prefs, quickjs |
| `es/ritto` | Ritto | standalone | 354 | `CF-Challenge (403)` | yes | uses webview |
| `es/yupmanga` | Yupmanga | standalone | 325 | `OK (200)` | yes | uses webview |
| `fr/japscan` | Japscan | standalone | 1265 | `OK (200)` | yes | uses webview; image-processing, prefs |
| `fr/ono` | Ono | standalone | 563 | `OK (202)` | yes | uses webview; login/auth, prefs |
| `fr/poseidonscans` | Poseidon Scans | standalone | 351 | `OK (200)` | yes | uses webview; prefs |
| `fr/scanmanga` | Scan-Manga | standalone | 391 | `HTTP 404` | yes | uses webview |
| `id/softkomik` | Softkomik | standalone | 779 | `OK (200)` | yes | uses webview; login/auth |
| `id/voratoon` | VoraToon | standalone | 443 | `OK (200)` | no | uses webview; no jar in index.pb |
| `id/westmanga` | West Manga | standalone | 431 | `OK (200)` | yes | uses localstorage-webview |
| `it/hentaizone` | Hentai Zone | standalone | 568 | `OK (200)` | yes | uses webview; login/auth |
| `ja/alphapolis` | Alphapolis | standalone | 465 | `OK (202)` | yes | uses webview; image-processing, prefs |
| `ja/amebamanga` | Ameba Manga | standalone | 703 | `OK (200)` | yes | uses webview; image-processing, prefs |
| `ja/booklive` | BookLive | standalone | 355 | `HTTP 403` | yes | uses webview; prefs |
| `ja/bookwalkerjp` | BookWalker Japan | standalone | 495 | `OK (200)` | yes | uses webview; login/auth, prefs |
| `ja/cmoa` | C'moA | standalone | 286 | `HTTP 503` | yes | uses webview; prefs |
| `ja/dmm` | DMM/FANZA | standalone | 316 | `OK (200)` | yes | uses webview; login/auth, prefs |
| `ja/ebookjapan` | eBookJapan | standalone | 796 | `OK (200)` | yes | uses webview; image-processing, prefs |
| `ja/firecross` | FireCross | standalone | 215 | `OK (202)` | yes | uses webview; prefs |
| `ja/fodfuji` | FOD | standalone | 471 | `HTTP 403` | yes | uses webview; image-processing, prefs |
| `ja/hakusensha` | Hakusensha e-net | standalone | 384 | `OK (200)` | yes | uses localstorage-webview, webview; prefs |
| `ja/honto` | Honto | standalone | 306 | `HTTP 403` | yes | uses webview; login/auth, prefs |
| `ja/linemanga` | Line Manga | standalone | 485 | `HTTP 412` | yes | uses webview; image-processing, prefs |
| `ja/magazinepocket` | Magazine Pocket | standalone | 611 | `OK (200)` | yes | uses webview; image-processing, prefs |
| `ja/mangarawbest` | Mangaraw.best | standalone | 196 | `OK (200)` | yes | uses webview |
| `ja/readerstore` | Reader Store | standalone | 1052 | `OK (200)` | yes | uses webview; image-processing, login/auth, prefs |
| `ja/yanmaga` | Weekly Young Magazine | standalone | 256 | `OK (200)` | yes | uses webview; prefs |
| `ja/zebrack` | Zebrack | standalone | 801 | `OK (200)` | yes | uses localstorage-webview, webview; prefs |
| `ko/lezhincomics` | Lezhin Comics | standalone | 655 | `OK (200)` | yes | uses webview; image-processing, login/auth, prefs |
| `ko/ridibooks` | RidiBooks | standalone | 519 | `OK (200)` | yes | uses webview |
| `ko/sbxh` | Newtoki (SBXH) | standalone | 395 | `CF-Challenge (403)` | yes | uses webview |
| `pt/argosscan` | Argos Scan | standalone | 230 | `OK (200)` | yes | uses webview; login/auth |
| `pt/blackoutcomics` | Blackout Comics | standalone | 246 | `CF-Challenge (403)` | yes | uses webview |
| `pt/funktoon` | Funktoon | standalone | 371 | `OK (200)` | yes | uses localstorage-webview, webview; login/auth |
| `pt/gibiverso` | Gibiverso | standalone | 479 | `OK (200)` | yes | uses webview; login/auth, prefs |
| `pt/kuromangas` | KuroMangas | standalone | 703 | `CF-Challenge (403)` | yes | uses webview; login/auth, prefs |
| `pt/mangadash` | MangaDash | standalone | 444 | `CF-Challenge (403)` | yes | uses turnstile, webview; image-processing, login/auth, prefs |
| `pt/mangalivre` | ToonLivre | standalone | 359 | `DNS-Fail` | yes | uses turnstile; prefs |
| `pt/randomscan` | Lura Toon | standalone | 521 | `CF-403-WAF` | yes | FlareSolverr tried: CloudflareBypassException; uses webview; image-processing, login/auth, prefs |
| `pt/rfdragonscan` | RF Dragon Scan | standalone | 339 | `OK (200)` | yes | uses webview; login/auth |
| `pt/xxxyaoi` | XXX Yaoi | standalone | 584 | `CF-Challenge (403)` | yes | uses webview |
| `ru/comx` | Com-X | standalone | 709 | `No-URL` | yes | uses webview; prefs |
| `ru/mangabuff` | MangaBuff | standalone | 579 | `HTTP 403` | yes | uses webview; image-processing, prefs |
| `th/readtoon` | ReadToon | standalone | 379 | `CF-Challenge (403)` | yes | uses webview |
| `tr/araznovel` | ArazNovel | standalone | 233 | `OK (200)` | yes | uses webview |
| `tr/golgebahcesi` | Gölge Bahçesi | standalone | 363 | `CF-Challenge (403)` | yes | uses webview |
| `tr/hattorimanga` | Hattori Manga | standalone | 284 | `CF-Challenge (403)` | yes | uses webview |
| `tr/mangadusleri` | Mangadusleri | standalone | 246 | `OK (200)` | yes | uses webview; login/auth |
| `tr/mangakutuphanem` | Manga Kütüphanem | standalone | 455 | `OK (200)` | yes | uses webview |
| `tr/mangatr` | Manga-TR | standalone | 744 | `CF-Challenge (403)` | yes | uses webview; image-processing |
| `vi/ariverse` | Ariverse | standalone | 541 | `OK (200)` | yes | uses localstorage-webview, webview; login/auth, prefs |
| `vi/damconuong` | DamCoNuong | standalone | 579 | `OK (200)` | yes | uses webview; login/auth |
| `vi/dualeotruyen` | Dua Leo Truyen | standalone | 307 | `OK (200)` | yes | uses webview |
| `vi/goctruyentranhvui` | Goc Truyen Tranh Vui | standalone | 446 | `CF-Challenge (403)` | yes | uses localstorage-webview, webview; login/auth, prefs |
| `vi/hv2tcomics` | Học Viện 2Ten | standalone | 458 | `OK (200)` | yes | uses localstorage-webview, webview; image-processing, login/auth |
| `vi/lxhentai` | LXManga | standalone | 682 | `OK (200)` | yes | uses turnstile |
| `vi/truyenqqvn` | TruyenQQ VN | standalone | 264 | `CF-Challenge (403)` | yes | uses webview |
| `vi/vitruyen` | ViTruyen | standalone | 384 | `OK (200)` | yes | uses localstorage-webview |
| `vi/yurigarden` | YuriGarden | standalone | 841 | `CF-Challenge (200)` | yes | uses webview; image-processing, login/auth, prefs |
| `vi/yurineko` | YuriNeko | standalone | 776 | `OK (200)` | yes | uses localstorage-webview, webview; login/auth |
| `zh/bilibilimanga` | BILIBILI MANGA | standalone | 887 | `OK (200)` | yes | uses webview; prefs |
| `zh/bilimanga` | BiliManga | standalone | 589 | `OK (200)` | yes | uses webview; image-processing, prefs |
| `zh/bookwalkertw` | BookWalker Taiwan | standalone | 517 | `OK (200)` | yes | uses webview; login/auth |
| `zh/creativecomic` | Creative Comic Collection | standalone | 280 | `OK (200)` | yes | uses localstorage-webview |
| `zh/noyacg` | NoyAcg | standalone | 445 | `HTTP 404` | yes | uses webview; login/auth, prefs |
| `zh/wnacg` | WNACG | standalone | 590 | `OK (200)` | yes | uses webview; login/auth, prefs |

### 2B. Dead / Unreachable / HTTP Error / WAF / FlareSolverr-Failed (38)

| id | name | theme / type | Kotlin LOC | HTTP probe | jar in index.pb | notes |
|---|---|---|---:|---|---|---|
| `pt/sssscanlator` | Yomu Comics | standalone | 290 | `CF-403-WAF` | yes | clean |
| `pt/blitztoons` | Blitz Toons | standalone | 219 | `CF-Challenge (403)` | yes | FlareSolverr tried: HTTP 500 |
| `id/komiknesia` | KomikNesia | standalone | 315 | `CF-Origin-Down (525)` | yes | clean |
| `all/bookorbit` | BookOrbit | standalone | 378 | `Conn-Refused` | yes | login/auth, prefs |
| `all/jellyfin` | Jellyfin | standalone | 896 | `Conn-Refused` | yes | login/auth, prefs |
| `all/komga` | Komga | standalone | 1036 | `Conn-Refused` | yes | login/auth, prefs |
| `all/mango` | Mango | standalone | 288 | `Conn-Refused` | yes | login/auth, prefs |
| `all/freeadultcomix` | Free Adult Comix | standalone | 150 | `DNS-Fail` | yes | clean |
| `all/novelcool` | NovelCool | standalone | 401 | `DNS-Fail` | yes | prefs |
| `ar/arabtoons` | Arab Toons | standalone | 356 | `DNS-Fail` | yes | clean |
| `en/gwtb` | Gone with the Blastwave | standalone | 56 | `DNS-Fail` | yes | clean |
| `id/pramramadhan` | Pramramadhan | standalone | 266 | `DNS-Fail` | yes | clean |
| `ko/blacktoon` | BlackToon | standalone | 399 | `DNS-Fail` | yes | clean |
| `ru/yagamiproject` | YagamiProject | standalone | 253 | `DNS-Fail` | yes | clean |
| `vi/metruyen18sbs` | MeTruyen18 | standalone | 292 | `DNS-Fail` | yes | clean |
| `zh/rumanhuaunoriginal` | Rumanhua (unoriginal) | standalone | 163 | `DNS-Fail` | yes | clean |
| `en/madokami` | Madokami | standalone | 659 | `HTTP 401` | yes | login/auth, prefs |
| `ja/comicgrast` | Comic Grast | standalone | 238 | `HTTP 403` | yes | image-processing |
| `ru/mangamen` | MangaMen | standalone | 428 | `HTTP 403` | yes | clean |
| `zh/mhkami` | MHkami | standalone | 220 | `HTTP 403` | yes | FlareSolverr tried: HTTP 403 |
| `ru/mangachan` | MangaChan | multichan (unported, 172 LOC) | 163 | `HTTP 502` | yes | MAP.md: replay-fail |
| `ru/yaoichan` | YaoiChan | multichan (unported, 172 LOC) | 169 | `HTTP 502` | yes | MAP.md: replay-fail |
| `de/mangatube` | Manga Tube | standalone | 451 | `HTTP 503` | yes | clean |
| `en/streamexunoriginal` | StreameX (unoriginal) | standalone | 223 | `HTTP 503` | yes | clean |
| `en/vyvymanga` | VyvyManga | standalone | 313 | `HTTP 503` | yes | clean |
| `all/mangaclub` | Manga Club | mangaverse (unported, 165 LOC) | 7 | `Timeout` | yes | MAP.md: replay-fail |
| `all/mangamulti` | Manga Multi | mangaverse (unported, 165 LOC) | 9 | `Timeout` | yes | MAP.md: replay-fail |
| `en/mangamob` | Comivex | standalone | 310 | `Timeout` | yes | prefs |
| `en/mangataro` | MangaTaro | mangataro (unported, 733 LOC) | 247 | `Timeout` | no | prefs; MAP.md: replay-fail; no jar in index.pb |
| `es/zonatmoorgunoriginal` | ZonaTMO.org (unoriginal) | standalone | 411 | `Timeout` | yes | clean |
| `fr/bluesolo` | Blue Solo | pizzareader (unported, 163 LOC) | 7 | `Timeout` | yes | clean |
| `id/omicaso` | Omicaso | standalone | 211 | `Timeout` | yes | clean |
| `ko/jjaptoon` | Jjaptoon | standalone | 183 | `Timeout` | yes | clean |
| `pt/leituramanga` | Leitura Manga | standalone | 397 | `Timeout` | yes | clean |
| `pt/mediocretoons` | Mediocre Toons | standalone | 456 | `Timeout` | yes | login/auth, prefs |
| `vi/vietmanhwa` | VietManhwa | standalone | 344 | `Timeout` | yes | clean |
| `zh/hanabimanga` | HanabiManga | standalone | 781 | `Timeout` | yes | image-processing, login/auth, prefs |
| `zh/manwamanhua` | Manwa Manhua | standalone | 423 | `Timeout` | yes | prefs |

### 2C. Blocked in MAP.md (Original Fails Replay) or Missing Official Jar (56)

| id | name | theme / type | Kotlin LOC | HTTP probe | jar in index.pb | notes |
|---|---|---|---:|---|---|---|
| `id/kaguya` | Kaguya | aesir (ported) | 12 | `OK (200)` | no | image-processing; MAP.md: replay-fail; no jar in index.pb |
| `vi/tuitruyen` | TuiTruyen | bfang (unported, 1330 LOC) | 7 | `OK (200)` | yes | MAP.md: replay-fail |
| `ja/nihonkuni` | NihonKuni | fmreader (ported) | 116 | `OK (200)` | no | no jar in index.pb |
| `ar/hentaislayer` | Hentai Slayer | fuzzydoodle (unported, 356 LOC) | 61 | `OK (200)` | yes | prefs; MAP.md: replay-fail |
| `en/hivescans` | Hive Scans | iken (ported) | 17 | `OK (200)` | no | prefs; no jar in index.pb |
| `en/vortexscans` | Vortex Scans | iken (ported) | 9 | `OK (200)` | no | prefs; no jar in index.pb |
| `en/hentai4free` | Hentai4Free | madara (ported) | 39 | `OK (200)` | yes | login/auth; MAP.md: replay-fail |
| `pt/yaoifanclub` | Yaoi Fan Club | madara (ported) | 32 | `OK (200)` | yes | login/auth; MAP.md: replay-fail |
| `uk/mangarama` | Mangarama | madara (ported) | 391 | `OK (200)` | no | login/auth, prefs; no jar in index.pb |
| `en/mangafoxfun` | MangaFox.fun | mangahub (unported, 563 LOC) | 9 | `OK (200)` | yes | login/auth; MAP.md: replay-fail |
| `en/mangahereonl` | MangaHere.onl | mangahub (unported, 563 LOC) | 9 | `OK (200)` | yes | login/auth; MAP.md: replay-fail |
| `en/mangahubio` | MangaHub | mangahub (unported, 563 LOC) | 9 | `OK (200)` | yes | login/auth; MAP.md: replay-fail |
| `en/mangakakalotfun` | Mangakakalot.fun | mangahub (unported, 563 LOC) | 9 | `OK (200)` | yes | login/auth; MAP.md: replay-fail |
| `en/manganel` | MangaNel | mangahub (unported, 563 LOC) | 9 | `OK (200)` | yes | login/auth; MAP.md: replay-fail |
| `en/mangaonlinefun` | MangaOnline.fun | mangahub (unported, 563 LOC) | 9 | `OK (200)` | yes | login/auth; MAP.md: replay-fail |
| `en/mangapandaonl` | MangaPanda.onl | mangahub (unported, 563 LOC) | 9 | `OK (200)` | yes | login/auth; MAP.md: replay-fail |
| `en/mangareadersite` | MangaReader.site | mangahub (unported, 563 LOC) | 9 | `OK (200)` | yes | login/auth; MAP.md: replay-fail |
| `en/mangatoday` | MangaToday | mangahub (unported, 563 LOC) | 9 | `OK (200)` | yes | login/auth; MAP.md: replay-fail |
| `en/onemangaco` | 1Manga.co | mangahub (unported, 563 LOC) | 9 | `OK (200)` | yes | login/auth; MAP.md: replay-fail |
| `en/onemangainfo` | OneManga.info | mangahub (unported, 563 LOC) | 10 | `OK (200)` | yes | login/auth; MAP.md: replay-fail |
| `en/comizy` | Comizy | mangak (unported, 575 LOC) | 7 | `OK (200)` | yes | prefs; MAP.md: replay-fail |
| `en/mangabuddy` | MangaK | mangak (unported, 575 LOC) | 7 | `OK (200)` | yes | prefs; MAP.md: replay-fail |
| `en/toonilyme` | ToonTop | mangak (unported, 575 LOC) | 57 | `OK (200)` | yes | prefs; MAP.md: replay-fail |
| `en/roliascan` | Rolia Scan | mangataro (unported, 733 LOC) | 196 | `OK (200)` | yes | prefs; MAP.md: replay-fail |
| `all/lectorhentai` | Lector Hentai | mangathemesia (ported) | 132 | `OK (200)` | yes | prefs; MAP.md: replay-fail |
| `ar/goonscans` | Goon Scans | mangathemesia (ported) | 126 | `OK (200)` | yes | prefs; MAP.md: replay-fail |
| `pt/apecomics` | Capitoons | mangawork (unported, 540 LOC) | 54 | `OK (200)` | yes | MAP.md: replay-fail |
| `pt/pizzariascan` | PizzariaScan | mangawork (unported, 540 LOC) | 185 | `OK (200)` | yes | MAP.md: replay-fail |
| `ru/henchan` | HenChan | multichan (unported, 172 LOC) | 419 | `OK (200)` | yes | MAP.md: replay-fail |
| `id/kiryuu` | Kiryuu | natsuid (unported, 507 LOC) | 16 | `OK (200)` | yes | MAP.md: replay-fail |
| `id/natsu` | Natsu | natsuid (unported, 507 LOC) | 11 | `OK (200)` | yes | MAP.md: replay-fail |
| `ja/rawkuma` | Rawkuma | natsuid (unported, 507 LOC) | 7 | `OK (200)` | yes | MAP.md: replay-fail |
| `fr/hentaiscanreader` | Hentai Scan Reader | scanreader (unported, 280 LOC) | 7 | `OK (200)` | yes | MAP.md: replay-fail |
| `fr/scanreader` | Scan Reader | scanreader (unported, 280 LOC) | 7 | `OK (200)` | yes | MAP.md: replay-fail |
| `zh/jiuermanhua` | 92Manhua | sinmh (unported, 288 LOC) | 13 | `OK (200)` | yes | MAP.md: replay-fail |
| `zh/jiulingmanhua` | 90Manhua | sinmh (unported, 288 LOC) | 78 | `OK (200)` | yes | MAP.md: replay-fail |
| `zh/manhuadui` | YKMH | sinmh (unported, 288 LOC) | 12 | `OK (200)` | yes | MAP.md: replay-fail |
| `en/divascans` | Diva Scans | vinetheme (unported, 720 LOC) | 7 | `OK (200)` | yes | image-processing, prefs; MAP.md: replay-fail |
| `en/drakescans` | Drake Scans | vinetheme (unported, 720 LOC) | 7 | `OK (200)` | yes | image-processing, prefs; MAP.md: replay-fail |
| `en/elftoon` | Elf Toon | vinetheme (unported, 720 LOC) | 7 | `OK (200)` | yes | image-processing, prefs; MAP.md: replay-fail |
| `en/kaynscans` | Kayn Scans | vinetheme (unported, 720 LOC) | 7 | `OK (200)` | yes | image-processing, prefs; MAP.md: replay-fail |
| `en/noveldex` | NovelDex | vinetheme (unported, 720 LOC) | 7 | `OK (200)` | yes | image-processing, prefs; MAP.md: replay-fail |
| `en/valirscans` | Valir Scans | vinetheme (unported, 720 LOC) | 7 | `OK (200)` | yes | image-processing, prefs; MAP.md: replay-fail |
| `en/xoxocomics` | XOXO Comics | wpcomics (unported, 413 LOC) | 143 | `OK (200)` | yes | MAP.md: replay-fail |
| `id/blkomik` | BLKomik | wpcomics (unported, 413 LOC) | 91 | `OK (200)` | yes | MAP.md: replay-fail |
| `ja/raw18` | Raw18 | wpcomics (unported, 413 LOC) | 55 | `OK (200)` | yes | MAP.md: replay-fail |
| `vi/nettruyens` | NetTruyenS (unoriginal) | wpcomics (unported, 413 LOC) | 252 | `OK (200)` | yes | MAP.md: replay-fail |
| `en/manhwafan` | ManhwaFan | zinmangaart (ported) | 11 | `OK (200)` | no | no jar in index.pb |
| `all/vinnieVeritas` | Vinne Veritas - CCC | standalone | 96 | `OK (200)` | no | no jar in index.pb |
| `ar/mangabab` | Manga Bab | standalone | 219 | `OK (200)` | no | no jar in index.pb |
| `en/hentaitnt` | HentaiTnT | standalone | 228 | `OK (200)` | no | prefs; no jar in index.pb |
| `en/pornhwa18` | Pornhwa18 | standalone | 191 | `OK (200)` | no | no jar in index.pb |
| `en/silentquill` | SilentQuill | standalone | 275 | `OK (200)` | no | no jar in index.pb |
| `fr/punkrecords` | Punk Records | standalone | 174 | `OK (200)` | no | no jar in index.pb |
| `id/ikiru` | Ikiru | standalone | 371 | `OK (200)` | no | no jar in index.pb |
| `th/mangablackcat` | MangaBlackCat | standalone | 292 | `OK (200)` | no | no jar in index.pb |
