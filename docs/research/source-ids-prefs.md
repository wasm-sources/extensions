# Source IDs, Preferences, and `GalleryAdults` Surface (`comix` & `hentaifox`)

Research reference for porting `src/en/comix` and `src/all/hentaifox` to Rust.

---

## 1. Source ID Formula & Build Pipeline

### 1.1 Formula (verified in both repos)

Both Keiyoushi's Gradle plugin and Suwayomi-Server's `HttpSource` compute source IDs identically:

```
key   = "${name.lowercase()}/$lang/$versionId"   // UTF-8 bytes
bytes = MD5(key)                                 // 16-byte digest
id    = u64::from_be_bytes(bytes[0..8]) & 0x7FFF_FFFF_FFFF_FFFF   // i64 (sign bit cleared)
```

- **Keiyoushi Gradle plugin** (`gradle/build-logic/src/main/kotlin/ExtensionPlugin.kt:357-362`):
  ```kotlin
  private fun computeSourceId(name: String, lang: String, versionId: Int = 1): Long {
      val key = "${name.lowercase()}/$lang/$versionId"
      val bytes = java.security.MessageDigest.getInstance("MD5").digest(key.toByteArray())
      return (0..7).map { bytes[it].toLong() and 0xff }
          .reduce { acc, l -> (acc shl 8) or l } and Long.MAX_VALUE
  }
  ```
- **Suwayomi-Server `HttpSource`** (`D:/Documents/Github/Suwayomi-Server/server/src/main/kotlin/eu/kanade/tachiyomi/source/online/HttpSource.kt:56,68,97-105`):
  ```kotlin
  open val versionId: Int = 1
  override val id: Long by lazy { generateId(name, lang, versionId) }
  protected fun generateId(name: String, lang: String, versionId: Int): Long {
      val key = "${name.lowercase()}/$lang/$versionId"
      val bytes = MessageDigest.getInstance("MD5").digest(key.toByteArray())
      return (0..7).map { bytes[it].toLong() and 0xff shl 8 * (7 - it) }.reduce(Long::or) and Long.MAX_VALUE
  }
  ```

### 1.2 How Keiyoushi Resolves & Injects `id`, `name`, `lang`, `baseUrl`

1. **Gradle `afterEvaluate`** (`gradle/build-logic/src/main/kotlin/ExtensionPlugin.kt:284-305`):
   - `name` defaults to `keiyoushi.name` unless overridden in `source { name = ... }` (`ExtensionPlugin.kt:288-290`).
   - `lang` comes from `source { lang = ... }` (`ExtensionPlugin.kt:291`).
   - `id` uses `spec.id` if explicitly set, otherwise `computeSourceId(name, lang, spec.versionId.orElse(1).get())` (`ExtensionPlugin.kt:294-298`).
   - Resolved sources are serialized as JSON into the KSP argument `kei_sources` (`ExtensionPlugin.kt:302-303`).
2. **KSP `SourceProcessor`** (`compiler/src/main/kotlin/keiyoushi/processor/SourceProcessor.kt:342-374`):
   - Generates a concrete subclass of the `@Source abstract class` with `override val name`, `override val lang`, `override val id = <computed>L`, and `override val baseUrl`.
   - Forbids manual `override val id`, `override val versionId`, or `override val lang` in source Kotlin code (`SourceProcessor.kt:352-367`).

### 1.3 Extension Configs & Overrides

- **`src/en/comix/build.gradle.kts:7-21`**:
  - `name = "Comix"`, `libVersion = "1.6"`, single `source { lang = "en" }` with `baseUrl { mirrors("https://comix.to", "https://comix.ws") }`.
  - No `id` or `versionId` override (`versionId = 1`).
- **`src/all/hentaifox/build.gradle.kts:7-19`**:
  - `name = "HentaiFox"`, `libVersion = "1.6"`, `theme = "galleryadults"`.
  - 5 `source {}` blocks for `lang` in `["en", "ja", "zh", "ko", "all"]`, each with static `baseUrl = "https://hentaifox.com"`.
  - No `id` or `versionId` override (`versionId = 1`).

### 1.4 Computed Source IDs

Verified with Python `hashlib.md5`:

| Extension | `name` | `lang` | `versionId` | MD5 input key | Final numeric `id` (`i64`) | Hex (`0x...`) |
| --- | --- | --- | --- | --- | --- | --- |
| `src/en/comix` | `Comix` | `en` | `1` | `comix/en/1` | `7537715367149829912` | `0x689b58309cf7ff18` |
| `src/all/hentaifox` | `HentaiFox` | `en` | `1` | `hentaifox/en/1` | `7945033982379409892` | `0x6e426e4ff821c1e4` |
| `src/all/hentaifox` | `HentaiFox` | `ja` | `1` | `hentaifox/ja/1` | `8640201438684762638` | `0x77e8296e449fd20e` |
| `src/all/hentaifox` | `HentaiFox` | `zh` | `1` | `hentaifox/zh/1` | `3252050349835097844` | `0x2d219a90259b16f4` |
| `src/all/hentaifox` | `HentaiFox` | `ko` | `1` | `hentaifox/ko/1` | `2146024794445748144` | `0x1dc8362e301e97b0` |
| `src/all/hentaifox` | `HentaiFox` | `all` | `1` | `hentaifox/all/1` | `2697587119837846427` | `0x256fc1316c9a9b9b` |

---

## 2. Preferences Storage & Schema

### 2.1 SharedPreferences File Name

Both extensions obtain preferences via `getPreferencesLazy()` / `getPreferences(sourceId)` (`core/src/main/kotlin/keiyoushi/utils/Preferences.kt:9-23`), which opens SharedPreferences named `"source_$sourceId"` (`Preferences.kt:23`). Each `(source, lang)` instance has its own preference namespace keyed by its numeric `id`.

### 2.2 `src/en/comix` Preferences

Comix defines **5 UI preferences** (1 KSP-generated mirror preference + 4 manual preferences in `Comix.setupPreferenceScreen`), plus **1 legacy read-fallback key** and **9 removed keys** purged on init.

KSP generates `setupPreferenceScreen` so `mirrorPrefs.setupPreferenceScreen(screen)` runs **before** `super.setupPreferenceScreen(screen)` (`compiler/src/main/kotlin/keiyoushi/processor/SourceProcessor.kt:423,468-473`).

| Order | Key | UI Type / Stored Type | Default | Allowed Values | Source |
| --- | --- | --- | --- | --- | --- |
| 1 | `preferred_mirror` | `ListPreference` (`String`) | `"0"` | Index string `"0"` (`https://comix.to`, label `comix.to`) or `"1"` (`https://comix.ws`, label `comix.ws`). Clamped with `coerceIn(0, mirrors.size - 1)`. Title: `"Preferred Mirror"` (`core/translations/strings.json:3`). | `src/en/comix/build.gradle.kts:15-20`, `compiler/src/main/kotlin/keiyoushi/processor/SourceProcessor.kt:393-424`, `core/src/main/kotlin/keiyoushi/source/MirrorPreferences.kt:13,33-37,56-70` |
| 2 | `pref_content_rating` | `ListPreference` (`String`) | `"suggestive"` | `""` ("Show all"), `"safe"` ("Safe only"), `"suggestive"` ("Up to Suggestive"), `"erotica"` ("Up to Erotica"), `"pornographic"` ("Up to Pornographic") | `src/en/comix/src/eu/kanade/tachiyomi/extension/en/comix/Comix.kt:492-501,551,568` |
| 3 | `pref_blocked_genres` | `MultiSelectListPreference` (`Set<String>`) | `emptySet()` | Subset of the 31 genre IDs from `Filters.getGenres()` (listed below) | `Comix.kt:503-511,538,552`, `Filters.kt:54-86` |
| 4 | `pref_deduplicate_chapters` | `SwitchPreferenceCompat` (`Boolean`) | `false` | `true`, `false` | `Comix.kt:513-519,530,554` |
| 5 | `pref_scanlator_blacklist` | `EditTextPreference` (`String`) | `""` | Free-form comma-separated group names or numeric group IDs (trimmed, lowercased, empty entries dropped when parsed) | `Comix.kt:521-527,532-536,555` |

**`pref_blocked_genres` allowed `(entry -> entryValue)` pairs** (`src/en/comix/src/eu/kanade/tachiyomi/extension/en/comix/Filters.kt:54-86`):
`Action -> "6"`, `Adult -> "87264"`, `Adventure -> "7"`, `Boys Love -> "8"`, `Comedy -> "9"`, `Crime -> "10"`, `Drama -> "11"`, `Ecchi -> "87265"`, `Fantasy -> "12"`, `Girls Love -> "13"`, `Harem -> "40"`, `Hentai -> "87266"`, `Historical -> "14"`, `Horror -> "15"`, `Isekai -> "16"`, `Magical Girls -> "17"`, `Mature -> "87267"`, `Mecha -> "18"`, `Medical -> "19"`, `Mystery -> "20"`, `Philosophical -> "21"`, `Psychological -> "22"`, `Romance -> "23"`, `Sci-Fi -> "24"`, `Slice of Life -> "25"`, `Smut -> "87268"`, `Sports -> "26"`, `Superhero -> "27"`, `Thriller -> "28"`, `Tragedy -> "29"`, `Wuxia -> "30"`.

**Internal / Legacy / Removed keys in Comix:**
- `fetchedMirrors` & `fetchedMirrorsFrom` (`MirrorPreferences.kt:14-15,19-26`): internal keys used only when `fetchBaseUrls` is overridden; Comix does not override `fetchBaseUrls`, so they are never written, though `MirrorPreferences.init` checks `fetchedFromKey` on startup.
- `nsfw_pref` (`Comix.kt:540-548,553`): legacy `Boolean` fallback. If `pref_content_rating` is absent and `nsfw_pref` is present with value `false`, `contentRating()` returns `""` ("Show all"); otherwise it returns `"suggestive"`.
- `REMOVED_PREFS` (`Comix.kt:59-61,556-566`): removed on lazy preference init: `pref_solve_captcha`, `pref_poster_quality`, `pref_default_types`, `pref_default_demographics`, `pref_fetch_chapters_until_known`, `pref_alt_names_in_description`, `pref_show_extra_info`, `pref_show_tags_in_genres`, `pref_score_position`.

### 2.3 `src/all/hentaifox` Preferences

HentaiFox uses static `baseUrl = "https://hentaifox.com"` (no generated mirror/custom URL preference) and does not override `setupPreferenceScreen` or `useShortTitlePreference`. It inherits **1 preference** from `GalleryAdults`:

| Order | Key | UI Type / Stored Type | Default | Allowed Values | Source |
| --- | --- | --- | --- | --- | --- |
| 1 | `pref_short_title` | `SwitchPreferenceCompat` (`Boolean`) | `false` | `true`, `false`. Visible because `useShortTitlePreference = true`. Title: `"Display Short Titles"`, `summaryOff`: `"Showing Long Titles"`, `summaryOn`: `"Showing short Titles"`. | `lib-multisrc/galleryadults/src/eu/kanade/tachiyomi/multisrc/galleryadults/GalleryAdults.kt:883-900` |

Effect of `pref_short_title`:
- When `true`, `Element.mangaTitle()` strips bracketed/parenthesized segments via `Regex("""(\[[^]]*]|[({][^)}]*[)}])""")` and trims (`GalleryAdults.kt:62-70`), and `Element.getDescription()` appends `**Full title**: <h1 text>` (`GalleryAdults.kt:533-535`).

---

## 3. `GalleryAdults` Surface Used by `HentaiFox`

`HentaiFox` extends `GalleryAdults` (`src/all/hentaifox/src/eu/kanade/tachiyomi/extension/all/hentaifox/HentaiFox.kt:24`).

### 3.1 Properties & Methods Overridden by `HentaiFox`

| Member | `HentaiFox.kt` | Behavior |
| --- | --- | --- |
| `mangaLang` | `:26-33` | Maps `"en"->"english"`, `"ja"->"japanese"`, `"zh"->"chinese"`, `"ko"->"korean"`, `"all"->""` (`LANGUAGE_MULTI`). |
| `supportsLatest` | `:35` | `mangaLang.isNotBlank()` — `true` for `en`/`ja`/`zh`/`ko`, **`false` for `all`**. |
| `xhrHeaders` | `:37-41` | Adds `X-Csrf-Token` (when captured) + `X-Requested-With: XMLHttpRequest`. |
| `Element.mangaLang()` | `:52-63` | Reads `data-languages` space-separated numeric IDs (`1`=en, `2`=translated, `5`=ja, `6`=zh, `11`=ko); returns `mangaLang` if matched or if attribute is blank/absent, else `"other"`. |
| `getInfoSelector(tag)` | `:65` | Abstract in `GalleryAdults`; returns `"ul.${tag.lowercase()} a"`. |
| `Element.getTime()` | `:67-69` | Parses `.pages:contains(Posted:)` ownText minus `"Posted: "` via `toDate(null)` (`GalleryAdultsUtils.kt:35-139`). |
| `String.addPageUri(page)` | `:71-78` | If `this == "$baseUrl/" && page == 2` -> appends `page/$page/`; if contains `?` -> `&page=$page`; else -> `/pag/$page/`. |
| `buildQueryString(tags, query)` | `:87-92` | Joins `tags + query + mangaLang` (non-blank) with `+`, replacing `[^a-zA-Z0-9"]+(?=[a-zA-Z0-9"])` with `+`. |
| `favoritePath` | `:94` | `"includes/user_favs.php"` (default was `"user/fav_pags.php"`). |
| `pagesRequest` | `:95` | `"includes/thumbs_loader.php"` (default was `"inc/thumbs_loader.php"`). |
| `getFilterList(data)` | `:97-101` | Prepends `Filter.Header("HINT: Use double quote (\") for exact match")` to `super.getFilterList(data)`. |
| `parsePopularManga(document)` | `:119` | Captures `<meta name="csrf-token" content="...">` into `csrfToken`, then calls `super.parsePopularManga(document)`. |
| `getSearchMangaList(page, query, filters)` | `:121-138` | Intercepts `SortOrderFilter` when selected value is one of the 4 sidebar categories (`Top Rated`->`top_rated`, `Most Faved`->`top_faved`, `Most Fapped`->`top_fapped`, `Most Downloaded`->`top_downloaded`), POSTing to `includes/sidebar.php` with `type=<cat>`; otherwise delegates to `super.getSearchMangaList`. |
| `parseSearchManga(response)` | `:152-177` | Parses sidebar HTML (`div.item`, `img[alt]`, `a[abs:href]`, `img.imgAttr()`) when URL path ends with `includes/sidebar.php`; otherwise delegates to `super.parseSearchManga`. |
| `getChapterUrl(chapter)` | `:179-183` | If `chapter.url` starts with `"http"`, extracts gallery ID before `#` and returns `"$baseUrl/$idPrefixUri/$id/"`; else delegates to `super.getChapterUrl`. |
| `getSortOrderURIs()` | `:185` | `super.getSortOrderURIs()` (`Popular`/`Latest`) + the 4 sidebar pairs. |

### 3.2 Inherited `GalleryAdults` Methods & Defaults Actually Active in `HentaiFox`

Because `HentaiFox` leaves `useIntermediateSearch = false`, `supportAdvancedSearch = false`, `supportSpeechless = false`, and `parsingImagePageByPage = false` (`GalleryAdults.kt:175-179,675`):

- **Browse**: `getPopularManga` / `popularMangaUrl` (`GalleryAdults.kt:83-110`), `getLatestUpdates` / `latestUpdatesUrl` (`:113-135`), selectors `div.thumb`, `.caption`, `.inner_thumb a`, `.inner_thumb img`, pagination `.pagination li.active + li:not(.disabled), a[rel='next']`.
- **Search & Deeplink**: `getMangaByUrl` (`:138-142`), `getMangaById` (`:166-173`, `idPrefixUri = "gallery"`), `randomEntryUrl` / `randomEntryParse` (`:144-161`), `searchFavoriteFilter` (`:232-241`), `tagBrowsingSearchUrl` (`:375-388`), `basicSearchUrl` (`:243-259`, `basicSearchKey = "q"`), `loginRequired` (`:407-410`), `searchMangaFromElements` (`:424-451`).
- **Related**: `supportsRelatedMangas = true`, `fetchRelatedMangaList` (`:458-464`).
- **Details & Chapters**: `fetchMangaUpdate`, `parseMangaDetails`, `mangaDetailInfoSelector = ".gallery_top"`, `getCover`, `getInfo`, `getDescription`, `getInfoPages`, `getInfoAlternativeTitle`, `getInfoFullTitle`, `parseChapterList` (`:468-559`).
- **Pages**: `getPageList`, `pageListParse` (JSON `$.parseJSON('...')` path with `load_dir`/`load_id`/`gallery_id`/`load_server`/`serverPrefix = "m"`/`pageUri = "g"`), fallback `pageListParseAlternative` (POSTs to `includes/thumbs_loader.php` via `pageRequestForm`), fallback `pageListParseDummy`, and `getImageUrl` / `imageUrlParse` (`:563-763`).
- **Filters**: `supportsFilterFetching = true`, `fetchFilterData` (`maxTagPages = 5`, `tagsPath = "tags/popular"`, `tagsParser`), `getFilterList` producing `SortOrderFilter`, `GenresFilter` (when fetched), `FavoriteFilter`, `RandomEntryFilter` (`:767-859`).
- **Preferences**: `setupPreferenceScreen` (`pref_short_title`) and `shortTitle` (`:881-900`).
- **Utils** (`GalleryAdultsUtils.kt`): `imgAttr()` (`:21-27`), `thumbnailToFull()` (`:30-33`), `toDate(null)` / `parseDate` / `parseRelativeDate` (`:35-139`).

### 3.3 `GalleryAdults` Code Dead / Unused by `HentaiFox`

- `intermediateSearchUrl`, `intermediateSearchKey`, `CategoryFilters`, `SearchFlagFilter`, `getLanguageURIs`, `toBinary` (`useIntermediateSearch == false`).
- `advancedSearchUrl`, `advancedSearchKey`, `advancedSearchUri`, `AdvancedTextFilter` subclasses (`TagsFilter`, `ParodiesFilter`, `ArtistsFilter`, `CharactersFilter`, `GroupsFilter`), `regexSpaceNotAfterComma`, `regexExcludeTerm` (`supportAdvancedSearch == false`).
- `speechlessFilterSearchUrl`, `SpeechlessFilter` (`supportSpeechless == false`).
- `parsingImagePageByPage == true` branch in `pageListParseAlternative` (`:689-692`).
- `dateFormat != null` branch in `String?.toDate(formatter)` (`HentaiFox` passes `null`).

---

## 4. Semantic Traps

1. **Sign-bit masking on source IDs (`& Long.MAX_VALUE`)**: The MD5 first 8 bytes are interpreted as big-endian and masked with `0x7FFF_FFFF_FFFF_FFFF`, so IDs are always non-negative 63-bit signed integers (`i64`), never `u64` with bit 63 set (`ExtensionPlugin.kt:360-361`, `HttpSource.kt:104`).
2. **Case-folding in source ID key**: `name.lowercase()` is applied before hashing (`"comix/en/1"`, `"hentaifox/en/1"`), while `lang` is used verbatim (`ExtensionPlugin.kt:358`).
3. **Preference namespace is per-source-ID, not per-APK**: SharedPreferences are keyed by `"source_$sourceId"` (`Preferences.kt:23`). HentaiFox's 5 languages have 5 separate `pref_short_title` values.
4. **Comix `preferred_mirror` stores an index string, not a URL**: `MirrorPreferences` stores `"0"` / `"1"` as a `String` and clamps out-of-range values with `coerceIn(0, mirrors.size - 1)` (`MirrorPreferences.kt:33-37,66`). KSP also puts `preferred_mirror` *first* in `setupPreferenceScreen` (`SourceProcessor.kt:423,472`).
5. **Comix `pref_content_rating` default & legacy fallback**: Default is `"suggestive"`, not `""` ("Show all"). When `pref_content_rating` is absent, legacy `nsfw_pref == false` maps to `""` ("Show all") (`Comix.kt:540-548`). Also, `"Show all"` (`""`) still sends all 4 `content_rating[]` query params (`safe`, `suggestive`, `erotica`, `pornographic`) via `.ifEmpty { getContentRatingsUpTo("pornographic") }` (`Filters.kt:305-307`).
6. **Comix `pref_scanlator_blacklist` matches both name and ID**: Parsed by splitting on `,`, trimming, and lowercasing; matched against both `chapter.scanlator.trim().lowercase()` and `chapter.groupId()?.toString()` (`Comix.kt:414-416,532-536`).
7. **Comix chapter-list memo invalidation**: `updateChapters` only does incremental fetching (`fetchUntilKnown`) when `pref_deduplicate_chapters` and the sorted `pref_scanlator_blacklist` signature match the values stored in the first chapter's/manga's `memo` (`Comix.kt:321-328`).
8. **HentaiFox `all` language disables `supportsLatest` and changes `popularMangaUrl`**: Because `mangaLang == ""` for `lang == "all"`, `supportsLatest` is `false` (`HentaiFox.kt:35`), which also omits `"popular"` from `popularMangaUrl` (`GalleryAdults.kt:83-87`), making `all` popular fetch `$baseUrl/` instead of `$baseUrl/language/<lang>/popular`.
9. **HentaiFox `addPageUri` special-cases page 2 on `$baseUrl/`**: Only `equals("$baseUrl/") && page == 2` uses `page/2/`; other non-query URLs (including page 3+ on `$baseUrl/` and all `/language/...` pages) use `/pag/$page/` (`HentaiFox.kt:71-78`).
10. **HentaiFox `csrfToken` is stateful and populated lazily**: `csrfToken` is `null` until `parsePopularManga` runs (`HentaiFox.kt:113-119`), yet `xhrHeaders` (used by sidebar POSTs and `thumbs_loader.php`) reads it.
11. **HentaiFox `searchMangaFromElements` never returns empty when `hasNextPage` is true**: If language filtering removes every item on a page and `hasNextPage == true`, `GalleryAdults` returns the first unfiltered item anyway so pagination doesn't stall (`GalleryAdults.kt:438-443`).
12. **HentaiFox sidebar sort overrides query & other filters**: Selecting any of the 4 sidebar `SortOrderFilter` options (`Top Rated`, `Most Faved`, `Most Fapped`, `Most Downloaded`) short-circuits `getSearchMangaList` before `super.getSearchMangaList` (`HentaiFox.kt:121-138`), ignoring `query`, `page`, and tags.
