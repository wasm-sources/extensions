use ext_common::api::{SChapter, SManga, SourceError};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::Value;
use std::sync::LazyLock;
use url::Url;

const COMIC_SERIES_HEADER: &str = r#"{"@context":"https://schema.org","@type":"ComicSeries""#;

static STATUS_BADGE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#""className":"status-badge","children":"([^"]+)""#).ok());
static UPDATED_DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#""Diperbarui\s*",\s*"([^"]+)""#).ok());

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaDetails {
    pub name: String,
    #[serde(default)]
    alternate_name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    image: Option<String>,
    #[serde(default)]
    author: Option<Author>,
    #[serde(default)]
    genre: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
struct Author {
    name: String,
}

impl MangaDetails {
    #[must_use]
    pub(crate) fn to_smanga(&self, url: &str) -> SManga {
        let mut description = self.description.clone().unwrap_or_default();
        if let Some(alternate) = self
            .alternate_name
            .as_deref()
            .filter(|name| !name.trim().is_empty())
        {
            if !description.is_empty() {
                description.push_str("\n\n");
            }
            description.push_str("Nama Alternatif: ");
            description.push_str(alternate);
        }
        SManga {
            url: url.to_owned(),
            title: Some(self.name.clone()),
            description: Some(description),
            thumbnail_url: self.image.clone(),
            author: self.author.as_ref().map(|author| author.name.clone()),
            genre: self.genre.as_ref().map(|genres| genres.join(", ")),
            alt_titles: self.alternate_name.clone().into_iter().collect(),
            initialized: true,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterList {
    chapters: Vec<ChapterEntry>,
    #[serde(default)]
    source_slug: Option<String>,
}

#[derive(Deserialize)]
struct ChapterEntry {
    chapter_label: String,
    chapter_sort: f64,
}

impl ChapterList {
    #[must_use]
    pub(crate) fn to_chapters(&self, manga_url: &str) -> Vec<SChapter> {
        let slug = self.slug(manga_url);
        self.chapters
            .iter()
            .map(|entry| SChapter {
                url: format!("/detail/{slug}/chapter/{}", entry.chapter_label),
                name: format!("Chapter {}", entry.chapter_label),
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_possible_truncation,
                    reason = "SChapter.chapter_number is f32"
                )]
                chapter_number: entry.chapter_sort as f32,
                number: Some(ext_common::metadata::chapter_number_string(
                    entry.chapter_sort,
                )),
                ..SChapter::default()
            })
            .collect()
    }

    fn slug(&self, manga_url: &str) -> String {
        match &self.source_slug {
            Some(slug) => slug.clone(),
            None => manga_url
                .strip_prefix("/detail/")
                .unwrap_or(manga_url)
                .split("/chapter")
                .next()
                .unwrap_or_default()
                .to_owned(),
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct PageList {
    images: Vec<String>,
}

impl PageList {
    #[must_use]
    pub(crate) fn into_urls(self) -> Vec<String> {
        self.images
    }
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(selector) = Selector::parse("base[href]")
        && let Some(base) = doc.select(&selector).next()
        && let Some(href) = base.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

pub(crate) fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    match element.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

pub(crate) fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            out
        },
    )
}

pub(crate) fn is_comic_series(value: &Value) -> bool {
    value
        .as_object()
        .and_then(|object| object.get("@type"))
        .and_then(Value::as_str)
        == Some("ComicSeries")
}

pub(crate) fn has_html_payload(value: &Value) -> bool {
    value
        .as_object()
        .and_then(|object| object.get("dangerouslySetInnerHTML"))
        .and_then(Value::as_object)
        .and_then(|inner| inner.get("__html"))
        .and_then(Value::as_str)
        .is_some_and(|html| html.contains("ComicSeries"))
}

pub(crate) fn html_payload(value: &Value) -> Option<&str> {
    value
        .as_object()?
        .get("dangerouslySetInnerHTML")?
        .as_object()?
        .get("__html")?
        .as_str()
}

pub(crate) fn is_status_badge(value: &Value) -> bool {
    value.as_object().is_some_and(|object| {
        object.get("className").and_then(Value::as_str) == Some("status-badge")
    })
}

pub(crate) fn status_text(value: &Value) -> Option<&str> {
    value.as_object()?.get("children")?.as_str()
}

#[must_use]
pub(crate) fn updated_date(body: &str) -> Option<String> {
    UPDATED_DATE_RE
        .as_ref()?
        .captures(body)
        .and_then(|captures| captures.get(1))
        .map(|matched| matched.as_str().to_owned())
}

#[must_use]
pub(crate) fn comic_series_json(body: &str) -> Option<&str> {
    let start = body.find(COMIC_SERIES_HEADER)?;
    let bytes = body.as_bytes();
    let mut index = start + COMIC_SERIES_HEADER.len();
    let mut in_string = false;
    let mut escaped = false;
    while index < bytes.len() {
        let byte = *bytes.get(index)?;
        index += 1;
        if escaped {
            escaped = false;
            continue;
        }
        if in_string {
            match byte {
                b'\\' => escaped = true,
                b'"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'}' if ends_chunk(body, index) => return Some(&body[start..index]),
            _ => {}
        }
    }
    None
}

fn ends_chunk(body: &str, index: usize) -> bool {
    let rest = &body[index..];
    if rest.is_empty() || rest.starts_with('\r') || rest.starts_with('\n') {
        return true;
    }
    let hex_len = rest.bytes().take_while(u8::is_ascii_hexdigit).count();
    hex_len > 0 && rest[hex_len..].starts_with(':')
}

pub(crate) fn parse_status(status: &str) -> i32 {
    match status.to_lowercase().as_str() {
        "ongoing" | "hiatus" => 1,
        "tamat" | "completed" => 2,
        "drop" => 7,
        _ => 0,
    }
}

#[must_use]
pub(crate) fn status_badge_from_body(body: &str) -> Option<String> {
    STATUS_BADGE_RE
        .as_ref()?
        .captures(body)
        .and_then(|captures| captures.get(1))
        .map(|matched| matched.as_str().to_owned())
}

#[must_use]
pub(crate) fn contains_next_page(doc: &Html) -> bool {
    let Ok(selector) = Selector::parse("a") else {
        return false;
    };
    doc.select(&selector)
        .any(|element| jsoup_text(element).to_lowercase().contains("berikutnya"))
}

pub(crate) fn manga_list(doc: &Html, base: &Url) -> Result<(Vec<SManga>, bool), SourceError> {
    let card_sel = parse_selector("article.comic-card")?;
    let link_sel = parse_selector(r#"a[href*="/detail/"]"#)?;
    let heading_sel = parse_selector("h2")?;
    let image_sel = parse_selector("img")?;
    let mut mangas = Vec::new();
    for card in doc.select(&card_sel) {
        let Some(link) = card.select(&link_sel).next() else {
            continue;
        };
        let heading = card
            .select(&heading_sel)
            .next()
            .map(jsoup_text)
            .filter(|text| !text.is_empty());
        let title = heading.or_else(|| {
            link.attr("aria-label")
                .map(str::to_owned)
                .filter(|text| !text.is_empty())
        });
        let Some(title) = title else {
            continue;
        };
        let href = abs_url(base, link, "href");
        mangas.push(SManga {
            url: strip_domain(&href),
            title: Some(title),
            thumbnail_url: card
                .select(&image_sel)
                .next()
                .map(|image| abs_url(base, image, "src")),
            ..SManga::default()
        });
    }
    Ok((mangas, contains_next_page(doc)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(html: &str) -> Html {
        Html::parse_document(html)
    }

    fn base() -> Url {
        Url::parse("https://wurmz.net/semua-komik").unwrap()
    }

    #[test]
    fn cards_fall_back_to_the_link_label_when_the_heading_is_empty() {
        let html = r#"
            <article class="comic-card">
              <a href="/detail/manhwa/a" aria-label="From Label"><h2>  </h2><img src="/covers/a.webp"></a>
            </article>
            <article class="comic-card"><a href="/detail/manhwa/b"><h2>Title B</h2></a></article>
            <article class="comic-card"><a href="/other">x</a></article>"#;
        let (mangas, _) = manga_list(&doc(html), &base()).unwrap();
        assert_eq!(mangas.len(), 2);
        assert_eq!(mangas.first().unwrap().url, "/detail/manhwa/a");
        assert_eq!(mangas.first().unwrap().title.as_deref(), Some("From Label"));
        assert_eq!(
            mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://wurmz.net/covers/a.webp")
        );
        assert_eq!(mangas.get(1).unwrap().title.as_deref(), Some("Title B"));
        assert_eq!(mangas.get(1).unwrap().thumbnail_url, None);
    }

    #[test]
    fn the_next_page_link_is_matched_by_its_text() {
        assert!(contains_next_page(&doc(
            r#"<a href="?page=2">Berikutnya</a>"#
        )));
        assert!(!contains_next_page(&doc(
            r#"<a href="?page=2">Sebelumnya</a>"#
        )));
    }

    #[test]
    fn statuses_map_to_the_library_codes() {
        assert_eq!(parse_status("Ongoing"), 1);
        assert_eq!(parse_status("Tamat"), 2);
        assert_eq!(parse_status("completed"), 2);
        assert_eq!(parse_status("Drop"), 7);
        assert_eq!(parse_status("unknown"), 0);
    }

    #[test]
    fn the_comic_series_json_stops_at_the_end_of_its_chunk() {
        let body = format!(
            r#"9:["$","x",null,{{"children":1}}]
{COMIC_SERIES_HEADER},"name":"A","author":{{"@type":"Person","name":"B"}}}}2d:["$","script"]"#
        );
        let json = comic_series_json(&body).unwrap();
        assert!(json.ends_with(r#""name":"B"}}"#));
        let parsed: MangaDetails = serde_json::from_str(json).unwrap();
        assert_eq!(parsed.name, "A");
        assert!(comic_series_json("nothing here").is_none());
    }

    #[test]
    fn details_render_the_alternate_name_section() {
        let details: MangaDetails = serde_json::from_str(
            r#"{"name":"A","description":"D","alternateName":"Alt","author":{"name":"X"},"genre":["a","b"]}"#,
        )
        .unwrap();
        let manga = details.to_smanga("/detail/manhwa/a");
        assert_eq!(
            manga.description.as_deref(),
            Some("D\n\nNama Alternatif: Alt")
        );
        assert_eq!(manga.author.as_deref(), Some("X"));
        assert_eq!(manga.genre.as_deref(), Some("a, b"));
        let bare: MangaDetails =
            serde_json::from_str(r#"{"name":"A","alternateName":"Alt"}"#).unwrap();
        assert_eq!(
            bare.to_smanga("/x").description.as_deref(),
            Some("Nama Alternatif: Alt")
        );
    }

    #[test]
    fn chapters_use_the_source_slug_or_the_manga_url() {
        let list: ChapterList = serde_json::from_str(
            r#"{"sourceSlug":"manhwa/a","chapters":[{"chapter_label":"89","chapter_sort":89}]}"#,
        )
        .unwrap();
        let chapters = list.to_chapters("/detail/manhwa/zzz");
        assert_eq!(chapters.first().unwrap().url, "/detail/manhwa/a/chapter/89");
        assert_eq!(chapters.first().unwrap().name, "Chapter 89");
        assert_eq!(chapters.first().unwrap().date_upload, 0);

        let no_slug: ChapterList =
            serde_json::from_str(r#"{"chapters":[{"chapter_label":"1","chapter_sort":1.5}]}"#)
                .unwrap();
        let chapters = no_slug.to_chapters("/detail/manhwa/b/chapter/2");
        assert_eq!(chapters.first().unwrap().url, "/detail/manhwa/b/chapter/1");
        assert!((chapters.first().unwrap().chapter_number - 1.5).abs() < f32::EPSILON);
    }

    #[test]
    fn the_update_date_and_status_badge_are_read_from_the_flight_body() {
        let body =
            r#""Diperbarui ","28 Nov 2026"},"className":"status-badge","children":"Ongoing"}"#;
        assert_eq!(updated_date(body).as_deref(), Some("28 Nov 2026"));
        assert_eq!(status_badge_from_body(body).as_deref(), Some("Ongoing"));
        assert_eq!(updated_date("none"), None);
    }
}
