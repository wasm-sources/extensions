#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{NaiveDateTime, TimeZone as _};
use chrono_tz::Europe::Paris;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::Html;
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://aralosbd.fr";
const SOURCE_ID: i64 = 7_086_384_324_753_337_104;
const DATE_FORMAT: &str = "%Y-%m-%d %H:%M:%S";
const NULL_POINTER: &str = "java.lang.NullPointerException: null";

static LINK_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\[([^]]+)\]\(([^)]+)\)").ok());
static BOLD_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\*+(?-u:\s*)([^*]*)(?-u:\s*)\*+").ok());
static ITALIC_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"_+(?-u:\s*)([^_]*)(?-u:\s*)_+").ok());
static ICON_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r":+[a-zA-Z]+:").ok());

#[derive(Deserialize)]
struct SearchResult {
    page_count: i32,
    mangas: Vec<SearchManga>,
}

#[derive(Deserialize)]
struct SearchManga {
    icon: String,
    title: String,
    id: i64,
}

#[derive(Deserialize)]
struct MangaDto {
    main_title: String,
    #[serde(default)]
    fulldescription: Option<String>,
    description: String,
    #[serde(default)]
    authors: Option<Vec<Named>>,
    #[serde(default)]
    tags: Option<Vec<Tagged>>,
    icon: String,
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

#[derive(Deserialize)]
struct Tagged {
    tag: String,
}

#[derive(Deserialize)]
struct ChapterDto {
    #[serde(rename = "chapter_number")]
    number: String,
    #[serde(rename = "chapter_title")]
    title: String,
    #[serde(default, rename = "chapter_translator")]
    translator: Option<String>,
    #[serde(rename = "chapter_id")]
    id: i64,
    #[serde(rename = "chapter_released")]
    released: i64,
    #[serde(default, rename = "chapter_release_time")]
    release_time: Option<String>,
}

#[derive(Deserialize)]
struct PagesDto {
    links: Vec<String>,
}

pub struct AralosBD {
    info: SourceInfo,
    net: Net,
}

impl AralosBD {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "AralosBD".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("AralosBD ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn search_mangas(&self, url: String, page: i32) -> Result<MangasPage, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let result: SearchResult = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mangas = result
            .mangas
            .into_iter()
            .map(|manga| SManga {
                url: format!("{BASE_URL}/manga/display?id={}", manga.id),
                title: Some(manga.title),
                thumbnail_url: Some(format!("{BASE_URL}/{}", manga.icon)),
                ..SManga::default()
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: page < result.page_count,
        })
    }

    async fn fetch_manga(&self, id: i64, manga: SManga) -> Result<SManga, SourceError> {
        let url = format!("{BASE_URL}/manga/api?get=manga&id={id}");
        let response = self.net.send(Request::get(url)).await?.success()?;
        let dto: MangaDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(apply_manga(dto, manga))
    }

    async fn fetch_chapters(&self, id: i64) -> Result<Vec<SChapter>, SourceError> {
        let url = format!("{BASE_URL}/manga/api?get=chapters&manga={id}");
        let response = self.net.send(Request::get(url)).await?.success()?;
        let chapters: Vec<ChapterDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(chapters
            .into_iter()
            .filter(|chapter| chapter.released == 1)
            .map(|chapter| SChapter {
                url: format!("{BASE_URL}/manga/chapter?id={}", chapter.id),
                name: format!("{} - {}", chapter.number, chapter.title),
                date_upload: parse_date(chapter.release_time.as_deref()),
                scanlator: chapter.translator,
                ..SChapter::default()
            })
            .collect())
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
impl Source for AralosBD {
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
        let url = format!(
            "{BASE_URL}/manga/search?s=sort:allviews;limit:24;-id:3;page:{};order:desc",
            page - 1
        );
        self.search_mangas(url, page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{BASE_URL}/manga/search?s=sort:id;limit:24;-id:3;page:{};order:desc",
            page - 1
        );
        self.search_mangas(url, page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{BASE_URL}/manga/search?s=page:{};sort:id;order:desc;text:{query}",
            page - 1
        );
        self.search_mangas(canonical_url(&url)?, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = query_id(&manga.url)?;
        let updated_manga = if fetch_details {
            let mut updated = self.fetch_manga(id, manga).await?;
            updated.initialized = true;
            updated
        } else {
            manga
        };
        let updated_chapters = if fetch_chapters {
            self.fetch_chapters(id).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| manga.url.clone());
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter.url.clone()))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let id = query_id(&chapter.url)?;
        let url = format!("{BASE_URL}/manga/api?get=pages&chapter={id}");
        let response = self.net.send(Request::get(url)).await?.success()?;
        let pages: PagesDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(pages
            .links
            .into_iter()
            .enumerate()
            .map(|(index, link)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{BASE_URL}/{link}")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other(NULL_POINTER.to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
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

fn apply_manga(dto: MangaDto, manga: SManga) -> SManga {
    let full = dto.fulldescription.unwrap_or_default();
    SManga {
        title: Some(dto.main_title),
        author: dto.authors.map(join_names),
        description: Some(clean_string(&format!("{}\n\n{full}", dto.description))),
        genre: dto.tags.map(join_tags),
        thumbnail_url: Some(format!("{BASE_URL}/{}", dto.icon)),
        ..manga
    }
}

fn join_names(items: Vec<Named>) -> String {
    items
        .into_iter()
        .map(|item| item.name)
        .collect::<Vec<_>>()
        .join(", ")
}

fn join_tags(items: Vec<Tagged>) -> String {
    items
        .into_iter()
        .map(|item| item.tag)
        .collect::<Vec<_>>()
        .join(", ")
}

fn query_id(raw_url: &str) -> Result<i64, SourceError> {
    let url = Url::parse(raw_url).map_err(|error| SourceError::Other(error.to_string()))?;
    url.query_pairs()
        .find(|(key, _)| key == "id")
        .and_then(|(_, value)| value.parse::<i64>().ok())
        .ok_or_else(|| SourceError::Other(NULL_POINTER.to_owned()))
}

fn canonical_url(raw: &str) -> Result<String, SourceError> {
    Url::parse(raw)
        .map(|url| url.to_string())
        .map_err(|error| SourceError::Other(error.to_string()))
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(text) = raw else {
        return 0;
    };
    NaiveDateTime::parse_from_str(text, DATE_FORMAT)
        .ok()
        .and_then(|date| Paris.from_local_datetime(&date).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

fn clean_string(input: &str) -> String {
    let unescaped = unescape_entities(input);
    let before = unescaped
        .split_once("---")
        .map_or(unescaped.as_str(), |(head, _)| head);
    let linked = replace(&LINK_RE, before, "$2");
    let bold = replace(&BOLD_RE, &linked, "$1");
    let italic = replace(&ITALIC_RE, &bold, "$1");
    replace(&ICON_RE, &italic, "").trim().to_owned()
}

fn replace(pattern: &LazyLock<Option<Regex>>, text: &str, with: &str) -> String {
    pattern.as_ref().map_or_else(
        || text.to_owned(),
        |regex| regex.replace_all(text, with).into_owned(),
    )
}

fn unescape_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let sentinel = '\u{E000}';
    let escaped = text.replace('<', &sentinel.to_string());
    let fragment = Html::parse_fragment(&escaped);
    let decoded: String = fragment.root_element().text().collect();
    decoded.replace(sentinel, "<")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_string_applies_the_markdown_rules() {
        assert_eq!(
            clean_string("A **bold** and _italic_ *word* :icon: [link](https://x/y) tail"),
            "A bold and italic word  https://x/y tail"
        );
        assert_eq!(
            clean_string("keep &quot;quotes&quot; &amp; &#039;apos&#039;"),
            "keep \"quotes\" & 'apos'"
        );
        assert_eq!(clean_string("visible---hidden"), "visible");
        assert_eq!(clean_string("  padded  "), "padded");
    }

    #[test]
    fn bold_keeps_inner_spacing() {
        assert_eq!(clean_string("a ** padded ** b"), "a padded  b");
    }

    #[test]
    fn dates_use_paris_time() {
        assert_eq!(parse_date(Some("2024-01-15 12:00:00")), 1_705_316_400_000);
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("nope")), 0);
    }

    #[test]
    fn query_ids_are_read_from_the_url() {
        assert_eq!(
            query_id("https://aralosbd.fr/manga/display?id=12").ok(),
            Some(12)
        );
        assert_eq!(
            query_id("https://aralosbd.fr/manga/zzzz-missing").ok(),
            None
        );
    }

    #[test]
    fn search_urls_are_canonicalized() {
        assert_eq!(
            canonical_url("https://aralosbd.fr/manga/search?s=page:0;sort:id;text:a b").ok(),
            Some("https://aralosbd.fr/manga/search?s=page:0;sort:id;text:a%20b".to_owned())
        );
    }
}
