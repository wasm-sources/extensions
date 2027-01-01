#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{NaiveDate, TimeZone, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentai.yoga";
const SOURCE_ID: i64 = 4_629_014_421_013_059_878;

pub struct HentaiYoga {
    info: SourceInfo,
    net: Net,
}

impl HentaiYoga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Hentai.yoga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Hentai.yoga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_manga_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let doc = Html::parse_document(&response.text());
        let card_sel = selector("section.gallery-grid-section article.mcard")?;
        let link_sel = selector("a.mcard-title-link")?;
        let title_sel = selector(".mcard-title")?;
        let img_sel = selector("img")?;
        let mut mangas = Vec::new();
        for card in doc.select(&card_sel) {
            let link = card
                .select(&link_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing card link".to_owned()))?;
            let title = card
                .select(&title_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
            let thumbnail_url = match card.select(&img_sel).next() {
                Some(img) => Some(strip_query(&abs_url(&base, img, "src"))?),
                None => None,
            };
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, link, "href")),
                title: Some(jsoup_text(title)),
                thumbnail_url,
                ..SManga::default()
            });
        }
        let next_sel = selector("a[rel=next]")?;
        let has_next_page = doc.select(&next_sel).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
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
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn whole_own_text(element: ElementRef<'_>) -> String {
    element
        .children()
        .filter_map(|child| match child.value() {
            scraper::Node::Text(text) => Some(text.text.as_ref()),
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Element(_)
            | scraper::Node::ProcessingInstruction(_) => None,
        })
        .collect::<String>()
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

fn strip_query(raw_url: &str) -> Result<String, SourceError> {
    let mut parsed = Url::parse(raw_url)
        .map_err(|error| SourceError::Other(format!("invalid url {raw_url}: {error}")))?;
    parsed.set_query(None);
    Ok(parsed.to_string())
}

fn query_encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.as_bytes() {
        let ch = char::from(*byte);
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '.' | '_' | '~') {
            out.push(ch);
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn list_url(path: &str, type_: Option<&str>, query: Option<&str>, page: i32) -> String {
    let mut url = format!("{BASE_URL}/{path}");
    let mut pairs: Vec<(&str, String)> = Vec::new();
    if let Some(type_) = type_ {
        pairs.push(("type", type_.to_owned()));
    }
    if let Some(query) = query {
        pairs.push(("s", query.to_owned()));
    }
    if page > 1 {
        pairs.push(("page", page.to_string()));
    }
    if !pairs.is_empty() {
        url.push('?');
        url.push_str(
            &pairs
                .iter()
                .map(|(key, value)| format!("{key}={}", query_encode(value)))
                .collect::<Vec<_>>()
                .join("&"),
        );
    }
    url
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(text) = raw else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%b %d, %Y") else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .map_or(0, |naive| Utc.from_utc_datetime(&naive).timestamp_millis())
}

fn info_value(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let dt_sel = selector("dl.manhwa-info dt")?;
    let wanted = label.to_lowercase();
    let Some(term) = doc
        .select(&dt_sel)
        .find(|term| whole_own_text(*term).to_lowercase().contains(&wanted))
    else {
        return Ok(None);
    };
    let Some(value) = term
        .next_siblings()
        .find_map(ElementRef::wrap)
        .filter(|value| value.value().name() == "dd")
    else {
        return Ok(None);
    };
    let text = jsoup_text(value);
    Ok((!text.is_empty()).then_some(text))
}

fn parse_status(doc: &Html) -> Result<i32, SourceError> {
    Ok(
        match info_value(doc, "Status")?.map(|status| status.to_lowercase()) {
            Some(status) if status == "ongoing" => 1,
            Some(status) if status == "completed" => 2,
            _ => 0,
        },
    )
}

fn parse_details(
    doc: &Html,
    base: &Url,
    path: &str,
    chapter_count: usize,
) -> Result<SManga, SourceError> {
    let title_sel = selector(".manga-title-section h1")?;
    let title = doc
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let thumb_sel = selector(".manga-thumbnail-large img")?;
    let genre_sel = selector("dl.manhwa-info dd.manhwa-genres a")?;
    let description_sel = selector(".manga-description")?;
    let description = doc.select(&description_sel).next().map(jsoup_text);
    let genres: Vec<String> = doc.select(&genre_sel).map(jsoup_text).collect();
    let genre = (!genres.is_empty()).then(|| genres.join(", "));
    let status = parse_status(doc)?;
    let mut extra_info = Vec::new();
    for label in ["Color", "Censorship", "Origin"] {
        if let Some(value) = info_value(doc, label)? {
            extra_info.push(ext_common::api::ExtraInfo {
                label: label.to_owned(),
                value,
            });
        }
    }
    let mut builder = MarkdownDescription::default();
    builder.description(description.as_deref());
    builder.field("Origin", info_value(doc, "Origin")?.as_deref());
    builder.field("Color", info_value(doc, "Color")?.as_deref());
    builder.field("Censorship", info_value(doc, "Censorship")?.as_deref());
    let update_strategy = if status == 2 || (path.starts_with("/manga/") && chapter_count == 1) {
        UpdateStrategy::OnlyFetchOnce
    } else {
        UpdateStrategy::AlwaysUpdate
    };
    Ok(SManga {
        url: path.to_owned(),
        title: Some(jsoup_text(title)),
        thumbnail_url: doc
            .select(&thumb_sel)
            .next()
            .map(|img| abs_url(base, img, "src")),
        author: info_value(doc, "author")?,
        artist: info_value(doc, "artist")?,
        genre,
        status,
        genres,
        extra_info,
        original_language: info_value(doc, "Type")?
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned),
        description: builder.build(),
        update_strategy,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = selector("ul.manga-chapters-list a.manga-chapter-list-link")?;
    let title_sel = selector(".manga-chapter-list-title")?;
    let date_sel = selector(".manga-chapter-list-meta")?;
    let mut chapters = Vec::new();
    for link in doc.select(&link_sel) {
        let title = link
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter title".to_owned()))?;
        let date = link.select(&date_sel).next().map(jsoup_text);
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name: jsoup_text(title),
            date_upload: parse_date(date.as_deref()),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

#[async_trait]
impl Source for HentaiYoga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Type".to_owned(),
            values: vec!["All".to_owned(), "Manhwa".to_owned(), "Manga".to_owned()],
            default: 0,
        }])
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
        self.get_manga_list(list_url("manga", None, None, page))
            .await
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
        let state = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .unwrap_or(0);
        let path = if state == 1 { "manhwa" } else { "manga" };
        let type_ = (state == 2).then_some("manga");
        let trimmed = query.trim();
        let search = (!trimmed.is_empty()).then_some(trimmed);
        self.get_manga_list(list_url(path, type_, search, page))
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", manga.url)))
            .await?
            .success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let doc = Html::parse_document(&response.text());
        let chapters = parse_chapters(&doc, &base)?;
        let details = parse_details(&doc, &base, &manga.url, chapters.len())?;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", chapter.url)))
            .await?
            .success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let doc = Html::parse_document(&response.text());
        let img_sel = selector("img.chapter-image")?;
        Ok(doc
            .select(&img_sel)
            .enumerate()
            .map(|(index, element)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, element, "src")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or(SourceError::Unsupported)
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
            let _progress_sent = tx.send(100).await;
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
    fn builds_listing_urls_like_the_kotlin_builder() {
        assert_eq!(
            list_url("manga", None, None, 1),
            "https://hentai.yoga/manga"
        );
        assert_eq!(
            list_url("manga", Some("manga"), None, 1),
            "https://hentai.yoga/manga?type=manga"
        );
        assert_eq!(
            list_url("manga", None, Some("love"), 2),
            "https://hentai.yoga/manga?s=love&page=2"
        );
        assert_eq!(
            list_url("manhwa", None, Some("a b"), 1),
            "https://hentai.yoga/manhwa?s=a%20b"
        );
    }

    #[test]
    fn parses_english_month_dates_in_utc() {
        assert_eq!(parse_date(Some("Dec 05, 2026")), 1_796_428_800_000);
        assert_eq!(parse_date(Some("nope")), 0);
        assert_eq!(parse_date(None), 0);
    }

    #[test]
    fn strips_the_thumbnail_query() {
        assert_eq!(
            strip_query("https://cdn.hentai.yoga/manga/x/thumbnail.jpg?width=400&format=webp")
                .unwrap(),
            "https://cdn.hentai.yoga/manga/x/thumbnail.jpg"
        );
    }
}
