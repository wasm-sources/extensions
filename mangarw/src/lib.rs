#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangarw.com";
const SOURCE_ID: i64 = 7_145_934_117_309_913_101;
const NAME: &str = "Manga Rw";

pub struct MangaRw {
    info: SourceInfo,
    net: Net,
}

impl MangaRw {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    append_text(element, &mut raw);
    raw.split(is_html_space)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_html_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\r' | '\n' | '\u{c}' | '\u{a0}')
}

fn append_text(element: ElementRef<'_>, text: &mut String) {
    for node in element.children() {
        match node.value() {
            Node::Text(node) => text.push_str(&node.text),
            Node::Element(tag) if !matches!(tag.name(), "script" | "style") => {
                let block = is_block(tag.name()) || tag.name() == "br";
                if block {
                    text.push(' ');
                }
                if let Some(child) = ElementRef::wrap(node) {
                    append_text(child, text);
                }
                if block {
                    text.push(' ');
                }
            }
            _ => {}
        }
    }
}

fn is_block(tag: &str) -> bool {
    matches!(
        tag,
        "html"
            | "head"
            | "body"
            | "frameset"
            | "script"
            | "noscript"
            | "style"
            | "meta"
            | "link"
            | "title"
            | "frame"
            | "noframes"
            | "section"
            | "nav"
            | "aside"
            | "hgroup"
            | "header"
            | "footer"
            | "p"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "ul"
            | "ol"
            | "pre"
            | "div"
            | "blockquote"
            | "hr"
            | "address"
            | "figure"
            | "figcaption"
            | "form"
            | "fieldset"
            | "ins"
            | "del"
            | "dl"
            | "dt"
            | "dd"
            | "li"
            | "table"
            | "caption"
            | "thead"
            | "tfoot"
            | "tbody"
            | "colgroup"
            | "col"
            | "tr"
            | "th"
            | "td"
            | "video"
            | "audio"
            | "canvas"
            | "details"
            | "menu"
            | "plaintext"
            | "template"
            | "article"
            | "main"
            | "svg"
            | "math"
            | "center"
            | "dir"
            | "applet"
            | "marquee"
            | "summary"
    )
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn next_page(request_url: &str) -> i32 {
    Url::parse(request_url)
        .ok()
        .and_then(|url| {
            url.query_pairs()
                .find(|(key, _)| key == "page")
                .and_then(|(_, value)| value.parse::<i32>().ok())
        })
        .unwrap_or(1)
        + 1
}

fn parse_manga_list(doc: &Html, request_url: &str) -> Result<MangasPage, SourceError> {
    let link_selector = selector("a[href^='/manga/']")?;
    let url_pattern = regex::Regex::new(r"^/manga/[^/]+/[0-9]+$")
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let image_selector = selector("img")?;
    let mut seen = HashSet::new();
    let mut mangas = Vec::new();
    for element in doc.select(&link_selector) {
        let href = element.attr("href").unwrap_or_default();
        if !url_pattern.is_match(href) || !seen.insert(href.to_owned()) {
            continue;
        }
        let title = element
            .attr("title")
            .filter(|title| !title.is_empty())
            .map_or_else(|| jsoup_text(element), str::to_owned);
        let thumbnail_url = element.select(&image_selector).next().map(|image| {
            image
                .attr("data-src")
                .filter(|value| !value.is_empty())
                .or_else(|| image.attr("src"))
                .unwrap_or_default()
                .to_owned()
        });
        mangas.push(SManga {
            url: href.to_owned(),
            title: Some(title),
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        });
    }
    let next = next_page(request_url);
    let has_next_page = doc
        .select(&selector(&format!("a[href*='page={next}']"))?)
        .next()
        .is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn chapter_pattern() -> Option<&'static regex::Regex> {
    static PATTERN: std::sync::OnceLock<Option<regex::Regex>> = std::sync::OnceLock::new();
    PATTERN
        .get_or_init(|| regex::Regex::new(r"第([0-9]+(?:\.[0-9]+)?)話").ok())
        .as_ref()
}

fn parse_chapter_number(name: &str) -> Option<f32> {
    chapter_pattern()?
        .captures(name)
        .and_then(|captures| captures.get(1))
        .and_then(|number| number.as_str().parse::<f32>().ok())
}

fn parse_chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters = Vec::new();
    for option in doc.select(&selector("option")?) {
        let name = jsoup_text(option);
        let value = option.attr("value").unwrap_or_default();
        if name.is_empty() || value.is_empty() {
            continue;
        }
        let chapter_number = parse_chapter_number(&name).unwrap_or(-1.0);
        chapters.push(SChapter {
            url: format!("/read?id={value}"),
            name,
            chapter_number,
            date_upload: 0,
            scanlator: None,
            memo: Map::new(),
        });
    }
    Ok(chapters)
}

#[async_trait]
impl Source for MangaRw {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/?page={page}");
        let (doc, _) = self.get_doc(url.clone()).await?;
        parse_manga_list(&doc, &url)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/browse?page={page}");
        let (doc, _) = self.get_doc(url.clone()).await?;
        parse_manga_list(&doc, &url)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/browse"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("page", &page.to_string())
            .append_pair("search", query);
        let request_url = url.to_string();
        let (doc, _) = self.get_doc(request_url.clone()).await?;
        parse_manga_list(&doc, &request_url)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut updated = manga.clone();
        if fetch_details {
            let url = Url::parse(&format!("{BASE_URL}{}", manga.url))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let (doc, base) = self.get_doc(url.to_string()).await?;
            if let Some(heading) = doc.select(&selector("h1")?).next() {
                updated.title = Some(jsoup_text(heading));
            }
            updated.thumbnail_url = doc
                .select(&selector("img[src*='covers']")?)
                .next()
                .map(|image| abs_url(&base, image, "src"));
            updated.description = doc
                .select(&selector("div.description, p.synopsis")?)
                .next()
                .map(jsoup_text);
            updated.genre = Some(
                doc.select(&selector("a[href*='genre']")?)
                    .map(jsoup_text)
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        }
        let updated_chapters = if fetch_chapters {
            let parsed = Url::parse(&format!("{BASE_URL}{}", manga.url))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let manga_id = parsed
                .path_segments()
                .and_then(Iterator::last)
                .unwrap_or_default();
            let (doc, _) = self
                .get_doc(format!("{BASE_URL}/api/v1/chapters?id={manga_id}"))
                .await?;
            parse_chapters(&doc)?
        } else {
            chapters
        };
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters: updated_chapters,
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
        let (doc, _) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        let mut seen = HashSet::new();
        Ok(doc
            .select(&selector(
                "img[src*='mangabuzz'], img[data-src*='mangabuzz']",
            )?)
            .filter_map(|image| {
                let image_url = image
                    .attr("data-src")
                    .filter(|value| !value.is_empty())
                    .or_else(|| image.attr("src"))
                    .unwrap_or_default()
                    .to_owned();
                seen.insert(image_url.clone()).then_some(image_url)
            })
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _ = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_chapter_number_from_the_japanese_title() {
        assert_eq!(parse_chapter_number("第890話"), Some(890.0));
        assert_eq!(parse_chapter_number("第12.5話 前編"), Some(12.5));
        assert_eq!(parse_chapter_number("第話"), None);
        assert_eq!(parse_chapter_number("Prologue"), None);
    }

    #[test]
    fn the_next_page_comes_from_the_requested_page() {
        assert_eq!(next_page("https://mangarw.com/?page=1"), 2);
        assert_eq!(next_page("https://mangarw.com/browse?page=7"), 8);
        assert_eq!(next_page("https://mangarw.com/browse"), 2);
    }

    #[test]
    fn info_matches_the_extension() {
        let source = MangaRw::new("ja", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.info().id, SOURCE_ID);
        assert!(source.info().supports_latest);
    }
}
