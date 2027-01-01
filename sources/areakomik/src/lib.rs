mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, document_base, jsoup_text, own_text, parse_selector, select_first};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 7_657_318_872_152_395_076;
const BASE_URL: &str = "https://areakomik.com";
const HEADER_NOTE: &str = "Status diabaikan saat cari judul/genre";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const CARD_SELECTOR: &str = "article.komik-card:not(.native-ad-slot)";
const LATEST_SELECTOR: &str =
    "#lin-update-terbaru ~ .komik-grid article.komik-card:not(.native-ad-slot)";
const SYNOPSIS_INTRO: &str = "adalah komik yang bisa kamu baca online";
const SYNOPSIS_OUTRO: &str = "Pilih chapter dari daftar di bawah untuk mulai membaca.";

#[derive(Clone, Deserialize)]
struct GenreDto {
    name: String,
    slug: String,
}

pub struct AreaKomik {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    genres: Mutex<Option<Vec<GenreDto>>>,
}

impl AreaKomik {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Area Komik".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Area Komik ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            genres: Mutex::new(None),
        }
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = document_base(&document, &response.url)?;
        Ok((document, base))
    }

    async fn get_manga_list(&self, url: &str, selector: &str) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_document(url).await?;
        let card_selector = parse_selector(selector)?;
        let title_selector = parse_selector("h3.card-title a")?;
        let image_selector = parse_selector("img")?;
        let mut mangas = Vec::new();
        for card in document.select(&card_selector) {
            let link = card
                .select(&title_selector)
                .next()
                .ok_or_else(|| SourceError::Other("missing card link".to_owned()))?;
            let thumbnail_url = card
                .select(&image_selector)
                .next()
                .map(|image| abs_url(&base, image, "src"));
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, link, "href")),
                title: Some(jsoup_text(link)),
                thumbnail_url,
                artist: None,
                author: None,
                description: None,
                genre: None,
                status: 0,
                update_strategy: ext_common::api::UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: Map::new(),
                ..Default::default()
            });
        }
        let has_next_page = select_first(&document, "a.next.page-numbers")?.is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn load_genres(&self) -> Result<Vec<GenreDto>, SourceError> {
        if let Some(cached) = self.genres.lock().ok().and_then(|guard| guard.clone()) {
            return Ok(cached);
        }
        let url = format!(
            "{BASE_URL}/wp-json/wp/v2/genre?per_page=100&orderby=count&order=desc&_fields=name,slug"
        );
        let response = self.net.send(Request::get(url)).await?.success()?;
        let mut genres: Vec<GenreDto> = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        genres.sort_by_key(|genre| genre.name.to_lowercase());
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Ok(genres)
    }

    fn build_filters(genres: Option<&[GenreDto]>) -> Vec<Filter> {
        let mut filters = vec![
            Filter::Header {
                name: HEADER_NOTE.to_owned(),
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: ["Semua", "Ongoing", "Completed", "Hiatus"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                default: 0,
            },
        ];
        if let Some(genres) = genres {
            filters.push(Filter::Select {
                name: "Genre".to_owned(),
                values: std::iter::once("Semua".to_owned())
                    .chain(genres.iter().map(|genre| genre.name.clone()))
                    .collect(),
                default: 0,
            });
        } else {
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: FILTER_HINT.to_owned(),
            });
        }
        filters
    }

    async fn selected_genre(&self, state: i32) -> Result<Option<String>, SourceError> {
        if state <= 0 {
            return Ok(None);
        }
        let genres = self.load_genres().await?;
        let index = usize::try_from(state - 1).unwrap_or(usize::MAX);
        Ok(genres.get(index).map(|genre| genre.slug.clone()))
    }
}

#[async_trait]
impl Source for AreaKomik {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/komik-terpopuler/{}", page_suffix(page));
        self.get_manga_list(&url, CARD_SELECTOR).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/{}", page_suffix(page));
        self.get_manga_list(&url, LATEST_SELECTOR).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let genre_state = filters
            .iter()
            .find(|change| change.position == 2)
            .and_then(|change| change.select_state)
            .unwrap_or(0);
        let genre = self.selected_genre(genre_state).await?;

        if !query.trim().is_empty() {
            let mut url = format!("{BASE_URL}/?s={}", encode_query(query));
            if let Some(genre) = &genre {
                url.push_str("&genre=");
                url.push_str(&encode_query(genre));
            }
            if page > 1 {
                url.push_str("&paged=");
                url.push_str(&page.to_string());
            }
            return self.get_manga_list(&url, CARD_SELECTOR).await;
        }
        if let Some(genre) = genre {
            return self
                .get_manga_list(
                    &format!("{BASE_URL}/genre/{genre}/{}", page_suffix(page)),
                    CARD_SELECTOR,
                )
                .await;
        }
        let status = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            .filter(|state| *state != 0)
            .map(|state| match state {
                2 => "completed",
                3 => "hiatus",
                _ => "ongoing",
            });
        let mut url = format!("{BASE_URL}/{}", page_suffix(page));
        if let Some(status) = status {
            url.push_str("?status=");
            url.push_str(status);
        }
        self.get_manga_list(&url, LATEST_SELECTOR).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.genres.lock().ok().and_then(|guard| guard.clone()) {
            return Ok(Self::build_filters(Some(&genres)));
        }
        let filters = Self::build_filters(None);
        let _preload = self.load_genres().await;
        Ok(filters)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self
            .get_document(&format!("{BASE_URL}{}", manga.url))
            .await?;
        let mut details = parse_details(&document, &base)?;
        details.url = manga.url;
        Ok(MangaUpdate {
            manga: details,
            chapters: parse_chapters(&document, &base)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self
            .get_document(&format!("{BASE_URL}{}", chapter.url))
            .await?;
        let selector = parse_selector(".chapter-content img.chapter-img")?;
        Ok(document
            .select(&selector)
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
}

fn parse_details(document: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = select_first(document, "h1")?
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let thumbnail_url =
        select_first(document, ".series-thumb > img")?.map(|image| abs_url(base, image, "src"));
    let author = meta_value(document, "Author")?;
    let genre_selector = parse_selector(".genre-list a.genre-tag")?;
    let mut genres = document
        .select(&genre_selector)
        .map(jsoup_text)
        .collect::<Vec<_>>();
    if let Some(kind) = meta_value(document, "Type")? {
        genres.push(kind);
    }
    let description = build_description(document)?;
    let alt_titles = meta_value(document, "Alternatif")?.into_iter().collect();
    Ok(SManga {
        url: String::new(),
        title: Some(jsoup_text(title)),
        thumbnail_url,
        artist: None,
        author,
        description,
        genre: Some(genres.join(", ")).filter(|genre| !genre.is_empty()),
        status: match meta_value(document, "Status")?
            .map(|status| status.to_lowercase())
            .as_deref()
        {
            Some("ongoing") => 1,
            Some("completed") => 2,
            Some("hiatus") => 6,
            _ => 0,
        },
        update_strategy: ext_common::api::UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        alt_titles,
        ..Default::default()
    })
}

fn build_description(document: &Html) -> Result<Option<String>, SourceError> {
    let selector = parse_selector("#lin-sinopsis p")?;
    let paragraphs = document
        .select(&selector)
        .map(jsoup_text)
        .filter(|text| !text.contains(SYNOPSIS_INTRO) && text != SYNOPSIS_OUTRO)
        .collect::<Vec<_>>();
    let mut description = paragraphs.join("\n\n");
    if let Some(alternative) = meta_value(document, "Alternatif")? {
        if !description.is_empty() {
            description.push_str("\n\n");
        }
        description.push_str("Judul alternatif: ");
        description.push_str(&alternative);
    }
    Ok(Some(description).filter(|text| !text.is_empty()))
}

fn meta_value(document: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let item_selector = parse_selector(".meta-item")?;
    for item in document.select(&item_selector) {
        let matches = item
            .children()
            .filter_map(scraper::ElementRef::wrap)
            .filter(|child| child.value().name() == "strong")
            .any(|strong| {
                own_text(strong)
                    .to_lowercase()
                    .contains(&label.to_lowercase())
            });
        if !matches {
            continue;
        }
        let text = jsoup_text(item);
        let value = text.split_once(':').map_or("", |(_, rest)| rest.trim());
        if value.is_empty() || value == "-" {
            return Ok(None);
        }
        return Ok(Some(value.to_owned()));
    }
    Ok(None)
}

fn parse_chapters(document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let selector = parse_selector("#chapter-grid-container .chapter-row[data-num]")?;
    let link_selector = parse_selector("a.chapter-link")?;
    let number_selector = parse_selector(".chap-num")?;
    let title_selector = parse_selector(".chap-title")?;
    let mut chapters = Vec::new();
    for row in document.select(&selector) {
        let link = row
            .select(&link_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        let number = row
            .select(&number_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter number".to_owned()))?;
        let mut name = own_text(number);
        if let Some(title) = row.select(&title_selector).next().map(jsoup_text)
            && !title.is_empty()
        {
            name.push_str(" - ");
            name.push_str(&title);
        }
        let date_upload = row
            .attr("data-date")
            .and_then(|date| date.parse::<i64>().ok())
            .map_or(0, |date| date.saturating_mul(1000));
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name,
            chapter_number: -1.0,
            scanlator: None,
            date_upload,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn page_suffix(page: i32) -> String {
    if page > 1 {
        format!("page/{page}/")
    } else {
        String::new()
    }
}

fn strip_domain(url: &str) -> String {
    match url.split_once("://") {
        Some((_, rest)) => {
            let path = rest.find('/').map_or("/", |index| &rest[index..]);
            path.to_owned()
        }
        None => url.to_owned(),
    }
}

fn encode_query(value: &str) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'.'
            | b'_'
            | b'~'
            | b'!'
            | b'$'
            | b'\''
            | b'('
            | b')'
            | b'*'
            | b'+'
            | b','
            | b';'
            | b':'
            | b'@'
            | b'/'
            | b'?' => {
                out.push(char::from(*byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_suffixes_match_the_site_layout() {
        assert_eq!(page_suffix(1), "");
        assert_eq!(page_suffix(2), "page/2/");
    }

    #[test]
    fn domains_are_dropped() {
        assert_eq!(
            strip_domain("https://areakomik.com/series/abc/"),
            "/series/abc/"
        );
        assert_eq!(strip_domain("/series/abc/"), "/series/abc/");
    }
}
