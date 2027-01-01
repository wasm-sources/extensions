#[cfg(target_arch = "wasm32")]
mod wasm;

mod filters;
mod options;
mod settings;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Filter, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter, SManga, Source,
    SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;

use crate::filters::{ORDER_POPULAR, ORDER_UPDATED, SearchState, filter_list};
use crate::settings::Settings;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://desu.uno";
const SOURCE_ID: i64 = 6_684_416_167_758_830_305;
const API_URL: &str = "/api/manga/";
const SEARCH_PATH: &str = "/manga/search/";
const CATALOG_PATH: &str = "/manga/";
const USER_AGENT: &str = "Mihon (+https://github.com/keiyoushi/extensions-source)";

static PAGE_COUNTER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"Страница\s+([0-9]+)\s+из\s+([0-9]+)").ok());
static COVER_URL: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"url\(['"]?([^'")]+)"#).ok());
const FORM_ENCODE_SET: &[char] = &[
    ' ', '"', '\'', ':', ';', '<', '=', '>', '@', '[', ']', '^', '`', '{', '}', '|', '/', '\\',
    '?', '#', '&', '!', '$', '(', ')', ',', '~', '+', '%',
];

pub struct Desu {
    info: SourceInfo,
    net: Net,
    settings: Settings,
}

#[derive(Deserialize)]
struct InfoWrapper<T> {
    manga: T,
}

#[derive(Deserialize)]
struct MangaDet {
    #[expect(
        dead_code,
        reason = "the API sends it; the port only needs the fields it maps"
    )]
    id: i64,
    name: String,
    russian: String,
    kind: Option<String>,
    description: Option<String>,
    score: Option<Score>,
    content_rating: Option<String>,
    synonyms: Option<Vec<String>>,
    cover: Cover,
    trans_status: Option<String>,
    status: Option<String>,
    #[serde(default)]
    genres: Option<Vec<GenreDto>>,
    #[serde(default)]
    authors: Option<Vec<NamedDto>>,
}

#[derive(Deserialize)]
struct Score {
    value: Option<f32>,
    votes: Option<i64>,
}

#[derive(Deserialize)]
struct Cover {
    preview: Option<String>,
}

#[derive(Deserialize)]
struct GenreDto {
    name: String,
}

#[derive(Deserialize)]
struct NamedDto {
    name: String,
}

#[derive(Deserialize)]
struct SeriesWrapper {
    chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
struct ChapterDto {
    id: i64,
    volume: String,
    number: String,
    title: Option<String>,
    publish_date: i64,
    view_url: String,
}

#[derive(Deserialize)]
struct ChapterWrapper {
    chapter: ChapterData,
}

#[derive(Deserialize)]
struct ChapterData {
    pages: Vec<PageDto>,
}

#[derive(Deserialize)]
struct PageDto {
    url: String,
}

#[derive(Deserialize)]
struct SearchDto {
    #[serde(rename = "templateHtml")]
    template_html: String,
}

impl Desu {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Desu".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Desu ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            settings: Settings::new(BASE_URL),
        }
    }

    fn base_url(&self) -> String {
        self.settings.base_url()
    }

    fn get(url: &str) -> Request {
        Request::get(url).header("User-Agent", USER_AGENT)
    }

    async fn fetch_text(&self, url: &str) -> Result<String, SourceError> {
        Ok(self.net.send(Self::get(url)).await?.success()?.text())
    }

    fn parse_catalog(&self, document: &Html) -> Result<MangasPage, SourceError> {
        let items = crate::html_selector("ol.memberList > li.memberListItem")?;
        let mut mangas = Vec::new();
        for item in document.select(&items) {
            if let Some(manga) = self.catalog_manga(item) {
                mangas.push(manga);
            }
        }
        let header = crate::html_selector("span.pageNavHeader")?;
        let text = document
            .select(&header)
            .next()
            .map_or_else(|| crate::text_of(document.root_element()), crate::text_of);
        let has_next_page = PAGE_COUNTER
            .as_ref()
            .and_then(|regex| regex.captures(&text))
            .and_then(|captures| {
                let current = captures.get(1)?.as_str().parse::<i32>().ok()?;
                let last = captures.get(2)?.as_str().parse::<i32>().ok()?;
                Some(current < last)
            })
            .unwrap_or_else(|| has_forward_link(document));
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn catalog_manga(&self, item: ElementRef<'_>) -> Option<SManga> {
        let link = crate::select_first(item, "h3 a.animeTitle")
            .or_else(|| crate::select_first(item, "h3 a"))?;
        let id = crate::id_from_href(link.attr("href").unwrap_or_default())?;
        let original_name = crate::text_of(link).trim().to_owned();
        let russian_name = crate::select_first(item, "div.dimmed span")
            .map(crate::text_of)
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
            .or_else(|| {
                let title = link.attr("title").unwrap_or_default();
                let stripped = title
                    .strip_suffix(&format!(" ({original_name})"))
                    .unwrap_or(title);
                Some(if stripped.is_empty() {
                    original_name.clone()
                } else {
                    stripped.to_owned()
                })
            })
            .unwrap_or_else(|| original_name.clone());
        let cover = crate::select_first(item, "span.img")
            .and_then(|span| span.attr("style").map(str::to_owned))
            .and_then(|style| {
                COVER_URL
                    .as_ref()
                    .and_then(|regex| regex.captures(&style))
                    .and_then(|captures| captures.get(1).map(|found| found.as_str().to_owned()))
            })
            .map(|url| {
                if url.starts_with('/') {
                    format!("{}{url}", self.base_url())
                } else {
                    url
                }
            });
        let title = if self.settings.language() == "rus" {
            russian_name
        } else {
            original_name
        };
        Some(SManga {
            url: format!("/{id}"),
            title: Some(title),
            thumbnail_url: cover,
            ..crate::empty_manga()
        })
    }

    fn parse_search(&self, fragment: &str) -> MangasPage {
        let doc = Html::parse_fragment(fragment);
        let Ok(cards) = html_selector("li.AniMangaSearchCard") else {
            return MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            };
        };
        let mangas = doc
            .select(&cards)
            .filter_map(|card| self.search_manga(card))
            .collect();
        MangasPage {
            mangas,
            has_next_page: false,
        }
    }

    fn search_manga(&self, card: ElementRef<'_>) -> Option<SManga> {
        let link = crate::select_first(card, "a.AniMangaSearchCard__link")?;
        let id = crate::id_from_href(link.attr("href").unwrap_or_default())?;
        let russian_name = crate::select_first(card, ".AniMangaSearchCard__title")
            .map_or_else(String::new, |element| {
                crate::text_of(element).trim().to_owned()
            });
        let original_name = crate::select_first(card, ".AniMangaSearchCard__subtitle")
            .map_or_else(String::new, |element| {
                crate::text_of(element).trim().to_owned()
            });
        let cover = crate::select_first(card, "img.AniMangaSearchCard__cover")
            .and_then(|img| img.attr("src").map(str::to_owned))
            .map(|src| src.replace("/covers/x120/", "/covers/preview/"))
            .filter(|src| !src.is_empty());
        let title = if self.settings.language() == "rus" {
            first_non_empty(russian_name, original_name)
        } else {
            first_non_empty(original_name, russian_name)
        };
        Some(SManga {
            url: format!("/{id}"),
            title: Some(title),
            thumbnail_url: cover,
            ..crate::empty_manga()
        })
    }

    fn to_smanga(&self, details: &MangaDet) -> SManga {
        let age = match details.content_rating.as_deref() {
            Some("no") | None => String::new(),
            Some(rating) => rating.replace("_plus", "+"),
        };
        let category = match details.kind.as_deref() {
            Some("manhwa") => "Манхва",
            Some("manhua") => "Маньхуа",
            Some("comics") => "Комикс",
            Some("one_shot") => "Ваншот",
            _ => "Манга",
        };
        let genres = details.genres.as_ref().map_or_else(String::new, |genres| {
            genres
                .iter()
                .map(|genre| genre.name.clone())
                .collect::<Vec<_>>()
                .join(", ")
        });
        let authors = details.authors.as_ref().map(|authors| {
            authors
                .iter()
                .map(|author| author.name.clone())
                .collect::<Vec<_>>()
                .join(", ")
        });
        let russian_first = self.settings.language() == "rus";
        let title = if russian_first {
            details.russian.clone()
        } else {
            details.name.clone()
        };
        let description = Self::description(details, russian_first);
        let genre = format!("{category}, {age}, {genres}")
            .split(", ")
            .filter(|part| !part.is_empty())
            .map(str::trim)
            .collect::<Vec<_>>()
            .join(", ");
        let status = match details.trans_status.as_deref() {
            Some("continued") => 1,
            Some("completed") => 2,
            _ => match details.status.as_deref() {
                Some("ongoing") => 1,
                Some("released") => 2,
                _ => 0,
            },
        };
        SManga {
            url: String::new(),
            title: Some(title),
            thumbnail_url: details.cover.preview.clone(),
            author: authors,
            artist: None,
            description: Some(description),
            genres: genre
                .split(", ")
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
            alt_titles: std::iter::once(if russian_first {
                details.name.clone()
            } else {
                details.russian.clone()
            })
            .chain(details.synonyms.iter().flatten().cloned())
            .collect(),
            original_language: details
                .kind
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            rating: details
                .score
                .as_ref()
                .and_then(|s| s.value)
                .map(f64::from)
                .and_then(|score| {
                    ext_common::metadata::rating_from_scale(
                        score,
                        10.0,
                        details
                            .score
                            .as_ref()
                            .and_then(|s| s.votes)
                            .and_then(|v| i32::try_from(v).ok()),
                    )
                }),
            genre: if genre.is_empty() { None } else { Some(genre) },
            status,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn description(details: &MangaDet, russian_first: bool) -> String {
        let rating = details
            .score
            .as_ref()
            .and_then(|score| score.value)
            .unwrap_or(0.0);
        let votes = details
            .score
            .as_ref()
            .and_then(|score| score.votes)
            .unwrap_or(0);
        let alt_names = details
            .synonyms
            .as_ref()
            .map_or_else(String::new, |synonyms| {
                if synonyms.is_empty() {
                    String::new()
                } else {
                    format!("Альтернативные названия:\n{}\n\n", synonyms.join(" / "))
                }
            });
        format!(
            "{}\n{} {} (голосов: {})\n{}{}",
            if russian_first {
                &details.name
            } else {
                &details.russian
            },
            rating_stars(f64::from(rating)),
            rating,
            votes,
            alt_names,
            details.description.as_deref().unwrap_or("null")
        )
    }
    async fn search_by_query(&self, page: i32, query: &str) -> Result<MangasPage, SourceError> {
        if page > 1 {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let encoded: Vec<(String, String)> = [
            ("q", query),
            ("type", "manga"),
            ("_xfToken", ""),
            ("_xfRequestUri", CATALOG_PATH),
            ("_xfNoRedirect", "1"),
            ("_xfResponseType", "json"),
        ]
        .into_iter()
        .map(|(name, value)| (form_encode(name), form_encode(value)))
        .collect();
        let body = encoded
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("&");
        let request = Request::post(
            format!("{}{SEARCH_PATH}", self.base_url()),
            body.into_bytes(),
        )
        .header("User-Agent", USER_AGENT)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("X-Requested-With", "XMLHttpRequest")
        .header(
            "X-Ajax-Referer",
            format!("{}{CATALOG_PATH}", self.base_url()),
        );
        let response = self.net.send(request).await?.success()?;
        let result: SearchDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(self.parse_search(&result.template_html))
    }

    fn catalog_url(&self, page: i32, state: &SearchState) -> String {
        let mut url = format!("{}{CATALOG_PATH}", self.base_url());
        let mut first = true;
        if page > 1 {
            append_param(&mut url, &mut first, "page", &page.to_string());
        }
        for (name, value) in state.params() {
            append_param(&mut url, &mut first, &name, &value);
        }
        url
    }

    fn manga_url(base_url: &str, manga: &SManga) -> String {
        format!("{base_url}/manga{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
        chapter
            .memo
            .get("viewUrl")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| SourceError::Other("Обновите список глав!".to_owned()))
    }
}

fn empty_manga() -> SManga {
    SManga {
        url: String::new(),
        title: None,
        thumbnail_url: None,
        author: None,
        artist: None,
        description: None,
        genre: None,
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn html_selector(css: &str) -> Result<scraper::Selector, SourceError> {
    scraper::Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn has_forward_link(document: &Html) -> bool {
    let Ok(links) = html_selector("a") else {
        return false;
    };
    document.select(&links).any(|link| {
        link.children().any(|child| {
            matches!(child.value(), scraper::Node::Text(text) if text.text.to_lowercase().contains("вперёд"))
        })
    })
}

fn select_first<'a>(element: ElementRef<'a>, css: &str) -> Option<ElementRef<'a>> {
    let selector = scraper::Selector::parse(css).ok()?;
    element.select(&selector).next()
}

fn text_of(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn id_from_href(href: &str) -> Option<String> {
    let before = href.split('?').next().unwrap_or(href);
    let id = before
        .trim_end_matches('/')
        .rsplit('.')
        .next()
        .unwrap_or_default();
    if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some(id.to_owned())
}

fn first_non_empty(first: String, second: String) -> String {
    if first.is_empty() { second } else { first }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 0..=10 before cast"
)]
fn rating_stars(rating: f64) -> String {
    let halves = (rating - 0.5).ceil().clamp(0.0, 10.0) as usize;
    format!(
        "{}{}{}",
        "★".repeat(halves / 2),
        "✬".repeat(halves % 2),
        "☆".repeat(5 - halves.div_ceil(2))
    )
}

fn form_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match char::from(byte) {
            ' ' => out.push('+'),
            ch if (0x20..0x7f).contains(&byte) && !FORM_ENCODE_SET.contains(&ch) => out.push(ch),
            _ => {
                out.push('%');
                let _formatted = write!(out, "{byte:02X}");
            }
        }
    }
    out
}

fn append_param(url: &mut String, first: &mut bool, name: &str, value: &str) {
    url.push(if *first { '?' } else { '&' });
    *first = false;
    url.push_str(&form_encode(name));
    url.push('=');
    url.push_str(&form_encode(value));
}

#[async_trait]
impl Source for Desu {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.settings.preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.settings.set(position, value);
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let state = SearchState {
            order: ORDER_POPULAR,
            ..SearchState::default()
        };
        let url = self.catalog_url(page, &state);
        let document = Html::parse_document(&self.fetch_text(&url).await?);
        self.parse_catalog(&document)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let state = SearchState {
            order: ORDER_UPDATED,
            ..SearchState::default()
        };
        let url = self.catalog_url(page, &state);
        let document = Html::parse_document(&self.fetch_text(&url).await?);
        self.parse_catalog(&document)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[ext_common::api::FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.is_empty() {
            return self.search_by_query(page, query).await;
        }
        let mut state = SearchState::default();
        for change in filters {
            state.apply(change);
        }
        let url = self.catalog_url(page, &state);
        let document = Html::parse_document(&self.fetch_text(&url).await?);
        self.parse_catalog(&document)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let base_url = self.base_url();
        let detail_url = format!("{base_url}{API_URL}{}/", manga.url);
        let chapters_url = format!("{base_url}{API_URL}{}/chapters", manga.url);
        let details = if fetch_details {
            let body = self.fetch_text(&detail_url).await?;
            let wrapper: InfoWrapper<MangaDet> = serde_json::from_str(&body)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            Some(wrapper.manga)
        } else {
            None
        };
        let new_chapters = if fetch_chapters {
            let body = self.fetch_text(&chapters_url).await?;
            let wrapper: SeriesWrapper = serde_json::from_str(&body)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            Some(
                wrapper
                    .chapters
                    .into_iter()
                    .map(|chapter| {
                        let full_number = format!("{}. Глава {}", chapter.volume, chapter.number);
                        let name = chapter.title.as_ref().map_or_else(
                            || full_number.clone(),
                            |title| format!("{full_number} {title}"),
                        );
                        let mut memo = Map::new();
                        memo.insert("mangaUrl".to_owned(), Value::from(manga.url.clone()));
                        memo.insert("viewUrl".to_owned(), Value::from(chapter.view_url));
                        SChapter {
                            url: chapter.id.to_string(),
                            name,
                            volume: chapter.volume.parse::<i32>().ok().map(|v| v.to_string()),
                            number: Some(ext_common::metadata::chapter_number_string(
                                chapter.number.parse().ok().unwrap_or(f64::NAN),
                            )),
                            chapter_number: chapter.number.parse::<f32>().unwrap_or(-1.0),
                            scanlator: None,
                            date_upload: chapter.publish_date.saturating_mul(1000),
                            memo,
                            ..Default::default()
                        }
                    })
                    .collect(),
            )
        } else {
            None
        };
        let updated_manga = details.map_or_else(
            || manga.clone(),
            |details| {
                let mut parsed = self.to_smanga(&details);
                parsed.url.clone_from(&manga.url);
                parsed
            },
        );
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: new_chapters.unwrap_or(chapters),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base_url = self.base_url();
        Ok((
            manga.map(|manga| Self::manga_url(&base_url, manga)),
            chapters
                .iter()
                .map(|chapter| Self::chapter_url(chapter).ok())
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let title_id = chapter
            .memo
            .get("mangaUrl")
            .and_then(Value::as_str)
            .map(|url| url.trim_start_matches('/').to_owned())
            .ok_or_else(|| SourceError::Other("Обновите список глав!".to_owned()))?;
        let chapter_id = &chapter.url;
        let url = format!(
            "{}{API_URL}{title_id}/chapters/{chapter_id}",
            self.base_url()
        );
        let body = self.fetch_text(&url).await?;
        let wrapper: ChapterWrapper =
            serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(wrapper
            .chapter
            .pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.url.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<ext_common::api::Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self
            .net
            .send(Request::get(url).header("User-Agent", USER_AGENT))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<ext_common::api::Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url).header("User-Agent", USER_AGENT))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_values_use_okhttp_form_encoding() {
        assert_eq!(form_encode("/manga/"), "%2Fmanga%2F");
        assert_eq!(form_encode("a b"), "a+b");
        assert_eq!(form_encode("100%"), "100%25");
    }

    #[test]
    fn ids_come_from_the_trailing_number() {
        assert_eq!(
            id_from_href("manga/secret-class.2273/"),
            Some("2273".to_owned())
        );
        assert_eq!(
            id_from_href("manga/slug.6423/?x=1"),
            Some("6423".to_owned())
        );
        assert_eq!(id_from_href("manga/slug/"), None);
    }

    #[test]
    fn catalog_urls_put_the_page_first() {
        let mut state = SearchState::default();
        *state.statuses.first_mut().unwrap() = true;
        let mut url = String::from("https://desu.uno/manga/");
        let mut first = true;
        append_param(&mut url, &mut first, "page", "2");
        for (name, value) in state.params() {
            append_param(&mut url, &mut first, &name, &value);
        }
        assert_eq!(
            url,
            "https://desu.uno/manga/?page=2&status=ongoing&order_by=popular"
        );
    }
}
