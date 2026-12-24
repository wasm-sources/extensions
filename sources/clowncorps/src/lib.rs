#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{Local, NaiveDateTime, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 285_164_574_089_229_147;
const BASE_URL: &str = "https://clowncorps.net";
const CREATOR: &str = "Joe Chouinard";
const TEXT_INTERCEPTOR_HOST: &str = "tachiyomi-lib-textinterceptor";
const SETTING_SHOW_AUTHORS_NOTES: &str = "showAuthorsNotes";
const SETTING_CLEAR_CHAPTER_CACHE: &str = "clearChapterCache";
const VALUE_CONFIRM: &str = "yes";

#[derive(Clone)]
struct SerializableChapter {
    full_link: String,
    name: String,
    date_upload: i64,
}

pub struct Clowncorps {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    show_authors_notes: Mutex<bool>,
    chapter_cache: Mutex<Option<Vec<SerializableChapter>>>,
}

impl Clowncorps {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Clown Corps".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("Clown Corps ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            show_authors_notes: Mutex::new(false),
            chapter_cache: Mutex::new(None),
        }
    }

    fn manga() -> SManga {
        SManga {
            url: "/comic".to_owned(),
            title: Some("Clown Corps".to_owned()),
            thumbnail_url: Some(format!("{BASE_URL}/wp-content/uploads/2022/11/clowns41.jpg")),
            artist: Some(CREATOR.to_owned()),
            author: Some(CREATOR.to_owned()),
            description: Some(
                "Clown Corps is a comic about crime-fighting clowns.\nIt's pronounced \"core.\" Like marine corps."
                    .to_owned(),
            ),
            genre: None,
            status: 1,
            update_strategy: ext_common::api::UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn authors_notes_enabled(&self) -> bool {
        self.show_authors_notes.lock().is_ok_and(|guard| *guard)
    }

    async fn get_document(&self, url: String) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn fetch_chapter_webpage(&self, index: i32) -> Result<Html, SourceError> {
        self.get_document(format!("{BASE_URL}/comic/page/{index}/"))
            .await
    }

    fn preferences_list(&self) -> Vec<Preference> {
        let notes = self.authors_notes_enabled();
        vec![
            Preference::SwitchPreference {
                key: Some(SETTING_SHOW_AUTHORS_NOTES.to_owned()),
                title: Some("Show author's notes".to_owned()),
                summary: Some(
                    "Enable to see the author's notes at the end of chapters (if they're there)."
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(notes),
                default: false,
            },
            Preference::MultiSelectListPreference {
                key: Some(SETTING_CLEAR_CHAPTER_CACHE.to_owned()),
                title: Some("Clear chapter cache".to_owned()),
                summary: Some(
                    "Clears the chapter cache, forcing a full re-fetch from the website."
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(Vec::new()),
                default: Some(Vec::new()),
                dialog_title: Some("Are you sure you want to clear the chapter cache?".to_owned()),
                dialog_message: None,
                entries: vec!["Yes, I'm sure".to_owned()],
                entry_values: vec![VALUE_CONFIRM.to_owned()],
            },
        ]
    }
}

#[async_trait]
impl Source for Clowncorps {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: vec![Self::manga()],
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        _query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.popular(page).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences_list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        match (position, value) {
            (0, PrefValue::Bool(enabled)) => {
                if let Ok(mut guard) = self.show_authors_notes.lock() {
                    *guard = enabled;
                }
            }
            (1, PrefValue::Multi(values)) => {
                if values.iter().any(|value| value == VALUE_CONFIRM)
                    && let Ok(mut cache) = self.chapter_cache.lock()
                {
                    *cache = None;
                }
            }
            _ => {}
        }
        Ok(self.preferences_list())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _details: bool,
        chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !chapters_requested {
            return Ok(MangaUpdate {
                manga: Self::manga(),
                chapters,
                related: None,
            });
        }
        let (total_pages, first_page) = {
            let document = self
                .get_document(format!("{BASE_URL}{}", manga.url))
                .await?;
            (total_webpages(&document)?, extract_chapters(&document)?)
        };
        let mut all_chapters = self.cached_chapters();
        if merge_chapters(&mut all_chapters, first_page) {
            for index in 2..=total_pages {
                let found = {
                    let page = self.fetch_chapter_webpage(index).await?;
                    extract_chapters(&page)?
                };
                if !merge_chapters(&mut all_chapters, found) {
                    break;
                }
            }
        }
        if let Ok(mut slot) = self.chapter_cache.lock() {
            *slot = Some(all_chapters.clone());
        }
        let mut chapters = all_chapters
            .iter()
            .map(|chapter| SChapter {
                url: strip_domain(&chapter.full_link),
                name: chapter.name.clone(),
                chapter_number: -1.0,
                scanlator: None,
                date_upload: chapter.date_upload,
                memo: Map::new(),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        chapters.sort_by_key(|chapter| std::cmp::Reverse(chapter.date_upload));
        Ok(MangaUpdate {
            manga: Self::manga(),
            chapters,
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
        let document = self
            .get_document(format!("{BASE_URL}{}", chapter.url))
            .await?;
        let Some(image) = select_first(&document, "#comic img")? else {
            return Ok(Vec::new());
        };
        let url = image.attr("src").unwrap_or_default().to_owned();
        let mut pages = vec![Page {
            index: 0,
            url: String::new(),
            image_url: Some(url),
            music_key: None,
        }];
        if self.authors_notes_enabled() {
            let title = image.attr("title").unwrap_or_default();
            if is_generic_chapter_title(title) {
                return Ok(pages);
            }
            let local_url = format!(
                "http://{TEXT_INTERCEPTOR_HOST}/{}/{}",
                encode_uri(&format!("Author's Notes from {CREATOR}")),
                encode_uri(title)
            );
            pages.push(Page {
                index: 1,
                url: String::new(),
                image_url: Some(local_url),
                music_key: None,
            });
        }
        Ok(pages)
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
        if url.contains(TEXT_INTERCEPTOR_HOST) {
            return Err(SourceError::Unsupported);
        }
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _ = tx.send(100).await;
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

impl Clowncorps {
    fn cached_chapters(&self) -> Vec<SerializableChapter> {
        self.chapter_cache
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
            .unwrap_or_default()
    }
}

fn merge_chapters(
    existing: &mut Vec<SerializableChapter>,
    found: Vec<SerializableChapter>,
) -> bool {
    let mut added = false;
    for chapter in found {
        if !existing
            .iter()
            .any(|item| item.full_link == chapter.full_link)
        {
            existing.push(chapter);
            added = true;
        }
    }
    added
}

fn total_webpages(document: &Html) -> Result<i32, SourceError> {
    let indicator = select_first(document, "#paginav li.paginav-pages")?
        .ok_or_else(|| SourceError::Other("missing pagination".to_owned()))?;
    let text = normalized_text(indicator);
    text.split_whitespace()
        .last()
        .and_then(|part| part.parse::<i32>().ok())
        .ok_or_else(|| SourceError::Other("invalid pagination".to_owned()))
}

fn extract_chapters(document: &Html) -> Result<Vec<SerializableChapter>, SourceError> {
    let selector = parse_selector(".comic")?;
    let title_selector = parse_selector(".post-title a")?;
    let date_selector = parse_selector(".post-date")?;
    let time_selector = parse_selector(".post-time")?;
    let mut chapters = Vec::new();
    for comic in document.select(&selector) {
        let Some(link) = comic.select(&title_selector).next() else {
            return Err(SourceError::Other("missing chapter link".to_owned()));
        };
        let full_link = link.attr("href").unwrap_or_default().to_owned();
        let name = normalized_text(link);
        let date = comic.select(&date_selector).next().map(normalized_text);
        let time = comic.select(&time_selector).next().map(normalized_text);
        let date_upload = parse_chapter_date(
            format!("{} {}", date.unwrap_or_default(), time.unwrap_or_default()).trim(),
        );
        chapters.push(SerializableChapter {
            full_link,
            name,
            date_upload,
        });
    }
    Ok(chapters)
}

fn parse_chapter_date(text: &str) -> i64 {
    let Ok(naive) = NaiveDateTime::parse_from_str(text, "%B %d, %Y %I:%M %p") else {
        return 0;
    };
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn is_generic_chapter_title(title: &str) -> bool {
    let lower = title.to_lowercase();
    let parts = lower.split_whitespace().collect::<Vec<_>>();
    parts.len() == 4
        && parts[0] == "chapter"
        && parts[2] == "page"
        && parts[1].chars().all(|ch| ch.is_ascii_digit())
        && parts[3].chars().all(|ch| ch.is_ascii_digit())
        && !parts[1].is_empty()
        && !parts[3].is_empty()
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

fn encode_uri(value: &str) -> String {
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
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(*byte as char),
            _ => {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn select_first<'a>(
    document: &'a Html,
    css: &str,
) -> Result<Option<scraper::ElementRef<'a>>, SourceError> {
    Ok(document.select(&parse_selector(css)?).next())
}

fn normalized_text(element: scraper::ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_dates_use_the_local_clock() {
        let expected = Local
            .with_ymd_and_hms(2026, 12, 2, 0, 0, 0)
            .unwrap()
            .timestamp_millis();
        assert_eq!(parse_chapter_date("December 2, 2026 12:00 am"), expected);
        assert_eq!(parse_chapter_date("not a date"), 0);
    }

    #[test]
    fn author_note_titles_are_recognised() {
        assert!(is_generic_chapter_title("chapter 7 page 2"));
        assert!(is_generic_chapter_title("Chapter 70 Page 10"));
        assert!(!is_generic_chapter_title("A real author's note"));
    }

    #[test]
    fn domains_are_dropped_from_urls() {
        assert_eq!(
            strip_domain("https://clowncorps.net/comic/chapter-1/"),
            "/comic/chapter-1/"
        );
        assert_eq!(strip_domain("/comic/chapter-1/"), "/comic/chapter-1/");
    }
}
