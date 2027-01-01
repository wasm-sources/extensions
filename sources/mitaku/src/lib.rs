#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = std::sync::Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mitaku.net";
const SOURCE_ID: i64 = 7_541_045_796_029_140_694;
const POST_SELECTOR: &str = "div.article-container article";
const NEXT_PAGE_SELECTOR: &str = "div.wp-pagenavi a.page.larger";
const PAGE_SELECTOR: &str = "a.msacwl-img-link";
const NON_POST_PREFIXES: &[&str] = &["category", "tag", "search", "page"];

const CATEGORY_POSITION: i32 = 2;
const TAG_POSITION: i32 = 3;

const CATEGORIES: &[(&str, &str)] = &[
    ("Any", ""),
    ("Ero Cosplay", "ero-cosplay"),
    ("Nude", "nude"),
    ("Sexy Set", "sexy-set"),
    ("Online Video", "online-video"),
];

pub struct Mitaku {
    info: SourceInfo,
    net: Net,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn elements_join<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> String {
    elements.map(jsoup_text).collect::<Vec<_>>().join(", ")
}

fn resolve_url(base: &Url, raw: &str) -> String {
    let value = raw.trim();
    if value.starts_with("//") {
        return format!("{}:{value}", base.scheme());
    }
    if let Some((scheme, _)) = value.split_once(':')
        && !scheme.is_empty()
        && scheme
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'))
    {
        return value.to_owned();
    }
    let mut origin = format!(
        "{}://{}",
        base.scheme(),
        base.host_str().unwrap_or_default()
    );
    if let Some(port) = base.port() {
        origin.push(':');
        origin.push_str(&port.to_string());
    }
    if value.starts_with('/') {
        return format!("{origin}{value}");
    }
    let path = base.path();
    let directory = path
        .rsplit_once('/')
        .map_or("/", |(directory, _)| directory);
    format!("{origin}{directory}/{value}")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    match element.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => resolve_url(base, value),
        _ => String::new(),
    }
}

fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(base_selector) = Selector::parse("base[href]")
        && let Some(base_element) = doc.select(&base_selector).next()
        && let Some(href) = base_element.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn strip_domain(url: &Url) -> String {
    let mut out = url.path().to_owned();
    if let Some(query) = url.query() {
        out.push('?');
        out.push_str(query);
    }
    if let Some(fragment) = url.fragment() {
        out.push('#');
        out.push_str(fragment);
    }
    out
}

fn percent_encode(out: &mut String, ch: char) {
    let mut buffer = [0u8; 4];
    for byte in ch.encode_utf8(&mut buffer).as_bytes() {
        let _formatted = std::fmt::Write::write_fmt(out, format_args!("%{byte:02X}"));
    }
}

fn query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '"' | '#' | '<' | '>' | '&' | '=' | '%' => percent_encode(&mut out, ch),
            ch if ch.is_whitespace() || (u32::from(ch)) < 0x20 || ch == '\u{7f}' => {
                percent_encode(&mut out, ch);
            }
            ch => out.push(ch),
        }
    }
    out
}

fn is_manga_or_chapter_path(url: &Url) -> bool {
    let segments: Vec<&str> = url
        .path_segments()
        .map_or_default(|segments| segments.filter(|segment| !segment.is_empty()).collect());
    if segments.is_empty() {
        return false;
    }
    if segments
        .first()
        .is_some_and(|first| NON_POST_PREFIXES.contains(first))
    {
        return false;
    }
    segments.len() >= 2
}

fn tag_uri_part(state: &str) -> String {
    state
        .trim()
        .to_lowercase()
        .split(' ')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

fn category_value(filters: &[FilterChange]) -> Option<String> {
    let state = filters
        .iter()
        .find(|change| change.position == CATEGORY_POSITION)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    CATEGORIES
        .get(state)
        .map(|(_, value)| (*value).to_owned())
        .filter(|value| !value.is_empty())
}

fn tag_value(filters: &[FilterChange]) -> String {
    filters
        .iter()
        .find(|change| change.position == TAG_POSITION)
        .and_then(|change| change.text_state.clone())
        .unwrap_or_default()
}

fn parse_mangas_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let posts = selector(POST_SELECTOR)?;
    let mangas = doc
        .select(&posts)
        .map(|element| manga_from_element(element, base))
        .collect::<Result<Vec<_>, _>>()?;
    let next = selector(NEXT_PAGE_SELECTOR)?;
    let has_next_page = doc.select(&next).next().is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn manga_from_element(element: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link_selector = selector("a")?;
    let link = element
        .select(&link_selector)
        .next()
        .map(|link| abs_url(base, link, "href"))
        .ok_or_else(|| SourceError::Other("Post URL not found".to_owned()))?;
    let parsed = Url::parse(&link)
        .map_err(|_error| SourceError::Other(format!("Invalid post URL: {link}")))?;
    let title = element
        .select(&link_selector)
        .next()
        .map(|link| link.attr("title").unwrap_or_default().to_owned())
        .filter(|title| !title.trim().is_empty())
        .or_else(|| {
            let headings = selector("h1, h2, h3").ok()?;
            element
                .select(&headings)
                .next()
                .map(jsoup_text)
                .filter(|title| !title.is_empty())
        })
        .ok_or_else(|| SourceError::Other("Title is mandatory".to_owned()))?;
    let thumbnail = selector("img")
        .ok()
        .and_then(|image| element.select(&image).next())
        .map(|image| abs_url(base, image, "src"));
    Ok(SManga {
        url: parsed.path().to_owned(),
        title: Some(title),
        thumbnail_url: thumbnail,
        ..SManga::default()
    })
}

fn parse_manga_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let article_selector = selector("article")?;
    let article = doc
        .select(&article_selector)
        .next()
        .ok_or_else(|| SourceError::Other("Post details not found".to_owned()))?;
    let heading_selector = selector("h1")?;
    let title = article
        .select(&heading_selector)
        .next()
        .map(jsoup_text)
        .filter(|title| !title.trim().is_empty())
        .ok_or_else(|| SourceError::Other("Title is mandatory".to_owned()))?;
    let category_selector = selector("span.cat-links a")?;
    let category_genres = elements_join(article.select(&category_selector));
    let tag_selector = selector("span.tag-links a")?;
    let tag_genres = elements_join(article.select(&tag_selector));
    let genre = [category_genres, tag_genres]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    let og_sel = selector(r#"meta[property="og:image"]"#)?;
    let thumbnail_url = doc
        .select(&og_sel)
        .next()
        .and_then(|el| el.value().attr("content"))
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    let p_sel = selector(".entry-content > p")?;
    let info_lines: Vec<Vec<String>> = article
        .select(&p_sel)
        .map(|p| {
            jsoup_text(p)
                .splitn(2, ':')
                .map(|part| part.trim().to_owned())
                .collect()
        })
        .collect();
    let author = info_lines
        .iter()
        .find(|line| line.first().map(String::as_str) == Some("Cosplayer"))
        .and_then(|line| line.get(1))
        .cloned();
    let mut sections: Vec<String> = Vec::new();
    let mut section: Vec<String> = Vec::new();
    for line in &info_lines {
        match line.as_slice() {
            [text] if text.is_empty() => {
                if !section.is_empty() {
                    sections.push(section.join("\n"));
                    section.clear();
                }
            }
            [text] => section.push(ext_common::markdown::escape_markdown(text)),
            [label, value, ..]
                if !matches!(label.as_str(), "Password Download" | "Ouo") && !value.is_empty() =>
            {
                section.push(format!(
                    "**{}:** {}",
                    ext_common::markdown::escape_markdown(label),
                    ext_common::markdown::escape_markdown(value)
                ));
            }
            _ => {}
        }
    }
    if !section.is_empty() {
        sections.push(section.join("\n"));
    }
    let description = (!sections.is_empty()).then(|| sections.join("\n\n---\n\n"));
    Ok(SManga {
        url: strip_domain(base),
        title: Some(title),
        thumbnail_url,
        author,
        description,
        genre: Some(genre),
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let title_selector = selector("article h1")?;
    let title = doc
        .select(&title_selector)
        .next()
        .map_or_default(jsoup_text);
    let name = if title.ends_with("(Video)") {
        "This post is video-only, watch it in WebView".to_owned()
    } else {
        "Gallery".to_owned()
    };
    let date_selector = selector(".entry-date")?;
    let date = doc
        .select(&date_selector)
        .next()
        .and_then(|element| element.attr("datetime"))
        .map(str::trim)
        .map_or(0, parse_instant);
    Ok(vec![SChapter {
        url: strip_domain(base),
        name,
        chapter_number: 1.0,
        date_upload: date,
        scanlator: None,
        memo: Map::new(),
        ..Default::default()
    }])
}

fn parse_instant(value: &str) -> i64 {
    if let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(value) {
        return parsed.timestamp_millis();
    }
    if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f") {
        return naive.and_utc().timestamp_millis();
    }
    0
}

impl Mitaku {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Mitaku".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Mitaku ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[async_trait]
impl Source for Mitaku {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "NOTE: Only one tag search".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Category".to_owned(),
                values: CATEGORIES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Text {
                name: "Tag".to_owned(),
                default: String::new(),
            },
        ])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/page/{page}")).await?;
        parse_mangas_page(&doc, &base)
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = if query.trim().is_empty() {
            if let Some(category) = category_value(filters) {
                format!("{BASE_URL}/category/{category}/page/{page}")
            } else {
                let tag = tag_uri_part(&tag_value(filters));
                if tag.is_empty() {
                    return self.popular(page).await;
                }
                format!("{BASE_URL}/tag/{tag}/page/{page}")
            }
        } else {
            format!("{BASE_URL}/page/{page}?s={}", query_encode(query.trim()))
        };
        let (doc, base) = self.get_doc(&url).await?;
        if is_manga_or_chapter_path(&base) {
            return Ok(MangasPage {
                mangas: vec![parse_manga_details(&doc, &base)?],
                has_next_page: false,
            });
        }
        parse_mangas_page(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        Ok(MangaUpdate {
            manga: parse_manga_details(&doc, &base)?,
            chapters: parse_chapters(&doc, &base)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let links = selector(PAGE_SELECTOR)?;
        let pages: Vec<Page> = doc
            .select(&links)
            .enumerate()
            .filter_map(|(index, element)| {
                let data = abs_url(&base, element, "data-mfp-src");
                let image_url = if data.is_empty() {
                    abs_url(&base, element, "href")
                } else {
                    data
                };
                if image_url.is_empty() {
                    return None;
                }
                Some(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                })
            })
            .collect();
        Ok(pages)
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .as_deref()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
        let fetched = self.fetch_to_file(url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::{is_manga_or_chapter_path, parse_instant, query_encode, tag_uri_part};
    use url::Url;

    #[test]
    fn tag_part_joins_words_with_dashes() {
        assert_eq!(tag_uri_part("  Blue Archive  "), "blue-archive");
        assert_eq!(tag_uri_part(""), "");
    }

    #[test]
    fn query_encoding_keeps_spaces_as_percent_20() {
        assert_eq!(query_encode("blue archive"), "blue%20archive");
        assert_eq!(query_encode("a&b"), "a%26b");
        assert_eq!(query_encode("ネップ"), "ネップ");
    }

    #[test]
    fn post_paths_need_two_segments() {
        let post = Url::parse("https://mitaku.net/ero-cosplay/post/").unwrap();
        assert!(is_manga_or_chapter_path(&post));
        let category = Url::parse("https://mitaku.net/category/ero-cosplay/page/1").unwrap();
        assert!(!is_manga_or_chapter_path(&category));
        let root = Url::parse("https://mitaku.net/").unwrap();
        assert!(!is_manga_or_chapter_path(&root));
    }

    #[test]
    fn instants_parse_offsets() {
        assert_eq!(
            parse_instant("2026-12-06T14:50:00-03:00"),
            1_796_579_400_000
        );
        assert_eq!(parse_instant("not a date"), 0);
    }
}
