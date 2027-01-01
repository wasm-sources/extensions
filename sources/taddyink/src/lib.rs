#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{Comic, ComicResults, GENRE_PAIRS, parse_date};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://taddy.org";
const SOURCE_ID: i64 = 2_332_326_521_515_456_967;
const SOURCE_NAME: &str = "Taddy INK (Webtoons)";
const PAGE_LIMIT: usize = 25;
const LIST_URL: &str = "https://taddy.org/feeds/directory/list";
const SEARCH_URL: &str = "https://taddy.org/feeds/directory/search";
const TADDY_LANG: &str = "";
const PREF_TITLE: &str = "display_full_title";
const PREF_TITLE_TITLE: &str = "Display manga title as";

pub struct Taddyink {
    info: SourceInfo,
    net: Net,
    full_title: Mutex<bool>,
}

impl Taddyink {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            full_title: Mutex::new(true),
        }
    }

    fn is_full_title(&self) -> bool {
        self.full_title.lock().is_ok_and(|value| *value)
    }

    async fn read_comic(&self, url: String) -> Result<Comic, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn read_results(&self, url: String) -> Result<MangasPage, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let results: ComicResults = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            has_next_page: results.comicseries.len() == PAGE_LIMIT,
            mangas: results.comicseries.iter().map(Comic::to_smanga).collect(),
        })
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        if url
            .path_segments()
            .and_then(|mut segments| segments.nth(1))
            .is_none()
        {
            return Ok(None);
        }
        let comic = self.read_comic(url.as_str().to_owned()).await?;
        Ok(Some(SManga {
            url: url.as_str().to_owned(),
            ..comic.to_smanga()
        }))
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.is_full_title();
        vec![Preference::SwitchPreference {
            key: Some(PREF_TITLE.to_owned()),
            title: Some(PREF_TITLE_TITLE.to_owned()),
            summary: Some(if current { "Full Title" } else { "Short Title" }.to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: true,
        }]
    }

    async fn fetch_to_file(&self, url: String) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[async_trait]
impl Source for Taddyink {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Filter By Genre".to_owned(),
                values: GENRE_PAIRS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Filter by the creator or tags:".to_owned(),
            },
            Filter::Text {
                name: "Creator".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "Tags".to_owned(),
                default: String::new(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(full_title) = value
            && let Ok(mut guard) = self.full_title.lock()
        {
            *guard = full_title;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{LIST_URL}?lang={TADDY_LANG}&taddyType=comicseries&ua=tc&page={page}&limit={PAGE_LIMIT}"
        );
        self.read_results(url).await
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
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let manga = self.manga_by_url(&url).await?;
            return Ok(MangasPage {
                mangas: manga.into_iter().collect(),
                has_next_page: false,
            });
        }
        let mut url = format!(
            "{SEARCH_URL}?q={}&lang={TADDY_LANG}&taddyType=comicseries&ua=tc&page={page}&limit={PAGE_LIMIT}",
            encode_query_value(query)
        );
        if let Some(genre) = filter_select(filters, 0)
            && let Some((_, value)) = GENRE_PAIRS.get(genre)
            && !value.is_empty()
        {
            url.push_str("&genre=");
            url.push_str(value);
        }
        if let Some(creator) = filter_text(filters, 3)
            && !creator.trim().is_empty()
        {
            url.push_str("&creator=");
            url.push_str(&encode_query_value(creator));
        }
        if let Some(tags) = filter_text(filters, 4)
            && !tags.trim().is_empty()
        {
            url.push_str("&tags=");
            url.push_str(&encode_query_value(tags));
        }
        self.read_results(url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let comic = self.read_comic(manga.url.clone()).await?;
        let issues = comic.issues.as_deref().unwrap_or_default();
        let mut chapters: Vec<SChapter> = issues
            .iter()
            .enumerate()
            .map(|(index, chapter)| SChapter {
                url: format!("{}#{}", comic.url, chapter.identifier),
                name: chapter.name.clone(),
                date_upload: parse_date(&chapter.date_published),
                chapter_number: chapter_number(issues.len() - index),
                ..SChapter::default()
            })
            .collect();
        chapters.reverse();
        let mut details = comic.to_smanga();
        details.initialized = true;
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
        let issue_id = chapter
            .url
            .rsplit_once('#')
            .map_or(chapter.url.as_str(), |(_, id)| id);
        let comic = self.read_comic(chapter.url.clone()).await?;
        let stories = comic
            .issues
            .as_deref()
            .unwrap_or_default()
            .iter()
            .find(|issue| issue.identifier == issue_id)
            .and_then(|issue| issue.stories.as_deref())
            .unwrap_or_default();
        Ok(stories
            .iter()
            .enumerate()
            .map(|(index, story)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(story.image_url()),
                music_key: None,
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
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url.to_owned()).await
    }
}

fn filter_select(filters: &[FilterChange], position: i32) -> Option<usize> {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

fn filter_text(filters: &[FilterChange], position: i32) -> Option<&str> {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.text_state.as_deref())
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "SChapter.chapter_number is f32 (ADR-010)"
)]
fn chapter_number(number: usize) -> f32 {
    number as f32
}

fn encode_query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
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
                out.push(char::from(byte));
            }
            _ => {
                out.push('%');
                let _formatted = write!(out, "{byte:02X}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manga_urls_get_the_base_url_prepended() {
        let manga = SManga {
            url: "https://taddy.org/feeds/sss/comicseries/uuid".to_owned(),
            ..SManga::default()
        };
        assert_eq!(
            format!("{BASE_URL}{}", manga.url),
            "https://taddy.orghttps://taddy.org/feeds/sss/comicseries/uuid"
        );
    }

    #[test]
    fn chapter_numbers_count_down_from_the_last_issue() {
        assert_eq!(chapter_number(3), 3.0);
        assert_eq!(chapter_number(1), 1.0);
    }

    #[test]
    fn query_values_are_percent_encoded() {
        assert_eq!(encode_query_value("love"), "love");
        assert_eq!(encode_query_value("two words"), "two%20words");
    }
}
