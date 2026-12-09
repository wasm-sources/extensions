# Comix (`src/en/comix`) Network Layer Research for Rust Port

## 1. Why Comix Uses `lib:cronet`

Comix enables Cronet in `configureClient()` (`src/en/comix/src/eu/kanade/tachiyomi/extension/en/comix/Comix.kt:76-80`) and depends on `project(":lib:cronet")` (`src/en/comix/build.gradle.kts:32-34`).

- **Purpose (TLS + HTTP/2 fingerprint):** `lib:cronet` routes OkHttp requests through the device's Cronet stack (Android's platform `HttpEngine` or Play Services Cronet) specifically **"for Chrome's TLS and HTTP/2"** (`lib/cronet/src/keiyoushi/lib/cronet/Cronet.kt:21-25`).
- **Header/protocol coordination:** `CronetInterceptor` tags every Cronet-routed request with `TransportProtocol(Protocol.HTTP_2)` (`lib/cronet/src/keiyoushi/lib/cronet/Cronet.kt:79-83`). `BrowserHeadersInterceptor` reads that tag to know the transport is HTTP/2 (`core/src/main/kotlin/keiyoushi/network/BrowserHeaders.kt:74`), which keeps Chrome's `Priority` header and HTTP/2 header wire order (`core/src/main/kotlin/keiyoushi/network/BrowserHeaders.kt:154-177`).
- **Non-Android fallback:** `OkHttpClient.Builder.cronet()` only installs `CronetInterceptor` when `System.getProperty("java.vm.name") == "Dalvik"`; on JVM/desktop (e.g., Suwayomi) it logs `"Not on Android, staying on OkHttp"` and falls back to plain OkHttp (`lib/cronet/src/keiyoushi/lib/cronet/Cronet.kt:26-32`). It also stays on OkHttp if the client sets a custom SSL socket factory, hostname verifier, certificate pinner, proxy, or authenticator (`lib/cronet/src/keiyoushi/lib/cronet/Cronet.kt:88-98`).

## 2. Base URLs & Interceptor Pipeline

- **Mirrors:** `https://comix.to` (default) and `https://comix.ws` (`src/en/comix/build.gradle.kts:15-20`, `Comix.kt:578`).
- **API root:** `$baseUrl/api/v1` (`Comix.kt:84`).
- **OkHttp interceptor order** (`KeiSource.kt:119-153` + `Comix.kt:76-80`):
  1. App interceptors: `UncaughtExceptionInterceptor`, `UserAgentInterceptor` (`KeiSource.kt:86-96`).
  2. Source interceptors: `altHostFallback` (`Comix.kt:76`), `RateLimitInterceptor.TaggingInterceptor` (`RateLimit.kt:51-53`), `CronetInterceptor` (`Comix.kt:80`).
  3. `CloudflareInterceptor` moved after source interceptors (`KeiSource.kt:127-134`).
  4. `BrowserCallInterceptor` (`KeiSource.kt:137`) -> `CompressionInterceptor(Gzip, Deflate, Brotli, Zstd)` (`KeiSource.kt:139`).
  5. Network interceptors: `CacheControlInterceptor` (`KeiSource.kt:142`), `BrowserHeadersInterceptor` (`KeiSource.kt:144`), `RateLimitInterceptor` (moved last, `KeiSource.kt:147-153`).

## 3. Every Request Made by Comix

All requests inherit `KeiSource`'s `User-Agent` and `Accept-Encoding: gzip, deflate, br, zstd` (`KeiSource.kt:93,139`). `BrowserHeadersInterceptor` injects browser-specific `Sec-CH-UA*`, `Accept-Language`, `Accept` (if unset), `Sec-Fetch-Site`, `Sec-Fetch-Mode`, `Sec-Fetch-Dest`, `Sec-Fetch-User` (document only), `Upgrade-Insecure-Requests` (document only), `Priority` (HTTP/2 only), `Referer` (from `Fetch.from`), and `Origin` (non-GET/HEAD or cross-origin XHR) in Chrome's wire order (`core/src/main/kotlin/keiyoushi/network/BrowserHeaders.kt:86-177`).

API calls share `apiHeaders` (`Comix.kt:134-139`):
- `Accept: application/json`
- `X-Requested-With: XMLHttpRequest`
- `X-Rt: 0`

| # | Purpose | Method & URL Pattern | Signed (`_`)? | `Fetch` / `Referer` / `Origin` | Key `Sec-Fetch-*` | Cookies |
|---|---|---|---|---|---|---|
| 1 | Home page (key bootstrap) | `GET {baseUrl}/` (`SiteKeys.kt:52-53`) | No | `Fetch.DOCUMENT`, no `from` (`Referer` none unless source default), no `Origin` | `same-origin`, `navigate`, `document`, `?1` | CookieJar (incl. `waf_pass` if set) |
| 2 | Main JS bundle | `GET {absUrl of script[src*='/dist/main-']}` (`SiteKeys.kt:53-59`) | No | `Fetch.SCRIPT`, no `from`, no `Origin` | `same-origin`, `no-cors`, `script` | CookieJar |
| 3 | Apicore JS bundle | `GET {mainUrl.resolve("./apicore-*.js")}` (`SiteKeys.kt:59-61`) | No | `Fetch.SCRIPT`, no `from`, no `Origin` | `same-origin`, `no-cors`, `script` | CookieJar |
| 4 | Browse (Popular / Latest) | `GET {baseUrl}/api/v1/manga?order[score\|chapter_updated_at]=desc&page={p}&limit=28&content_rating[]=...&genres_ex[]=...&_={sig}` (`Comix.kt:209-230,571`) | Yes (`Comix.kt:151`) | `apiHeaders` + `Fetch.XHR.from("/browse")` -> `Referer: {baseUrl}/browse`, no `Origin` (same-origin GET) | `same-origin`, `cors`, `empty` | CookieJar |
| 5 | Search | `GET {baseUrl}/api/v1/manga?...&keyword={q}&page={p}&limit=28&_={sig}` (`Comix.kt:232-267`, `Filters.kt:148-367`) | Yes | `apiHeaders` + `Fetch.XHR.from("/browse")` -> `Referer: {baseUrl}/browse`, no `Origin` | `same-origin`, `cors`, `empty` | CookieJar |
| 6 | Tag / Author / Artist lookup | `GET {baseUrl}/api/v1/tags/search?type={author\|artist\|tag}&q={name}&limit=20` (`Comix.kt:293-308`) | **No** (calls `client.get` directly, bypasses `callApi`) | `apiHeaders` + `Fetch.XHR.from("/browse")` -> `Referer: {baseUrl}/browse`, no `Origin` | `same-origin`, `cors`, `empty` | CookieJar |
| 7 | Manga details | `GET {baseUrl}/api/v1/manga/{hashId}?_={sig}` (`Comix.kt:205-207,349`) | Yes | `apiHeaders` + `Fetch.XHR.from("{baseUrl}/title/{slug}")` -> `Referer: {baseUrl}/title/{slug}` | `same-origin`, `cors`, `empty` | CookieJar |
| 8 | Related manga | `GET {baseUrl}/api/v1/manga/{hashId}/recommended?_={sig}` (`Comix.kt:357-362`) | Yes | `apiHeaders` + `Fetch.XHR.from("{baseUrl}/title/{slug}")` | `same-origin`, `cors`, `empty` | CookieJar |
| 9 | Chapter list (paginated) | `GET {baseUrl}/api/v1/manga/{hashId}/chapters?page={p}&limit=100&order[number]=desc&v=0&w=0&_={sig}` (`Comix.kt:392-403,570`) | Yes | `apiHeaders` + `Fetch.XHR.from("{baseUrl}/title/{slug}")` | `same-origin`, `cors`, `empty` | CookieJar |
| 10 | Chapter pages | `GET {baseUrl}/api/v1/chapters/{chapterId}?v=0&w=0&_={sig}` (`Comix.kt:468-485`) | Yes | `apiHeaders` + `Fetch.XHR.from("{baseUrl}/{chapter.url}")` | `same-origin`, `cors`, `empty` | CookieJar |
| 11 | WAF challenge page | `GET {baseUrl}/@waf/challenge` (`Comix.kt:191-192,582`) | No | `Fetch.DOCUMENT`, no `from`, no `Origin` | `same-origin`, `navigate`, `document`, `?1` | CookieJar |
| 12 | WAF verify | `POST {baseUrl}/@waf/verify` JSON `{"cf_turnstile_token":"..."}` (`Comix.kt:195-200,583`, `Dto.kt:252-255`) | No | `Fetch.XHR.from("{baseUrl}/@waf/challenge")` -> `Referer: {baseUrl}/@waf/challenge`, **`Origin: {baseUrl}`** (POST, `BrowserHeaders.kt:142-145`), `Content-Type: application/json` (charset stripped by `BrowserHeaders.kt:163-167`) | `same-origin`, `cors`, `empty` | Receives `waf_pass` via `Set-Cookie` |
| 13 | Page images | `GET {imageUrl}` (optional `#alt=host1,host2` stripped on wire; fallback retries rewrite host + `?r={1..N}`) (`Comix.kt:101-132,477-487`) | No | `Fetch.IMAGE` (`KeiSource.kt:509,522-526`), **`Referer` explicitly removed** (`Comix.kt:487`) | `cross-site`/`same-site`, `no-cors`, `image` (+ `Sec-Fetch-Storage-Access` if cross-site, `BrowserHeaders.kt:135-137`) | CookieJar |
| 14 | Cover thumbnails | `GET {baseUrl.resolve(poster.large \|\| medium)}` (`Dto.kt:65,89,97`) | No | `Fetch.IMAGE` via `BrowserCallInterceptor` when `Cache-Control: no-store` (`BrowserHeaders.kt:23-26`) | `same-origin`/`same-site`, `no-cors`, `image` | CookieJar |

## 4. Signature Attachment & Key Extraction

- **Query parameter (not header):** `callApi` appends query parameter `_={signature}` (`Comix.kt:150-151`).
- **Key extraction (`SiteKeys.kt:51-63`, `ApicoreKey.kt:8-46`):**
  1. Fetch `{baseUrl}/`, find `script[src*='/dist/main-']`, extract base-36 `build` ID from `^main-([a-z0-9]+)-` (`SiteKeys.kt:53-58,69`).
  2. Fetch that `main-*.js`, match `\./(apicore-[\w-]+\.js)` (`SiteKeys.kt:59,68`), resolve and fetch `apicore-*.js`.
  3. Rewrite ESM `import`/`export` and evaluate in QuickJS with bundler shims (`__t`, `__n`, `__r`); scan `globalThis` for an object with string `kid` and function `material()` returning 1088 bytes (`ApicoreKey.kt:9-46`).
  4. Split 1088 bytes into `inner` (bytes `0..31`, 8 big-endian u32s), `outer` (bytes `32..63`, 8 big-endian u32s), and `mask` (bytes `64..1087`, 1024 bytes) (`SiteKey.kt:26-31`).
- **Canonicalization (`SiteKey.kt:33-53`):**
  - Strip `/api/v1` prefix from `encodedPath`.
  - Exclude any existing `_` query param.
  - For params ending in `[]`, assign sequential 0-based indices per base name (`base[0]=val`, `base[1]=val`, ...).
  - Sort by `(base, nested, index)` where `base = name.substringBefore('[')` and `nested = name.removePrefix(base)` (empty string for `[]` params).
  - Join with `&`; append `?<joined>` if non-empty.
- **Signing (`SiteKey.kt:9-12,57-123`):**
  - Custom two-pass SHA-256 compression (`compress(outer, compress(inner, canonicalUtf8))`) using `inner`/`outer` as custom IVs and bit-length padded as `(message.size + 64) * 8` (i.e., HMAC-like pre-compressed 64-byte key block).
  - Take first 12 bytes of outer digest, Base64URL-encode without padding, return `"{kid}.{b64url12}"`.
- **Key rotation:** On 2xx responses, `siteKeys.noteBuild(response.header("x-build-id"))` invalidates the cached key if the response's base-36 build ID is numerically greater than the cached build ID (`Comix.kt:155`, `SiteKeys.kt:40-49,71-75`). On JSON error `code` in `{"key_retired", "invalid_token"}`, `siteKeys.onKeyRetired()` clears the cache and retries once (`Comix.kt:167-170,580`). Failed key extraction backs off for 1 minute (`SiteKeys.kt:26-31,78`).

## 5. Response Decryption

- **Trigger:** `response.header("x-enc") == "2"` (`Comix.kt:143,576`).
- **Format:** JSON wrapper `{"e": "<standard-base64>"}` (`Comix.kt:145`, `Dto.kt:166`).
- **Algorithm (`SiteKey.kt:14-23`):**
  1. Standard Base64-decode `e` into `data` (must be `>= 2` bytes).
  2. Read 16-bit big-endian offset: `start = ((data[0] & 0xff) << 8) | (data[1] & 0xff)`.
  3. `rotation = start % 1024`.
  4. XOR each remaining byte `data[i + 2]` with `mask[(rotation + i) % 1024]` using the **same `SiteKey`** that signed the request (`Comix.kt:142-146`).
  5. Interpret resulting bytes as UTF-8 JSON and deserialize into `T`.

## 6. WAF Challenge Detection & `waf_pass` Cookie

- **Detection (two paths):**
  1. **API calls (`callApi`, `Comix.kt:158-166,579`):** Non-2xx response with `Content-Type` subtype `json` and body `{"error": "captcha_required"}` (`ApiRefusal`, `Dto.kt:160-163`).
  2. **HTML/JS fetches (`fetchSitePage`, `Comix.kt:179-187,582`):** After redirects, `response.request.url.encodedPath == "/@waf/challenge"`.
- **Solving & obtaining `waf_pass` (`passSiteCheck`, `Comix.kt:189-203`):**
  - Guarded by `captchaMutex` + `captchaSolves` counter so concurrent callers don't re-solve after another coroutine already succeeded (`Comix.kt:73-74,152,180,189-190`).
  - `GET {baseUrl}/@waf/challenge` (`Fetch.DOCUMENT`) -> regex `sitekey:\s*["']([^"']+)["']` extracts the Cloudflare Turnstile site key (`Comix.kt:191-193,585`).
  - Solves Turnstile in WebView via `getTurnstileToken(challengeUrl, turnstileKey)` (`Comix.kt:194`, `core/src/main/kotlin/keiyoushi/utils/TurnstileHelper.kt:43-50`).
  - `POST {baseUrl}/@waf/verify` (`Fetch.XHR.from(challengeUrl)`) with JSON `{"cf_turnstile_token": token}` (`Comix.kt:195-200`, `Dto.kt:252-258`). Expects 2xx and `{"success": true}`; the server sets the `waf_pass` cookie into `client.cookieJar`.
  - Retries the failed API or page request once (`retried = true`); a second failure throws `"Open in WebView to pass the site's check"` (`Comix.kt:163,184,586`).
- **Usage of `waf_pass`:**
  - Automatically sent on subsequent requests by `CookieJar`.
  - Checked explicitly by `hasSitePass()` (`Comix.kt:99,584`): if `waf_pass` is **absent** during a chapter list refresh (`refreshing == true`), Comix fetches chapter pages **sequentially** with a random 2500–5000 ms delay (`chapterListPacer`); if `waf_pass` is **present** (or not refreshing), it fetches pages `2..lastPage` **concurrently** (`Comix.kt:86-97,373-393,569`).

## 7. Rate Limits & Retries

- **OkHttp `RateLimitInterceptor` (first-match-wins, 1s sliding window, `RateLimit.kt:19-42`, `Comix.kt:77-79,574`):**
  1. `2 req/s` for `host == baseUrlHost && pathSegments.first() !in {"images", "assets"}` (all API, HTML, WAF endpoints).
  2. `2 req/s` for URLs with `#alt=...` fragment (chapter page images with fallback hosts).
  3. `5 req/s` catch-all (static assets, covers, images without `alt`).
- **Chapter refresh pacer:** `2500..5000 ms` random gap between chapter-list pages when `refreshing && !hasSitePass()` (`Comix.kt:86-97,393,569`).
- **Retries:**
  - `callApi`: 1 retry on `captcha_required` (after `passSiteCheck`), 1 retry on `key_retired`/`invalid_token` (after `onKeyRetired`), 1 retry on HTTP `502` after `5000 ms` delay (`Comix.kt:161-175,572`).
  - `fetchSitePage`: 1 retry on redirect to `/@waf/challenge` (after `passSiteCheck`) (`Comix.kt:182-186`).
  - `altHostFallback`: tries primary image host, then each host in `#alt=` with `?r=1`, `?r=2`, ... on non-2xx or `IOException` (`Comix.kt:101-126`).
  - `FollowUpInterceptor` (under Cronet): up to 20 redirects, plus OkHttp-style 408 / 503 (`Retry-After: 0`) retry (`lib/cronet/src/keiyoushi/lib/cronet/FollowUpInterceptor.kt:29-72`).

## 8. Live `curl` Check (2026-12-05, plain `curl.exe`, no browser)

1. **`GET https://comix.to/`**
   - Status: **`HTTP/1.1 200 OK`** (`Server: cloudflare`, `cf-cache-status: DYNAMIC`, `alt-svc: h3=":443"; ma=86400`).
   - Challenge: **None.** No redirect to `/@waf/challenge` and no Cloudflare 403/503 interstitial. Full HTML returned, including `<script type="module" src="/assets/build/35595e3de3c99889c1aa70/dist/main-tpi6jo-Dm1K77ZS.js" defer track></script>` (matches `SiteKeys.kt:54,69`) and a passive Cloudflare invisible JS telemetry snippet (`/cdn-cgi/challenge-platform/scripts/jsd/main.js`).
2. **`GET https://comix.to/api/v1/manga?order[score]=desc&page=1&limit=28`** (unsigned, with `Accept: application/json`, `X-Requested-With: XMLHttpRequest`, `X-Rt: 0`)
   - Status: **`HTTP/1.1 403 Forbidden`** (`Server: cloudflare`, `Content-Type: application/json`, `X-Build-Id: tpi6jo`).
   - Body: `{"message":"Missing token.","code":"missing_token"}`.
   - Challenge: **None.** Request reached the origin API cleanly and received the expected app-level refusal for missing `_`.

## 9. Conclusion: Is `reqwest` (`rustls` or `native-tls`) Enough?

**Yes, `reqwest` (either `rustls` or `native-tls`, with HTTP/2 + cookie store + gzip/deflate/brotli/zstd) is very likely enough for normal operation**, with one important caveat:
- The site sits behind Cloudflare, and Comix's Android extension already falls back to plain OkHttp (JVM/BoringSSL-less TLS) on non-Android hosts (`Cronet.kt:26-32`). Plain `curl` (no Chrome JA3/JA4) received `200 OK` on `/` and reached the origin API on `/api/v1/manga` without triggering Cloudflare or `/@waf/challenge`.
- `reqwest` with `rustls` or `native-tls` + `http2` + `cookie_store(true)` + browser-like headers (`User-Agent`, `Accept`, `Referer`, `Sec-Fetch-*`, `X-Requested-With`, `X-Rt`) will handle key bootstrap, signed API requests, decryption, and image downloads directly.
- **Caveat:** If rate limits are exceeded or IP reputation triggers Comix's own Turnstile WAF (`captcha_required` / `/@waf/challenge`), **no HTTP client alone** (neither `reqwest` nor `wreq`/`rquest`) can solve Cloudflare Turnstile; a Rust port either needs a way to accept a user-supplied `waf_pass` cookie / browser handoff, or must stay strictly within the 2 req/s + chapter-refresh pacing limits to avoid triggering it.

## 10. Semantic Traps

1. **Signing uses a custom SHA-256 IV and `+ 64` byte length offset, not standard HMAC-SHA256:** `SiteKey.compress` initializes SHA-256 state from `inner`/`outer` (32 bytes each) and encodes `bitLength = (message.size + 64) * 8` (`SiteKey.kt:57-64`). Standard `hmac::Hmac<Sha256>` will produce the wrong digest unless you implement raw SHA-256 block compression with custom IV + length offset.
2. **Canonical query sorting differs from lexicographic URL sorting:** `[]` array params are rewritten to `base[0]=v`, `base[1]=v` and sorted by `(base, nested, index)` with `nested = ""` for `[]` params, **not** by raw encoded key string (`SiteKey.kt:33-53`). Also, `/api/v1` is stripped from the path before hashing, and `_` is excluded.
3. **Decrypt with the exact `SiteKey` that signed the request:** Because `siteKeys` can be invalidated mid-flight by `noteBuild()` or `onKeyRetired()`, `callApi` returns `Pair<Response, SiteKey>` so `readApi` decrypts `x-enc: 2` with the signing key, not `siteKeys.current()` (`Comix.kt:141-156`).
4. **`/api/v1/tags/search` is NOT signed and NOT decrypted:** It calls `client.get(...)` directly, bypassing `callApi`/`readApi` (`Comix.kt:297-303`).
5. **Page image requests MUST NOT send `Referer`:** `getImageRequest` explicitly strips `Referer` (`Comix.kt:487`), and `#alt=...` is a client-side fragment used by `altHostFallback` (`Comix.kt:101-132,480-482`) — never send the fragment on the wire, and append `?r=1`, `?r=2`, ... only on fallback retries.
6. **`x-build-id` is base-36, not decimal or semver:** `isNewerBuild` compares `toLongOrNull(36)` (`SiteKeys.kt:71-75`), and `rereadFor` prevents infinite re-fetch loops if the deployed bundle still reports an older build ID (`SiteKeys.kt:44-47`).
7. **`WafVerifyRequest` requires `Origin` and charset-free `Content-Type`:** `POST /@waf/verify` relies on `BrowserHeadersInterceptor` to add `Origin: {baseUrl}` and strip `; charset=utf-8` from `application/json` (`BrowserHeaders.kt:142-145,163-167`).
8. **Chapter refresh concurrency depends on `waf_pass`:** Refreshing without `waf_pass` intentionally serializes chapter pages with a 2.5–5s jittered delay (`Comix.kt:377-393`); parallelizing without `waf_pass` is likely to trigger `captcha_required`.
