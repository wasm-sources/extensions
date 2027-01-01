#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::form_urlencoded;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://play.mobilelegends.com";
const API_URL: &str = "https://api.mobilelegends.com";
const SOURCE_ID: i64 = 1_211_137_741_907_860_722;
const TYPE_COMIC: i32 = 3;
const SORT_NEWEST: i32 = 1;
const SORT_POPULARITY: i32 = 3;
const PAGE_SIZE: i32 = 5;

pub struct MLBBLore {
    info: SourceInfo,
    net: Net,
}

impl MLBBLore {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MLBB Lore Comics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MLBB Lore Comics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn post_json<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        pairs: &[(&str, String)],
    ) -> Result<T, SourceError> {
        let body: String = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs)
            .finish();
        let response = self
            .net
            .send(Request::post(format!("{API_URL}{path}"), body.into_bytes()))
            .await?
            .success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_detail(&self, id: &str) -> Result<Option<AlbumDetail>, SourceError> {
        let response: ApiDetailResponse = self
            .post_json(
                "/lore/album/detail",
                &[
                    ("id", id.to_owned()),
                    ("lang", "en".to_owned()),
                    ("token", String::new()),
                ],
            )
            .await?;
        Ok(response.data)
    }

    async fn fetch_list(&self, page: i32, sort: i32) -> Result<MangasPage, SourceError> {
        let response: ApiListResponse = self
            .post_json(
                "/lore/album/list",
                &[
                    ("type", TYPE_COMIC.to_string()),
                    ("sort", sort.to_string()),
                    ("page", page.to_string()),
                    ("page_size", PAGE_SIZE.to_string()),
                    ("lang", "en".to_owned()),
                    ("token", String::new()),
                ],
            )
            .await?;
        let has_next_page = response.data.len() >= usize::try_from(PAGE_SIZE).unwrap_or(0);
        let mangas = response
            .data
            .iter()
            .filter(|entry| entry.is_comic())
            .map(AlbumEntry::to_smanga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }
}

fn to_absolute_url(raw: &str) -> String {
    if raw.starts_with("//") {
        format!("https:{raw}")
    } else {
        raw.to_owned()
    }
}

#[derive(Deserialize)]
struct ApiListResponse {
    #[serde(default)]
    data: Vec<AlbumEntry>,
}

#[derive(Deserialize)]
struct ApiDetailResponse {
    #[serde(default)]
    data: Option<AlbumDetail>,
}

#[derive(Deserialize)]
struct AlbumEntry {
    #[serde(default)]
    id: i32,
    #[serde(rename = "type", default)]
    kind: i32,
    #[serde(default)]
    title: String,
    #[serde(rename = "hero_name", default)]
    hero_name: String,
    #[serde(default)]
    thumb: String,
}

impl AlbumEntry {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.title.clone()),
            author: Some(self.hero_name.trim().to_owned()),
            thumbnail_url: Some(to_absolute_url(&self.thumb)),
            ..SManga::default()
        }
    }

    fn is_comic(&self) -> bool {
        self.kind == TYPE_COMIC
    }
}

#[derive(Deserialize)]
struct AlbumDetail {
    #[serde(default)]
    id: i32,
    #[serde(default)]
    title: String,
    #[serde(rename = "hero_name", default)]
    hero_name: String,
    #[serde(default)]
    thumb: String,
    #[serde(rename = "share_content", default)]
    share_content: String,
    #[serde(rename = "comic_content", default)]
    comic_content: Vec<String>,
}

impl AlbumDetail {
    fn to_smanga(&self) -> SManga {
        SManga {
            title: Some(self.title.clone()),
            author: Some(self.hero_name.trim().to_owned()),
            thumbnail_url: Some(to_absolute_url(&self.thumb)),
            description: Some(self.share_content.clone()),
            status: 2,
            initialized: true,
            ..SManga::default()
        }
    }

    fn to_schapter(&self) -> SChapter {
        SChapter {
            url: self.id.to_string(),
            name: "Chapter 1".to_owned(),
            chapter_number: 1.0,
            ..SChapter::default()
        }
    }
}

#[async_trait]
impl Source for MLBBLore {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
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
        self.fetch_list(page, SORT_POPULARITY).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list(page, SORT_NEWEST).await
    }

    async fn search(
        &self,
        page: i32,
        _query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.fetch_list(page, SORT_POPULARITY).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let Some(detail) = self.fetch_detail(&manga.url).await? else {
            let mut unchanged = manga;
            unchanged.initialized = true;
            return Ok(MangaUpdate {
                manga: unchanged,
                chapters: Vec::new(),
                related: None,
            });
        };
        let mut updated = detail.to_smanga();
        updated.url.clone_from(&manga.url);
        Ok(MangaUpdate {
            manga: updated,
            chapters: vec![detail.to_schapter()],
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
        let Some(detail) = self.fetch_detail(&chapter.url).await? else {
            return Ok(Vec::new());
        };
        Ok(detail
            .comic_content
            .iter()
            .enumerate()
            .map(|(index, raw)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(to_absolute_url(raw)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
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

    #[test]
    fn protocol_relative_urls_gain_https() {
        assert_eq!(
            to_absolute_url("//cdn.example/a.png"),
            "https://cdn.example/a.png"
        );
        assert_eq!(
            to_absolute_url("https://cdn.example/a.png"),
            "https://cdn.example/a.png"
        );
    }

    #[test]
    fn form_bodies_are_encoded_like_okhttp() {
        let body: String = form_urlencoded::Serializer::new(String::new())
            .extend_pairs([("id", "/zzzz-missing"), ("lang", "en"), ("token", "")])
            .finish();
        assert_eq!(body, "id=%2Fzzzz-missing&lang=en&token=");
    }
}
