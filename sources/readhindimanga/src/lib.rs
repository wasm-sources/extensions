#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;
mod nextjs;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::{Sections, escape_markdown};
use crate::nextjs::extract_nextjs_html;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://readhindimanga.app";
const SOURCE_ID: i64 = 8_535_254_632_879_099_687;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const TYPE_FILTER_POSITION: i32 = 1;
const STATUS_FILTER_POSITION: i32 = 2;
const GENRE_FILTER_POSITION: i32 = 3;
const ONGOING_STATUS: i32 = 1;
const COMPLETED_STATUS: i32 = 2;

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Library Order", "popular"),
    ("Highest Rating", "highest_rated"),
    ("Most Chapters", "chapters"),
    ("Recently Synced", "latest"),
    ("Title A-Z", "az"),
    ("Title Z-A", "za"),
];
const TYPE_OPTIONS: &[(&str, &str)] = &[("All", ""), ("Manhwa", "manhwa"), ("Manhua", "manhua")];
const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("All", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
];

#[derive(Deserialize)]
struct SeriesProps {
    manga: MangaDto,
}

#[derive(Deserialize)]
struct MangaDto {
    slug: String,
    title: String,
    #[serde(rename = "altTitle")]
    alt_title: Option<String>,
    description: Option<String>,
    genres: Option<Vec<String>>,
    authors: Option<Vec<String>>,
    artists: Option<Vec<String>>,
    status: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    year: Option<i32>,
}

#[derive(Deserialize)]
struct CatalogProps {
    #[serde(rename = "initialManga")]
    initial_manga: Vec<GenreCatalogDto>,
}

#[derive(Deserialize)]
struct GenreCatalogDto {
    genres: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct MangaDetailDto {
    data: MangaDataDto,
}

#[derive(Deserialize)]
struct MangaDataDto {
    chapters: Vec<ApiChapterDto>,
}

#[derive(Deserialize)]
struct ApiChapterDto {
    id: String,
    title: String,
    number: Option<f64>,
    #[serde(rename = "updatedAt")]
    updated_at: Option<String>,
}

#[derive(Deserialize)]
struct ChapterProps {
    #[serde(rename = "initialData")]
    initial_data: InitialData,
}

#[derive(Deserialize)]
struct InitialData {
    pages: Vec<String>,
}

impl MangaDto {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/manga/{}", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: Some(format!("{BASE_URL}/api/vault/stream/cover/{}", self.slug)),
            author: Some(clean_names(self.authors.as_deref())),
            artist: Some(clean_names(self.artists.as_deref())),
            original_language: self
                .kind
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            alt_titles: self.alt_titles(),
            description: self.build_description(),
            genre: Some(
                self.genres
                    .as_deref()
                    .map_or_else(|| without_type_tags(&[]), without_type_tags)
                    .join(", "),
            ),
            status: match self.status.as_deref().map(str::to_lowercase).as_deref() {
                Some("completed") => COMPLETED_STATUS,
                Some("ongoing") => ONGOING_STATUS,
                _ => 0,
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn build_description(&self) -> Option<String> {
        let mut sections = Sections::new();
        sections.add(
            self.description
                .as_deref()
                .map(|text| escape_markdown(text.trim()))
                .as_deref(),
        );
        sections.info(&[
            self.year.map(|year| year.to_string()),
            self.kind.as_deref().map(uppercase_first),
        ]);
        sections.alt_titles(&self.alt_titles());
        sections.build()
    }

    fn alt_titles(&self) -> Vec<String> {
        self.alt_title.as_deref().map_or_else(Vec::new, |raw| {
            raw.split(" / ")
                .map(|title| title.strip_prefix('?').unwrap_or(title).trim().to_owned())
                .collect()
        })
    }
}

impl ApiChapterDto {
    fn to_schapter(&self, slug: &str) -> SChapter {
        SChapter {
            number: self.number.map(ext_common::metadata::chapter_number_string),
            url: format!("/manga/{slug}/chapter/{}", self.id),
            name: self.title.clone(),
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "SChapter.chapter_number is f32 (ADR-010)"
            )]
            chapter_number: self.number.map_or(-1.0, |number| number as f32),
            scanlator: None,
            date_upload: self.updated_at.as_deref().map_or(0, parse_instant),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

fn clean_names(names: Option<&[String]>) -> String {
    names.map_or_else(String::new, |names| {
        names
            .iter()
            .flat_map(|name| name.split('\n'))
            .map(|name| name.trim().trim_matches(','))
            .filter(|name| !name.is_empty())
            .collect::<Vec<_>>()
            .join(", ")
    })
}

fn without_type_tags(genres: &[String]) -> Vec<String> {
    genres
        .iter()
        .filter(|genre| {
            let lower = genre.to_lowercase();
            lower != "manga" && lower != "manhua" && lower != "manhwa"
        })
        .cloned()
        .collect()
}

fn uppercase_first(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().collect::<String>() + chars.as_str()
    })
}

fn parse_instant(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

pub struct ReadHindiManga {
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<String>>>,
}

impl ReadHindiManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Read Hindi Manga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Read Hindi Manga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            genres: Mutex::new(None),
        }
    }

    async fn document(&self, url: &str) -> Result<(String, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((response.text(), base))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    fn cached_genres(&self) -> Option<Vec<String>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_genres(&self) -> Result<Vec<String>, SourceError> {
        if let Some(cached) = self.cached_genres() {
            return Ok(cached);
        }
        let (html, _base) = self.document(&format!("{BASE_URL}/browse")).await?;
        let value = extract_nextjs_html(&html, &|element| {
            element
                .as_object()
                .is_some_and(|object| object.get("initialManga").is_some_and(Value::is_array))
        })?
        .ok_or_else(|| SourceError::Other("Catalog payload not found".to_owned()))?;
        let catalog: CatalogProps = serde_json::from_value(value)
            .map_err(|error| SourceError::Other(format!("invalid catalog payload: {error}")))?;
        let mut genres: Vec<String> = catalog
            .initial_manga
            .iter()
            .flat_map(|entry| without_type_tags(entry.genres.as_deref().unwrap_or_default()))
            .collect();
        let mut seen = Vec::new();
        genres.retain(|genre| {
            let lower = genre.to_lowercase();
            if seen.contains(&lower) {
                return false;
            }
            seen.push(lower);
            true
        });
        genres.sort_by_key(|genre| genre.to_lowercase());
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Ok(genres)
    }

    fn genre_options(&self) -> Vec<(String, String)> {
        let mut options = vec![("All".to_owned(), String::new())];
        options.extend(
            self.cached_genres()
                .unwrap_or_default()
                .into_iter()
                .map(|genre| (genre.clone(), genre.to_lowercase())),
        );
        options
    }

    async fn browse(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (body, base) = self.document(url).await?;
        let doc = Html::parse_document(&body);
        let cards = parse_selector(r#"a[href^="/manga/"]"#)?;
        let headers = parse_selector("h3")?;
        let mut mangas = Vec::new();
        for card in doc.select(&cards) {
            if card.select(&headers).next().is_none() {
                continue;
            }
            let href = Url::parse(&abs_url(&base, card, "href"))
                .map_err(|error| SourceError::Other(format!("invalid manga url: {error}")))?;
            let slug = href
                .path_segments()
                .and_then(|mut segments| segments.next_back().map(str::to_owned))
                .unwrap_or_default();
            let title = card
                .select(&headers)
                .next()
                .ok_or_else(|| SourceError::Other("Missing manga title".to_owned()))?;
            mangas.push(SManga {
                url: href.path().to_owned(),
                title: Some(jsoup_text(title)),
                thumbnail_url: Some(format!("{BASE_URL}/api/vault/stream/cover/{slug}")),
                update_strategy: UpdateStrategy::AlwaysUpdate,
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn fetch_series(&self, slug: &str) -> Result<Option<SManga>, SourceError> {
        let (html, _base) = self.document(&format!("{BASE_URL}/manga/{slug}")).await?;
        let value = extract_nextjs_html(&html, &|element| {
            element.as_object().is_some_and(|object| {
                object.get("manga").is_some_and(Value::is_object)
                    && object.contains_key("firstChapter")
            })
        })?;
        let Some(value) = value else {
            return Ok(None);
        };
        let props: SeriesProps = serde_json::from_value(value)
            .map_err(|error| SourceError::Other(format!("invalid series payload: {error}")))?;
        Ok(Some(props.manga.to_smanga()))
    }

    async fn chapter_list(&self, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/api/vault/manga/{slug}")))
            .await?
            .success()?;
        let dto: MangaDetailDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid chapter list: {error}")))?;
        let mut chapters: Vec<SChapter> = dto
            .data
            .chapters
            .iter()
            .map(|chapter| chapter.to_schapter(slug))
            .collect();
        chapters.reverse();
        Ok(chapters)
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base_host = Url::parse(BASE_URL)
            .ok()
            .and_then(|base| base.host_str().map(str::to_owned));
        if url.host_str().map(str::to_owned) != base_host {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.first().copied() != Some("manga") || !matches!(segments.len(), 2 | 4) {
            return Ok(None);
        }
        if segments.len() == 4 && segments.get(2).copied() != Some("chapter") {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).copied() else {
            return Ok(None);
        };
        self.fetch_series(slug).await
    }

    async fn pages_for(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (html, _base) = self.document(&Self::chapter_url(chapter)).await?;
        let value = extract_nextjs_html(&html, &|element| {
            element
                .as_object()
                .is_some_and(|object| object.get("initialData").is_some_and(Value::is_object))
        })?;
        let Some(value) = value else {
            return Ok(Vec::new());
        };
        let props: ChapterProps = serde_json::from_value(value)
            .map_err(|error| SourceError::Other(format!("invalid chapter payload: {error}")))?;
        Ok(props
            .initial_data
            .pages
            .iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(if url.starts_with('/') {
                    format!("{BASE_URL}{url}")
                } else {
                    url.clone()
                }),
                music_key: None,
            })
            .collect())
    }

    fn browse_url(pairs: &[(&str, String)]) -> String {
        if pairs.is_empty() {
            return format!("{BASE_URL}/browse");
        }
        let query = pairs
            .iter()
            .map(|(key, value)| format!("{}={}", query_encode(key), query_encode(value)))
            .collect::<Vec<_>>()
            .join("&");
        format!("{BASE_URL}/browse?{query}")
    }
}

fn query_encode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        let character = char::from(byte);
        if byte.is_ascii_alphanumeric() || "-._~!$&'()*+,;=:@/?".contains(character) {
            out.push(character);
        } else {
            let _formatted = std::fmt::Write::write_fmt(&mut out, format_args!("%{byte:02X}"));
        }
    }
    out
}

fn selected_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

fn option_value(options: &[(String, String)], state: usize) -> Option<String> {
    options
        .get(state)
        .map(|(_, value)| value.clone())
        .filter(|value| !value.is_empty())
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw = element.text().collect::<String>();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    match element.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(String::from),
        _ => String::new(),
    }
}

fn http_url(query: &str) -> Option<Url> {
    let trimmed = query.trim();
    if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
        return None;
    }
    Url::parse(trimmed).ok()
}

#[async_trait]
impl Source for ReadHindiManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut filters = vec![
            Filter::Select {
                name: "Sort".to_owned(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Type".to_owned(),
                values: TYPE_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUS_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Genre".to_owned(),
                values: self
                    .genre_options()
                    .into_iter()
                    .map(|(label, _)| label)
                    .collect(),
                default: 0,
            },
        ];
        if self.cached_genres().is_none() {
            let _preload = self.load_genres().await;
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: FILTER_HINT.to_owned(),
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
        self.browse(&Self::browse_url(&[])).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let pairs = vec![("sort", "latest".to_owned())];
        self.browse(&Self::browse_url(&pairs)).await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = http_url(query) {
            return Ok(match self.get_manga_by_url(&url).await? {
                Some(manga) => MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                },
                None => MangasPage::default(),
            });
        }
        let sort_options: Vec<(String, String)> = SORT_OPTIONS
            .iter()
            .map(|(label, value)| ((*label).to_owned(), (*value).to_owned()))
            .collect();
        let type_options: Vec<(String, String)> = TYPE_OPTIONS
            .iter()
            .map(|(label, value)| ((*label).to_owned(), (*value).to_owned()))
            .collect();
        let status_options: Vec<(String, String)> = STATUS_OPTIONS
            .iter()
            .map(|(label, value)| ((*label).to_owned(), (*value).to_owned()))
            .collect();
        let mut pairs: Vec<(&str, String)> = Vec::new();
        if !query.trim().is_empty() {
            pairs.push(("q", query.trim().to_owned()));
        }
        let selects = [
            ("sort", sort_options, 0),
            ("type", type_options, TYPE_FILTER_POSITION),
            ("status", status_options, STATUS_FILTER_POSITION),
            ("genre", self.genre_options(), GENRE_FILTER_POSITION),
        ];
        for (param, options, position) in selects {
            if let Some(value) = option_value(&options, selected_state(filters, position)) {
                pairs.push((param, value));
            }
        }
        self.browse(&Self::browse_url(&pairs)).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga.url.rsplit('/').next().unwrap_or_default().to_owned();
        let details = if fetch_details {
            self.fetch_series(&slug)
                .await?
                .ok_or_else(|| SourceError::Other("Series payload not found".to_owned()))?
        } else {
            manga
        };
        let list = if fetch_chapters {
            self.chapter_list(&slug).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.pages_for(chapter).await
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
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn manga() -> MangaDto {
        MangaDto {
            slug: "nano-machine".to_owned(),
            title: "Nano Machine".to_owned(),
            alt_title: Some("?Nano Machine / Machine / ナノマシン".to_owned()),
            description: Some("A short English synopsis is not available yet.".to_owned()),
            genres: Some(vec!["Manhwa".to_owned(), "Action".to_owned()]),
            authors: Some(Vec::new()),
            artists: None,
            status: Some("Ongoing".to_owned()),
            kind: None,
            year: None,
        }
    }

    #[test]
    fn builds_descriptions_like_the_original_builder() {
        let manga = manga();
        assert_eq!(
            manga.build_description().as_deref(),
            Some(
                "A short English synopsis is not available yet.\n\n**Alternative Names:**\n- Nano Machine\n- Machine\n- ナノマシン"
            )
        );
        let details = manga.to_smanga();
        assert_eq!(details.author.as_deref(), Some(""));
        assert_eq!(details.genre.as_deref(), Some("Action"));
        assert_eq!(details.status, ONGOING_STATUS);
    }

    #[test]
    fn adds_year_and_type_to_the_description() {
        let mut manga = manga();
        manga.year = Some(2020);
        manga.kind = Some("manhwa".to_owned());
        manga.alt_title = None;
        assert_eq!(
            manga.build_description().as_deref(),
            Some("A short English synopsis is not available yet.\n\n2020 · Manhwa")
        );
    }

    #[test]
    fn splits_names_on_newlines_and_commas() {
        assert_eq!(
            clean_names(Some(&["A\nB".to_owned(), "C,".to_owned(), " ".to_owned()])),
            "A, B, C"
        );
        assert_eq!(clean_names(None), "");
    }

    #[test]
    fn drops_type_tags_from_genres() {
        assert_eq!(
            without_type_tags(&["MANGA".to_owned(), "Action".to_owned(), "Manhwa".to_owned()]),
            vec!["Action".to_owned()]
        );
    }

    #[test]
    fn parses_chapter_instants() {
        assert_eq!(parse_instant("2026-10-20T12:53:54.999Z"), 1_792_500_834_999);
        assert_eq!(parse_instant("not a date"), 0);
    }

    #[test]
    fn uppercases_the_first_character_of_the_type() {
        assert_eq!(uppercase_first("manhwa"), "Manhwa");
        assert_eq!(uppercase_first(""), "");
    }

    #[test]
    fn builds_browse_urls_in_filter_order() {
        let pairs = [("q", "love".to_owned()), ("sort", "popular".to_owned())];
        assert_eq!(
            ReadHindiManga::browse_url(&pairs),
            "https://readhindimanga.app/browse?q=love&sort=popular"
        );
        assert_eq!(
            ReadHindiManga::browse_url(&[]),
            "https://readhindimanga.app/browse"
        );
    }
}
