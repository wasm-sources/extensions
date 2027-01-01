mod date;
mod markdown;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_date;
use crate::markdown::to_markdown;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangaonline.love";
const SOURCE_ID: i64 = 2_253_598_980_094_211_710;
const NAME: &str = "Manga Online";

static COVER_SIZE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"-\d+x\d+(\.[A-Za-z0-9_]+)$").ok());

pub struct MangaOnline {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl MangaOnline {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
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
            now,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((document, base))
    }

    async fn get_catalog(&self, page: i32, order: &str) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&list_url(page, &["manga"]))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut().append_pair("ordem", order);
        let (document, base) = self.get_doc(url.as_str()).await?;
        to_mangas_page(&document, &base)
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

fn npe() -> SourceError {
    SourceError::Other("java.lang.NullPointerException: null".to_owned())
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            scraper::Node::Text(text) => Some(text.text.as_ref()),
            scraper::Node::Element(element) if element.name() == "br" => Some(" "),
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Element(_)
            | scraper::Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

fn strip_cover_size(url: &str) -> String {
    COVER_SIZE_RE
        .as_ref()
        .map_or_else(|| url.to_owned(), |re| re.replace(url, "$1").into_owned())
}

fn list_url(page: i32, segments: &[&str]) -> String {
    let mut url = format!("{BASE_URL}/");
    for segment in segments {
        url.push_str(segment);
        url.push('/');
    }
    if page > 1 {
        url.push_str("page/");
        url.push_str(&page.to_string());
        url.push('/');
    }
    url
}

fn to_mangas_page(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_selector = selector("article.home-manga-card, .manga-card")?;
    let link_selector = selector("a[href*=\"/manga/\"]")?;
    let title_selector = selector("h3")?;
    let image_selector = selector("img")?;
    let next_selector = selector("a.next.page-numbers")?;
    let mut mangas = Vec::new();
    for card in document.select(&card_selector) {
        let link = card.select(&link_selector).next().ok_or_else(npe)?;
        let title = card.select(&title_selector).next().ok_or_else(npe)?;
        let thumbnail_url = card
            .select(&image_selector)
            .next()
            .map(|image| strip_cover_size(&abs_url(base, image, "src")));
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(title)),
            thumbnail_url,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: document.select(&next_selector).next().is_some(),
    })
}

fn description(document: &Html, base: &Url) -> Result<Option<String>, SourceError> {
    let Some(element) = document.select(&selector(".synopsis-content")?).next() else {
        return Ok(None);
    };
    let markdown = to_markdown(element, Some(base), false);
    Ok(Some(markdown).filter(|markdown| !markdown.trim().is_empty()))
}

fn genres(document: &Html) -> Result<Option<String>, SourceError> {
    let values: Vec<String> = document
        .select(&selector(".manga-tag")?)
        .map(jsoup_text)
        .filter(|name| !name.chars().all(char::is_numeric))
        .collect();
    Ok(Some(values.join(", ")).filter(|joined| !joined.is_empty()))
}

fn status(document: &Html) -> Result<i32, SourceError> {
    let item_selector = selector(".manga-meta-item")?;
    let label_selector = selector(".meta-label")?;
    let value_selector = selector(".meta-value")?;
    for item in document.select(&item_selector) {
        let Some(label) = item.select(&label_selector).next() else {
            continue;
        };
        if !jsoup_text(label).to_lowercase().contains("status") {
            continue;
        }
        let value = item
            .select(&value_selector)
            .next()
            .map_or_default(|element| jsoup_text(element).to_lowercase());
        return Ok(match value.as_str() {
            "em andamento" => 1,
            "completo" => 2,
            "hiato" => 6,
            "cancelado" => 5,
            _ => 0,
        });
    }
    Ok(0)
}

fn parse_details(document: &Html, base: &Url, manga_url: &str) -> Result<SManga, SourceError> {
    let title = document
        .select(&selector("h1.manga-title")?)
        .next()
        .ok_or_else(npe)?;
    let thumbnail_url = document
        .select(&selector("img.manga-cover-image")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    Ok(SManga {
        url: manga_url.to_owned(),
        title: Some(own_text(title)),
        thumbnail_url,
        description: description(document, base)?,
        genre: genres(document)?,
        status: status(document)?,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapters(document: &Html, base: &Url, now_ms: i64) -> Result<Vec<SChapter>, SourceError> {
    let grid_selector = selector("article.chapter-grid-item")?;
    let grid_link_selector = selector("a")?;
    let grid_date_selector = selector("time.chapter-grid-date")?;
    let item_selector = selector(".chapters-list li.chapter-item")?;
    let link_selector = selector("a.chapter-link")?;
    let date_selector = selector(".chapter-date")?;
    let mut days: HashMap<String, Option<String>> = HashMap::new();
    for item in document.select(&grid_selector) {
        let link = item.select(&grid_link_selector).next().ok_or_else(npe)?;
        let day = item.select(&grid_date_selector).next().map(jsoup_text);
        days.insert(abs_url(base, link, "href"), day);
    }
    let mut chapters = Vec::new();
    for item in document.select(&item_selector) {
        let link = item.select(&link_selector).next().ok_or_else(npe)?;
        let absolute = abs_url(base, link, "href");
        let ago = item.select(&date_selector).next().map(jsoup_text);
        let day = days.get(&absolute).cloned().flatten();
        chapters.push(SChapter {
            url: strip_domain(&absolute),
            name: jsoup_text(link),
            date_upload: parse_date(ago.as_deref(), day.as_deref(), now_ms),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

#[async_trait]
impl Source for MangaOnline {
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
        self.get_catalog(page, "popular").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_catalog(page, "recentes").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&list_url(page, &[]))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut().append_pair("s", query.trim());
        let (document, base) = self.get_doc(url.as_str()).await?;
        to_mangas_page(&document, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        let details = parse_details(&document, &base, &manga.url)?;
        let chapters = parse_chapters(&document, &base, (self.now)())?;
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self.get_doc(&Self::chapter_url(chapter)).await?;
        let image_selector = selector("img.chapter-image")?;
        let pages = document
            .select(&image_selector)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "src")),
                music_key: None,
            })
            .collect();
        Ok(pages)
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
    use super::*;

    #[test]
    fn list_urls_follow_the_page_segments() {
        assert_eq!(list_url(1, &["manga"]), "https://mangaonline.love/manga/");
        assert_eq!(
            list_url(2, &["manga"]),
            "https://mangaonline.love/manga/page/2/"
        );
        assert_eq!(list_url(1, &[]), "https://mangaonline.love/");
        assert_eq!(list_url(2, &[]), "https://mangaonline.love/page/2/");
    }

    #[test]
    fn cover_sizes_are_dropped() {
        assert_eq!(
            strip_cover_size(
                "https://mangaonline.dog/wp-content/uploads/cover-001-cda98979-350x500.webp"
            ),
            "https://mangaonline.dog/wp-content/uploads/cover-001-cda98979.webp"
        );
        assert_eq!(
            strip_cover_size(
                "https://mangaonline.dog/wp-content/uploads/slimeread-turbo/1225/0/1.jpg"
            ),
            "https://mangaonline.dog/wp-content/uploads/slimeread-turbo/1225/0/1.jpg"
        );
    }

    #[test]
    fn domains_are_stripped_from_stored_urls() {
        assert_eq!(
            strip_domain("https://mangaonline.dog/manga/one-piece/"),
            "/manga/one-piece/"
        );
    }
}
