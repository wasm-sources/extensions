#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://leslie-victims.pages.dev";
const SOURCE_ID: i64 = 1_228_130_671_216_317_629;
const NAME: &str = "Leslie&Victims";
const MAX_PAGES: u32 = 150;

const URL_COMPONENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'\'')
    .add(b'<')
    .add(b'>')
    .add(b'#')
    .add(b'&')
    .add(b'=')
    .add(b'(')
    .add(b')')
    .add(b'%')
    .add(b'+');

#[derive(Deserialize)]
struct LibraryEntry {
    id: String,
    title: String,
    cover: String,
    chapters: Vec<String>,
    #[serde(default, rename = "chapter_roots")]
    chapter_roots: HashMap<String, ChapterRoot>,
}

#[derive(Deserialize)]
struct ChapterRoot {
    url: String,
    mode: String,
    data: Value,
}

impl LibraryEntry {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/?series={}", encode(&self.id)),
            title: Some(self.title.clone()),
            thumbnail_url: Some(format!("{BASE_URL}/{}", self.cover)),
            initialized: true,
            ..SManga::default()
        }
    }

    fn chapters(&self) -> Vec<SChapter> {
        self.chapters
            .iter()
            .rev()
            .map(|chapter_id| SChapter {
                url: format!("/?series={}&ch={}", encode(&self.id), encode(chapter_id)),
                name: format!("Chapter {chapter_id}"),
                chapter_number: chapter_id
                    .split(' ')
                    .next()
                    .and_then(|number| number.parse::<f32>().ok())
                    .unwrap_or(-1.0),
                ..SChapter::default()
            })
            .collect()
    }

    fn chapter_root(&self, chapter_id: &str) -> Option<&ChapterRoot> {
        self.chapter_roots.get(chapter_id)
    }
}

pub struct LeslieAndVictims {
    info: SourceInfo,
    net: Net,
}

impl LeslieAndVictims {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn fetch_library(&self) -> Result<Vec<LibraryEntry>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/manga.json")))
            .await?
            .success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("parse error: {error}")))
    }

    async fn find_entry(&self, series_id: &str) -> Result<LibraryEntry, SourceError> {
        self.fetch_library()
            .await?
            .into_iter()
            .find(|entry| entry.id == series_id)
            .ok_or_else(|| SourceError::Other(format!("Series not found: {series_id}")))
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

fn encode(value: &str) -> String {
    utf8_percent_encode(value, URL_COMPONENT).to_string()
}

fn query_parameter(url: &Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.into_owned())
}

fn chapter_pages(root: &ChapterRoot) -> Result<Vec<Page>, SourceError> {
    let pages = match root.mode.as_str() {
        "list" => {
            let files: Vec<String> = serde_json::from_value(root.data.clone())
                .map_err(|error| SourceError::Other(error.to_string()))?;
            files
                .iter()
                .enumerate()
                .map(|(index, file)| Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(format!("{}/{file}", root.url)),
                    music_key: None,
                })
                .collect()
        }
        "count" => {
            let count: u32 = serde_json::from_value(root.data.clone())
                .map_err(|error| SourceError::Other(error.to_string()))?;
            (1..=count)
                .map(|number| Page {
                    index: i32::try_from(number - 1).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(format!("{}/{number:02}.webp", root.url)),
                    music_key: None,
                })
                .collect()
        }
        _ => Vec::new(),
    };
    Ok(pages)
}

fn content_type(response: &ext_common::Response) -> String {
    response
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .map_or_else(String::new, |(_, value)| value.clone())
}

#[async_trait]
impl Source for LeslieAndVictims {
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: self
                .fetch_library()
                .await?
                .iter()
                .map(LibraryEntry::to_smanga)
                .collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let needle = query.to_lowercase();
        let mangas = self
            .fetch_library()
            .await?
            .iter()
            .filter(|entry| entry.title.to_lowercase().contains(&needle))
            .map(LibraryEntry::to_smanga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = Url::parse(&format!("{BASE_URL}{}", manga.url))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let series_id = query_parameter(&url, "series")
            .ok_or_else(|| SourceError::Other("Invalid manga URL".to_owned()))?;
        let entry = self.find_entry(&series_id).await?;
        Ok(MangaUpdate {
            manga: entry.to_smanga(),
            chapters: entry.chapters(),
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
        let url = Url::parse(&format!("{BASE_URL}{}", chapter.url))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let series_id = query_parameter(&url, "series")
            .ok_or_else(|| SourceError::Other("Missing series ID in chapter URL".to_owned()))?;
        let chapter_id = query_parameter(&url, "ch")
            .ok_or_else(|| SourceError::Other("Missing chapter ID in chapter URL".to_owned()))?;

        if let Some(root) = self.find_entry(&series_id).await?.chapter_root(&chapter_id) {
            return chapter_pages(root);
        }

        let base = format!(
            "{BASE_URL}/content/{}/{}",
            encode(&series_id),
            encode(&chapter_id)
        );
        let mut pages = Vec::new();
        let mut page_number: u32 = 1;
        while page_number <= MAX_PAGES {
            let image_url = format!("{base}/{page_number:02}.webp");
            let mut request = Request::get(&image_url);
            "HEAD".clone_into(&mut request.method);
            let response = self.net.send(request).await?;
            let successful = (200..300).contains(&response.code);
            if successful && content_type(&response).starts_with("image") {
                pages.push(Page {
                    index: i32::try_from(page_number - 1).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                });
                page_number += 1;
            } else {
                break;
            }
        }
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
    fn series_urls_encode_spaces_and_parentheses() {
        assert_eq!(encode("Accidental Love"), "Accidental%20Love");
        assert_eq!(
            encode("92 (Content Warning)"),
            "92%20%28Content%20Warning%29"
        );
        assert_eq!(
            encode("91.5 Special Smut Episode 3"),
            "91.5%20Special%20Smut%20Episode%203"
        );
    }

    #[test]
    fn chapter_numbers_come_from_the_leading_number() {
        let entry = LibraryEntry {
            id: "Series".to_owned(),
            title: "Series".to_owned(),
            cover: "content/Series/cover.webp".to_owned(),
            chapters: vec![
                "1".to_owned(),
                "34.5".to_owned(),
                "92 (Content Warning)".to_owned(),
            ],
            chapter_roots: HashMap::new(),
        };
        let chapters = entry.chapters();
        let numbers: Vec<f32> = chapters
            .iter()
            .map(|chapter| chapter.chapter_number)
            .collect();
        assert_eq!(numbers, [92.0, 34.5, 1.0]);
        assert_eq!(
            chapters.first().unwrap().name,
            "Chapter 92 (Content Warning)"
        );
        assert_eq!(
            chapters.first().unwrap().url,
            "/?series=Series&ch=92%20%28Content%20Warning%29"
        );
    }

    #[test]
    fn count_roots_number_the_pages() {
        let root = ChapterRoot {
            url: "https://pub.example/Series/10".to_owned(),
            mode: "count".to_owned(),
            data: Value::from(2),
        };
        let pages = chapter_pages(&root).unwrap();
        assert_eq!(
            pages.get(1).unwrap().image_url.as_deref(),
            Some("https://pub.example/Series/10/02.webp")
        );
    }
}
