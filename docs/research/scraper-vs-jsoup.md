# jsoup vs Rust `scraper` — Porting Reference for `hentaifox` & `galleryadults`

- **Repo jsoup version**: `org.jsoup:jsoup:1.22.2` (`gradle/libs.versions.toml:36`)
- **Target Rust crate**: `scraper = "0.29.0"` (docs.rs: <https://docs.rs/scraper/0.29.0/scraper/>; repo: <https://github.com/rust-scraper/scraper>), built on `html5ever` and Servo's `selectors` crate.
- **Scope**: Every jsoup API, CSS selector, `keiyoushi.utils` helper, and regex used by `src/all/hentaifox`, `lib-multisrc/galleryadults`, and `core/src/main/kotlin/keiyoushi/utils/Jsoup.kt`.

---

## 1. Inventory of jsoup APIs & Rust `scraper` Equivalents

| jsoup API / Helper | Repo Call Sites | `scraper 0.29.0` Equivalent | Output-Changing Behaviour Differences |
|---|---|---|---|
| `Response.asJsoup()` -> `Jsoup.parse(InputStream, null, baseUri)` | `core/src/main/kotlin/keiyoushi/utils/Jsoup.kt:11-17`; `HentaiFox.kt:154`; `GalleryAdults.kt:91,120,147,170,413,462,475,619,704,761,790` | `Html::parse_document(&body_str)` (<https://docs.rs/scraper/0.29.0/scraper/html/struct.Html.html#method.parse_document>) + store `base_url: url::Url` separately | `Jsoup.parse(stream, null, baseUri)` sniffs BOM and `<meta charset>` from raw bytes and stores `baseUri` (and honors `<base href>`) on `Document` (<https://jsoup.org/apidocs/org/jsoup/Jsoup.html>). `scraper::Html::parse_document` takes `&str` (UTF-8 already decoded by HTTP client, e.g. `reqwest`) and **does not store a base URL** or process `<base href>`. |
| `Document.select(css)` / `Element.select(css)` -> `Elements` | `HentaiFox.kt:116,156`; `GalleryAdults.kt:95,124,409,418,463,506,510,567,577,694,705,738,774,776` | `doc.select(&Selector::parse(css)?)` / `el.select(&sel)` (<https://docs.rs/scraper/0.29.0/scraper/element_ref/struct.ElementRef.html#method.select>) | `Selector::parse` returns `Result<Selector, SelectorErrorKind>` (compile-time/once via `LazyLock`); jsoup parses selector strings per call and throws `SelectorParseException` on invalid syntax. `ElementRef::select` searches **strictly descendants**; jsoup `Element.select` matches the **receiver element itself** too if it matches the selector (<https://jsoup.org/apidocs/org/jsoup/nodes/Element.html#select(java.lang.String)>). |
| `Document.selectFirst(css)` / `Element.selectFirst(css)` -> `Element?` | `HentaiFox.kt:67,107,109,111`; `GalleryAdults.kt:66,72,74,98,127,417,485,497,542,546,554,608,696,707,763` | `el.select(&sel).next() -> Option<ElementRef>` | Both return `null`/`None` when no element matches. Same self-matching difference as `select`: jsoup checks `this` first; `scraper` only checks descendants. Watch `!!` in `GalleryAdults.kt:485` (`selectFirst(".gallery_top")!!`) -> return `Err` instead of panicking in Rust. |
| `Elements.first()` / `Elements.isNotEmpty()` | `GalleryAdults.kt:409,744` | `iter.next()` (`Option<ElementRef>`) / `iter.next().is_some()` | Direct match. |
| `Element.text()` | `GalleryAdults.kt:66` (used by `mangaTitle`, `getInfoFullTitle`) | `el.text().collect::<String>()` (<https://docs.rs/scraper/0.29.0/scraper/element_ref/struct.ElementRef.html#method.text>) + manual normalization | **Major difference**: jsoup collapses/normalizes whitespace and trims leading/trailing whitespace; `scraper` yields raw text nodes verbatim. See Section 3.1. |
| `Elements.text()` | `GalleryAdults.kt:510,776` (`it.select(".split_tag").text()`, `it.select(".list_tag, .tag_name").text()`) | Join normalized `el.text()` of each matched element with `" "` | jsoup `Elements.text()` joins each element's normalized `text()` with a single space `" "` (<https://jsoup.org/apidocs/org/jsoup/select/Elements.html#text()>); returns `""` if empty. |
| `Element.ownText()` | `HentaiFox.kt:67`; `GalleryAdults.kt:501,542,547` | Filter `el.children()` for `Node::Text(t)` + normalize whitespace | `scraper` has no `ownText()` method. See Section 3.2. |
| `Element.attr(key)` | `HentaiFox.kt:52,107`; `GalleryAdults.kt:777` | `el.attr(key).unwrap_or("")` (<https://docs.rs/scraper/0.29.0/scraper/element_ref/struct.ElementRef.html#method.attr>) | jsoup returns `""` (empty `String`) when an attribute is missing and matches attribute keys **case-insensitively** (<https://jsoup.org/apidocs/org/jsoup/nodes/Node.html#attr(java.lang.String)>). `scraper` returns `Option<&str>` (`None` when missing); `html5ever` lowercases HTML attribute names during parsing, so pass lowercase keys. |
| `Elements.attr(key)` | `HentaiFox.kt:116`; `GalleryAdults.kt:567,577` | `doc.select(&sel).find_map(\|e\| e.attr(key)).unwrap_or("")` | jsoup `Elements.attr(key)` returns the attribute value from the **first element in the list that has that attribute** (not just `.first()`), or `""` (<https://jsoup.org/apidocs/org/jsoup/select/Elements.html#attr(java.lang.String)>). |
| `Element.hasAttr(key)` | `GalleryAdultsUtils.kt:22-25` | `el.attr(key).is_some()` | jsoup `hasAttr` also supports `"abs:"` prefix (not used here); for normal attributes `el.attr(key).is_some()` is equivalent. |
| `Element.absUrl(key)` / `Element.attr("abs:href")` | `HentaiFox.kt:109`; `GalleryAdults.kt:72`; `GalleryAdultsUtils.kt:22-26` | `base_url.join(val)` via `url` crate (<https://docs.rs/url/latest/url/struct.Url.html#method.join>) | `scraper` has no URL resolution. See Section 3.3 for edge cases (`srcset`, empty attrs, `<base href>`, invalid URLs). |
| `Element.data()` | `GalleryAdults.kt:608` (`selectFirst("script:containsData(parseJSON)")?.data()`) | `el.text().collect::<String>()` on `<script>` | In jsoup, `<script>`/`<style>` contents are `DataNode`s (not `TextNode`s), so `script.text()` is `""` and `script.data()` returns raw script text (<https://jsoup.org/apidocs/org/jsoup/nodes/Element.html#data()>). In `html5ever`/`scraper`, `<script>` content is stored as a `Node::Text` child (raw text state, no entity decoding), so `el.text().collect::<String>()` returns the script body. |

---

## 2. Inventory of CSS Selectors & `scraper` Compatibility

All selectors in `HentaiFox.kt` and `GalleryAdults.kt`:

| Selector | Source | Valid in `scraper 0.29.0`? | Notes / Rust Replacement |
|---|---|---|---|
| `div.item` | `HentaiFox.kt:105` | Yes | Standard tag + class. |
| `img`, `a`, `h1` | `HentaiFox.kt:107,109,111`; `GalleryAdults.kt:154,489,544,696,705,707` | Yes | Standard type selectors. |
| `[name=csrf-token]` | `HentaiFox.kt:116`; `GalleryAdults.kt:577` | Yes | Unquoted CSS ident value is valid in CSS Selectors. |
| `ul.${tag.lowercase()} a` | `HentaiFox.kt:65` (`tags`, `artists`, `groups`, `parodies`, `characters`, `languages`, `categories`, `category`) | Yes | Standard descendant combinator. |
| `.caption`, `.gallery_top`, `.uploaded`, `.split_tag`, `.gallery_thumb` | `GalleryAdults.kt:60,483,510,546,594` | Yes | Standard class selectors. |
| `.inner_thumb a`, `.inner_thumb img`, `.cover img`, `.gallery_thumb a`, `.gallery_thumb img` | `GalleryAdults.kt:72,74,497,694,738` | Yes | Standard descendant combinators. |
| `div.thumb`, `a.tag_btn` | `GalleryAdults.kt:102,774` | Yes | Standard tag + class. |
| `.pagination li.active + li:not(.disabled), a[rel='next']` | `GalleryAdults.kt:110` | Yes | Adjacent sibling `+`, `:not(.disabled)`, selector list `,`, attribute `[rel='next']` are all standard CSS Selectors Level 3/4 supported by Servo `selectors`. |
| `input[value=Login]` | `GalleryAdults.kt:409` | Yes | Case-sensitive attribute equality in both jsoup and `scraper`. |
| `h1 + h2, .subtitle` | `GalleryAdults.kt:542` | Yes | Standard adjacent sibling + selector list. |
| `input[id=$string]` | `GalleryAdults.kt:567` (`gallery_id`, `load_id`, `load_dir`, `load_pages`, `load_server`) | Yes | Standard attribute selector (prefer `#gallery_id` or `input[id="gallery_id"]` if `$string` could ever start with a digit). |
| `img#gimg, img#fimg, img#readerImg` | `GalleryAdults.kt:763` | Yes | Standard ID selectors. |
| `.list_tag, .tag_name` | `GalleryAdults.kt:776` | Yes | Standard selector list. |
| `.pages:contains(Posted:)` | `HentaiFox.kt:67` | **NO** (jsoup-only) | `Selector::parse` returns `Err`. Replace with `doc.select(&sel_pages).find(\|el\| normalized_text(el).to_lowercase().contains("posted:"))`. See Section 3.4. |
| `script:containsData(parseJSON)` | `GalleryAdults.kt:608` | **NO** (jsoup-only) | `Selector::parse` returns `Err`. Replace with `doc.select(&sel_script).find(\|el\| el.text().collect::<String>().to_lowercase().contains("parsejson"))`. See Section 3.4. |

---

## 3. Behaviour Differences That Change Output

### 3.1 `Element.text()` Whitespace Normalization vs `scraper` `ElementRef::text()`
- **jsoup** (`org.jsoup.nodes.Element#text()`, <https://jsoup.org/apidocs/org/jsoup/nodes/Element.html#text()>, impl in `Element.java` via `NodeTraversor` + `StringUtil.appendNormalisedWhitespace`):
  - Collapses any run of whitespace (`' '`, `'\t'`, `'\n'`, `'\r'`, `'\f'`) into a single ASCII space `' '` (outside `<pre>`).
  - Inserts a space between adjacent block elements (e.g. `<p>A</p><p>B</p>` -> `"A B"`).
  - Trims leading and trailing whitespace.
- **`scraper`** (`ElementRef::text()`, <https://docs.rs/scraper/0.29.0/scraper/element_ref/struct.ElementRef.html#method.text>):
  - Yields raw `&str` slices of every descendant `Node::Text` verbatim, with all newlines, tabs, indentation, and leading/trailing spaces intact.
  - `<p>A</p><p>B</p>` collected directly yields `"AB"` (no space inserted).
- **Impact**: `GalleryAdults.kt:66` (`mangaFullTitle`), `GalleryAdults.kt:510` (`.split_tag`), `GalleryAdults.kt:776` (`.list_tag, .tag_name`) will retain raw `\n`/`\t`/extra spaces if `el.text().collect::<String>()` is used directly.
- **Fix**: Write a small `jsoup_text(el: ElementRef) -> String` helper that collapses whitespace runs to `' '` and trims (and inserts a space between block-level siblings if needed).

### 3.2 `Element.ownText()`
- **jsoup** (`org.jsoup.nodes.Element#ownText()`, <https://jsoup.org/apidocs/org/jsoup/nodes/Element.html#ownText()>):
  - Concatenates only **direct** `TextNode` children of the element (plus `" "` for direct `<br>` children), normalizes whitespace, and trims.
  - Example: `<span class="pages">Posted: <span>2 days ago</span></span>` -> `ownText()` is `"Posted:"`, whereas `text()` is `"Posted: 2 days ago"`.
  - Used in `HentaiFox.kt:67` (`.pages:contains(Posted:)`), `GalleryAdults.kt:501` (`infoTagName()` — skips child `<span class="split_tag">` / count badges inside `<a>`), `GalleryAdults.kt:542` (`getInfoAlternativeTitle`), `GalleryAdults.kt:547` (`getTime`).
- **`scraper`**: No `own_text()` method.
- **Fix**:
  ```rust
  use scraper::{ElementRef, Node};

  fn own_text(el: ElementRef<'_>) -> String {
      let raw: String = el
          .children()
          .filter_map(|child| match child.value() {
              Node::Text(t) => Some(t.text.as_ref()),
              Node::Element(e) if e.name() == "br" => Some(" "),
              _ => None,
          })
          .collect();
      raw.split_whitespace().collect::<Vec<_>>().join(" ")
  }
  ```

### 3.3 `attr` vs `absUrl` (URL Resolution)
- **jsoup** (`org.jsoup.nodes.Node#absUrl(String)`, <https://jsoup.org/apidocs/org/jsoup/nodes/Node.html#absUrl(java.lang.String)>):
  - `attr("abs:href")` delegates to `absUrl("href")`.
  - Resolves against `document.baseUri()` (which respects `<base href="...">` if present, otherwise the `baseUri` passed to `Jsoup.parse`, i.e. `response.request.url.toString()` in `core/src/main/kotlin/keiyoushi/utils/Jsoup.kt:15`).
  - Returns `""` (empty string, never throws) if the attribute is missing, empty, or cannot be resolved to a valid URL.
- **`scraper`**: Stores raw attribute strings only; no `base_uri` or `abs_url`.
- **Fix**: Use `url::Url::join` (<https://docs.rs/url/latest/url/struct.Url.html#method.join>) against the final response URL (after redirects), honoring `<base href>` if present:
  ```rust
  fn abs_url(base: &url::Url, el: ElementRef<'_>, attr: &str) -> String {
      match el.attr(attr).map(str::trim) {
          Some(v) if !v.is_empty() => base.join(v).map(|u| u.into()).unwrap_or_default(),
          _ => String::new(),
      }
  }
  ```
- **Edge case in `GalleryAdultsUtils.kt:25`**: `absUrl("srcset").substringBefore(" ")` — jsoup resolves the entire `srcset` string (e.g. `"/img.jpg 2x"`) against `baseUri` and then strips after `" "`. In Rust, `url::Url::join("/img.jpg 2x")` percent-encodes the space (`%202x`), so **split `srcset` on whitespace *before* calling `base.join(...)`**!

### 3.4 `:contains`, `:containsData`, `:has`, and jsoup-only Pseudo-Selectors
- jsoup implements jQuery-style extensions in `org.jsoup.select.QueryParser` (<https://jsoup.org/apidocs/org/jsoup/select/Selector.html>): `:contains(text)` (case-insensitive substring on `el.text()`), `:containsOwn(text)`, `:containsData(data)` (case-insensitive substring on `el.data()`), `:has(selector)`, `:matches(regex)`, `:eq(n)`, `:gt(n)`, `:lt(n)`.
- `scraper 0.29.0` uses Servo's `selectors` crate, which only implements standard CSS selectors. Passing `:contains(...)`, `:containsData(...)`, or unsupported relational `:has(...)` to `Selector::parse` returns `Err(SelectorErrorKind)` (<https://docs.rs/scraper/0.29.0/scraper/selector/struct.Selector.html#method.parse>).
- **Required replacements**:
  1. `HentaiFox.kt:67` — `.pages:contains(Posted:)`:
     Select `.pages`, then `.find(|el| jsoup_text(*el).to_lowercase().contains("posted:"))`.
  2. `GalleryAdults.kt:608` — `script:containsData(parseJSON)`:
     Select `script`, then `.find(|el| el.text().collect::<String>().to_lowercase().contains("parsejson"))`.
  3. General `:has(sub)` (if ever added): select outer elements, then `.filter(|el| el.select(&sub_sel).next().is_some())`.

### 3.5 HTML Entity Decoding
- **jsoup**: Decodes HTML5 named and numeric character references in both text nodes and attribute values during tokenization (`org.jsoup.nodes.Entities`, <https://jsoup.org/apidocs/org/jsoup/nodes/Entities.html>), while leaving `<script>`/`<style>` (`DataNode`) undecoded.
- **`scraper`**: Uses `html5ever` (WHATWG HTML5 spec-compliant tokenizer), which also decodes HTML5 named/numeric entities in text nodes and attribute values and leaves `<script>`/`<style>` raw.
- **Difference**: Minor edge cases only — malformed/unterminated entities in attributes (e.g. `?a=1&copy=2` vs `?a=1&copy;=2`) follow strict WHATWG rules in `html5ever`; jsoup has historically had slight divergences on legacy/ambiguous entities. No extra unescaping step is needed in `scraper` for normal text or attributes.

### 3.6 `selectFirst` on Missing Elements
- **jsoup**: `selectFirst(css)` returns `null` (`Element?` in Kotlin). Callers handle it with `?.` (`HentaiFox.kt:67,107,109,111`; `GalleryAdults.kt:66,72,74,497,542,546,554,608,696,707,763`), `!= null` (`GalleryAdults.kt:98,127,417`), or non-null assertion `!!` (`GalleryAdults.kt:485`, throws `NullPointerException` if `.gallery_top` is missing).
- **`scraper`**: `doc.select(&sel).next()` returns `Option<ElementRef>`. Map `?.` to `Option` combinators and `!!` to `ok_or_else(...)` returning `Result` instead of `.unwrap()`.

### 3.7 `Regex` in `HentaiFox.kt:88` (and `GalleryAdultsUtils.kt:11`) — `java.util.regex` vs Rust `regex`
- **`HentaiFox.kt:88`**:
  ```kotlin
  val regexSpecialCharacters = Regex("""[^a-zA-Z0-9"]+(?=[a-zA-Z0-9"])""")
  it.trim().replace(regexSpecialCharacters, "+")
  ```
  - Uses a **positive lookahead** `(?=[a-zA-Z0-9"])`.
  - **Rust `regex` crate does NOT support lookahead or lookbehind** (by design, to guarantee $O(n)$ linear-time execution; <https://docs.rs/regex/latest/regex/#syntax>). `regex::Regex::new` will return `Err(Syntax)`!
  - **Workaround without extra crates** (using standard `regex` crate): capture the trailing character instead of lookahead:
    ```rust
    let re = regex::Regex::new(r#"[^a-zA-Z0-9"]+([a-zA-Z0-9"])"#).unwrap();
    // replace_all(s.trim(), "+$1")
    ```
    *Verify equivalence*: Because `[^a-zA-Z0-9"]+` and `[a-zA-Z0-9"]` are disjoint character classes, consuming the 1 trailing char and re-emitting `$1` can never overlap the next match of `[^a-zA-Z0-9"]+`. Output is 100% identical to the lookahead version.
- **`GalleryAdultsUtils.kt:11`** (also uses lookaround):
  ```kotlin
  val regexSpaceNotAfterComma = Regex("""(?<!,)\s+""")
  ```
  - Uses a **negative lookbehind** `(?<!,)`, also unsupported by `regex`.
  - **Fix**: Either use `fancy-regex` (<https://docs.rs/fancy-regex/latest/fancy_regex/>) or split on `','`, trim leading spaces after commas, and replace `\s+` with `"+"` in each segment.
- **Other regexes** (`GalleryAdults.kt:70` `shortenTitleRegex`, `GalleryAdultsUtils.kt:14,16-19`):
  - Standard syntax, supported by Rust `regex` crate. Note one subtle `java.util.regex` vs Rust `regex` difference: `\d` and `\D` in `java.util.regex` (without `UNICODE_CHARACTER_CLASS`) match ASCII `[0-9]` only, whereas in Rust `regex` `\d` matches Unicode digits (`\p{Nd}`) unless `(?-u:\d)` or `[0-9]` is used (<https://docs.rs/regex/latest/regex/#unicode>).

---

## 4. Semantic Traps

1. **`Element.text()` vs `ElementRef::text()` whitespace**: `scraper` does not collapse whitespace or trim. Titles (`GalleryAdults.kt:66`) and tags (`GalleryAdults.kt:510,776`) will have embedded `\n`, `\t`, and extra spaces unless normalized.
2. **No `ownText()` in `scraper`**: Collecting `el.text()` instead of direct `Node::Text` children on `HentaiFox.kt:67` (`.pages:contains(Posted:)`) or `GalleryAdults.kt:501` (`infoTagName()`) will pull in child badge/count text and corrupt date parsing and tag names.
3. **jsoup `Element.select` matches self; `scraper` `ElementRef::select` matches descendants only**: If a selector can match the receiver node itself, `scraper` will silently miss it.
4. **jsoup `Elements.attr(key)` scans for first element *having* the attribute**: `HentaiFox.kt:116` and `GalleryAdults.kt:567,577` call `select(...).attr(...)` on `Elements`, not `Element`. Using `.next().and_then(|e| e.attr(key))` differs if the first matched element lacks the attribute but a later one has it; use `.find_map(|e| e.attr(key))`.
5. **jsoup `srcset` + `absUrl` ordering (`GalleryAdultsUtils.kt:25`)**: `url::Url::join` on a raw `srcset` with width/density descriptors (`"/a.jpg 2x"`) percent-encodes the space into `%202x`. Split on whitespace *before* resolving against `base_url`.
6. **Base URL after redirects & `<base href>`**: `Response.asJsoup()` passes `response.request.url` (post-redirect final URL) to jsoup, and jsoup honors `<base href>`. `scraper` ignores both; pass the final `reqwest::Response::url()` (overridden by `<base href>` if present) into your `abs_url` helper.
7. **jsoup-only pseudo-selectors crash `Selector::parse`**: `.pages:contains(Posted:)` (`HentaiFox.kt:67`) and `script:containsData(parseJSON)` (`GalleryAdults.kt:608`) fail to parse in `scraper` and must be rewritten as Rust iterator `.find(...)` filters (remembering jsoup's case-insensitive matching).
8. **`<script>` content is `data()` in jsoup, `text()` in `scraper`**: In jsoup `script.text()` is always `""`; in `scraper` `script.text().collect::<String>()` returns the raw JS source.
9. **Lookahead/lookbehind panics/errors in Rust `regex`**: `HentaiFox.kt:88` (`(?=...)`) and `GalleryAdultsUtils.kt:11` (`(?<!...)`) fail to compile in the `regex` crate. Rewrite `HentaiFox.kt:88` with a capture group (`+$1`) or use `fancy-regex`.
10. **Unicode `\d` in Rust `regex`**: Rust's `\d` matches non-ASCII Unicode digits by default, unlike JVM `java.util.regex`. Use `[0-9]` or `(?-u)` when porting `GalleryAdultsUtils.kt:16-19`.
