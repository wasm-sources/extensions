#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

use std::fmt::Write;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::Builder;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://bacakomik.pics";
const SOURCE_ID: i64 = 3_514_720_791_890_439_676;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const SORT_VALUES: &[&str] = &["Relevansi", "Update terbaru", "Terbaru", "Judul"];
const SORT_ORDERS: &[&str] = &["relevance", "modified", "date", "title"];

static CHAPTER_DATA: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?s)chapterData\s*=\s*(\[.*?\]);").ok());
static CHAPTER_NUMBER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[0-9]+(?:\.[0-9]+)?").ok());
static STRONG: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("strong").ok());

#[derive(Deserialize)]
struct Series {
    link: String,
    title: Rendered,
    #[serde(rename = "_embedded")]
    embedded: Option<Embedded>,
}

#[derive(Deserialize)]
struct Rendered {
    rendered: String,
}

#[derive(Deserialize)]
struct Embedded {
    #[serde(rename = "wp:featuredmedia")]
    media: Option<Vec<Media>>,
}

#[derive(Deserialize)]
struct Media {
    source_url: Option<String>,
}

#[derive(Deserialize)]
struct Chapter {
    title: String,
    url: String,
}

#[derive(Clone, Deserialize)]
struct Genre {
    id: i64,
    name: String,
}

impl Series {
    fn to_manga(&self) -> SManga {
        SManga {
            url: encoded_path(&self.link),
            title: Some(unescape_entities(&self.title.rendered)),
            thumbnail_url: self
                .embedded
                .as_ref()
                .and_then(|embedded| embedded.media.as_ref())
                .and_then(|media| media.first())
                .and_then(|media| media.source_url.clone()),
            ..SManga::default()
        }
    }
}

pub struct BacaKomikPics {
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<Genre>>>,
}

impl BacaKomikPics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "BacaKomik.pics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("BacaKomik.pics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            genres: Mutex::new(None),
        }
    }

    fn cached_genres(&self) -> Option<Vec<Genre>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_genres(&self) -> Result<Vec<Genre>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(genres);
        }
        let url = format!("{BASE_URL}/wp-json/wp/v2/genre?per_page=100&orderby=count&order=desc");
        let response = self.net.send(Request::get(url)).await?.success()?;
        let genres: Vec<Genre> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Ok(genres)
    }

    fn series_url(page: i32, params: &[(&str, &str)]) -> String {
        let mut url =
            format!("{BASE_URL}/wp-json/wp/v2/komik_series?per_page=20&page={page}&_embed=");
        url.push_str(&query_encode("wp:featuredmedia"));
        for (key, value) in params {
            url.push('&');
            url.push_str(&query_encode(key));
            url.push('=');
            url.push_str(&query_encode(value));
        }
        url
    }

    async fn series_list(
        &self,
        page: i32,
        query: Option<&str>,
        sort: usize,
        genre_id: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let order_by = SORT_ORDERS.get(sort).copied().unwrap_or("relevance");
        let order = if order_by == "title" { "asc" } else { "desc" };
        let mut params: Vec<(&str, &str)> = Vec::new();
        if let Some(query) = query {
            params.push(("search", query));
        }
        if query.is_none() && order_by == "relevance" {
            params.push(("orderby", "modified"));
            params.push(("order", "desc"));
        } else {
            params.push(("orderby", order_by));
            params.push(("order", order));
        }
        if let Some(genre_id) = genre_id {
            params.push(("genre", genre_id));
        }
        let response = self
            .net
            .send(Request::get(Self::series_url(page, &params)))
            .await?
            .success()?;
        let total_pages = response
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("x-wp-totalpages"))
            .and_then(|(_, value)| value.trim().parse::<i32>().ok())
            .unwrap_or(1);
        let series: Vec<Series> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        Ok(MangasPage {
            mangas: series.iter().map(Series::to_manga).collect(),
            has_next_page: page < total_pages,
        })
    }

    async fn selected_genre(
        &self,
        filters: &[FilterChange],
    ) -> Result<Option<String>, SourceError> {
        let Some(state) = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
        else {
            return Ok(None);
        };
        let genres = self.load_genres().await?;
        Ok(usize::try_from(state)
            .ok()
            .and_then(|state| state.checked_sub(1))
            .and_then(|index| genres.get(index))
            .map(|genre| genre.id.to_string()))
    }
}

#[async_trait]
impl Source for BacaKomikPics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut filters = vec![Filter::Select {
            name: "Urutkan".to_owned(),
            values: SORT_VALUES
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            default: 0,
        }];
        let Some(genres) = self.cached_genres() else {
            let _preload = self.load_genres().await;
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: FILTER_HINT.to_owned(),
            });
            return Ok(filters);
        };
        if !genres.is_empty() {
            let mut values = vec!["Semua".to_owned()];
            values.extend(genres.iter().map(|genre| genre.name.clone()));
            filters.push(Filter::Select {
                name: "Genre".to_owned(),
                values,
                default: 0,
            });
        }
        Ok(filters)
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/komik-populer/")))
            .await?
            .success()?;
        let base = response_base(&response)?;
        let doc = Html::parse_document(&response.text());
        let cards = selector(".grid a.card")?;
        let titles = selector(".card-title")?;
        let images = selector("img")?;
        let mut mangas = Vec::new();
        for card in doc.select(&cards) {
            let title = card
                .select(&titles)
                .next()
                .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
            mangas.push(SManga {
                url: encoded_path(&abs_url(&base, card, "href")),
                title: Some(jsoup_text(title)),
                thumbnail_url: card
                    .select(&images)
                    .next()
                    .map(|image| abs_url(&base, image, "src")),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.series_list(page, None, 1, None).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .unwrap_or(0);
        let genre = self.selected_genre(filters).await?;
        let query = query.trim();
        let query = (!query.is_empty()).then_some(query);
        self.series_list(page, query, sort, genre.as_deref()).await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", manga.url)))
            .await?
            .success()?;
        let base = response_base(&response)?;
        let doc = Html::parse_document(&response.text());
        parse_details(&doc, &base, &mut manga)?;
        manga.initialized = true;
        let chapters = parse_chapters(&doc)?;
        Ok(MangaUpdate {
            manga,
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
        let base = response_base(&response)?;
        let doc = Html::parse_document(&response.text());
        let images = selector(".viewer-komik img[data-wm]")?;
        Ok(doc
            .select(&images)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "src")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn parse_details(doc: &Html, base: &Url, manga: &mut SManga) -> Result<(), SourceError> {
    let info = doc
        .select(&selector(".series-info")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing series info".to_owned()))?;
    let synopsis = info.select(&selector(".sinopsis p")?).next();
    manga.title = Some(jsoup_text(
        info.select(&selector("h1")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing series title".to_owned()))?,
    ));
    manga.thumbnail_url = doc
        .select(&selector(".series-thumb img.thumb")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    let genres = info
        .select(&selector("a.genre-link")?)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    manga.genres = genres
        .split(", ")
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    manga.genre = (!genres.is_empty()).then_some(genres);
    manga.author = synopsis.and_then(|synopsis| field(synopsis, "Author"));
    manga.status = match synopsis
        .and_then(|synopsis| field(synopsis, "Status"))
        .map(|status| status.to_lowercase())
        .as_deref()
    {
        Some("ongoing") => 1,
        Some("completed") => 2,
        _ => 0,
    };
    let mut description = Builder::default();
    let synopsis_text = synopsis.and_then(|synopsis| field(synopsis, "Sinopsis"));
    description.description(synopsis_text.as_deref());
    let alternatives: Vec<String> = synopsis
        .and_then(|synopsis| field(synopsis, "Alternatif"))
        .into_iter()
        .collect();
    description.alt_titles(&alternatives);
    manga.alt_titles = alternatives;
    manga.description = description.build();
    Ok(())
}

fn parse_chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let pattern = CHAPTER_DATA
        .as_ref()
        .ok_or_else(|| SourceError::Other("invalid chapter regex".to_owned()))?;
    let scripts = selector("script")?;
    let payload = doc
        .select(&scripts)
        .map(|script| script.text().collect::<String>())
        .find_map(|text| {
            pattern
                .captures(&text)
                .and_then(|captures| captures.get(1).map(|group| group.as_str().to_owned()))
        });
    let Some(payload) = payload else {
        return Ok(Vec::new());
    };
    let chapters: Vec<Chapter> = serde_json::from_str(&payload)
        .map_err(|error| SourceError::Other(format!("chapter json: {error}")))?;
    let mut out: Vec<SChapter> = chapters
        .iter()
        .map(|chapter| {
            let value = chapter_number(&chapter.title);
            SChapter {
                url: encoded_path(&chapter.url),
                name: chapter.title.clone(),
                number: Some(ext_common::metadata::chapter_number_string(
                    if value < 0.0 { f64::NAN } else { value },
                )),
                chapter_number: value.to_string().parse().unwrap_or(-1.0),
                ..SChapter::default()
            }
        })
        .collect();
    out.reverse();
    Ok(out)
}

fn chapter_number(title: &str) -> f64 {
    CHAPTER_NUMBER
        .as_ref()
        .and_then(|pattern| pattern.find(title))
        .and_then(|found| found.as_str().parse::<f64>().ok())
        .unwrap_or(-1.0)
}

fn field(scope: ElementRef<'_>, label: &str) -> Option<String> {
    let strong = scope
        .select(STRONG.as_ref()?)
        .find(|strong| jsoup_text(*strong).starts_with(label))?;
    let parent = strong.parent()?;
    let strong_id = strong.id();
    let mut seen = false;
    let mut out = String::new();
    for child in parent.children() {
        if child.id() == strong_id {
            seen = true;
            continue;
        }
        if !seen {
            continue;
        }
        match child.value() {
            Node::Element(element) if element.name() == "strong" => break,
            Node::Text(text) => out.push_str(&normalise_whitespace(&text.text)),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    let trimmed = out.trim().to_owned();
    (!trimmed.is_empty()).then_some(trimmed)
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

fn normalise_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_was_space = false;
    for ch in text.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0C' | '\u{A0}') {
            if !last_was_space {
                out.push(' ');
                last_was_space = true;
            }
        } else {
            out.push(ch);
            last_was_space = false;
        }
    }
    out
}

fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    match element.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn response_base(response: &Response) -> Result<Url, SourceError> {
    Url::parse(&response.url)
        .map_err(|error| SourceError::Other(format!("invalid response url: {error}")))
}

fn encoded_path(url: &str) -> String {
    Url::parse(url).map_or_else(|_| url.to_owned(), |url| url.path().to_owned())
}

fn unescape_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    Html::parse_fragment(text).root_element().text().collect()
}

fn query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_query_values_strictly() {
        assert_eq!(query_encode("wp:featuredmedia"), "wp%3Afeaturedmedia");
        assert_eq!(query_encode("a,b"), "a%2Cb");
        assert_eq!(query_encode("love"), "love");
        assert_eq!(query_encode("a b"), "a%20b");
    }

    #[test]
    fn builds_the_series_api_url() {
        assert_eq!(
            BacaKomikPics::series_url(2, &[("search", "love"), ("orderby", "relevance")]),
            "https://bacakomik.pics/wp-json/wp/v2/komik_series?per_page=20&page=2&_embed=wp%3Afeaturedmedia&search=love&orderby=relevance"
        );
    }

    #[test]
    fn keeps_the_encoded_path_of_a_link() {
        assert_eq!(
            encoded_path("https://bacakomik.pics/series/foo/?utm=1"),
            "/series/foo/"
        );
        assert_eq!(encoded_path("/series/foo/"), "/series/foo/");
    }

    #[test]
    fn unescapes_rendered_titles() {
        assert_eq!(
            unescape_entities("&#8220;Anu&#8221;-nya Laksamana"),
            "\u{201c}Anu\u{201d}-nya Laksamana"
        );
        assert_eq!(unescape_entities("Plain title"), "Plain title");
    }

    #[test]
    fn pulls_chapter_numbers_from_titles() {
        assert_eq!(chapter_number("CHAPTER 25"), 25.0);
        assert_eq!(chapter_number("Chapter 12.5"), 12.5);
        assert_eq!(chapter_number("Extra"), -1.0);
    }

    #[test]
    fn reads_fields_after_their_label() {
        let fragment = Html::parse_fragment(
            "<p><strong>Alternatif :</strong> One, Two</p><p><strong>Author :</strong> Me</p>",
        );
        let paragraph = fragment
            .select(&Selector::parse("p").unwrap())
            .next()
            .unwrap();
        assert_eq!(field(paragraph, "Alternatif").as_deref(), Some("One, Two"));
        assert_eq!(field(paragraph, "Author"), None);
    }
}
