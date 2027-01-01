#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod dto;
mod filters;
mod markdown;
mod proto;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{Chapter, MangaDetails};
use crate::proto::{write_int, write_message, write_text};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://comic-fuz.com";
const SOURCE_ID: i64 = 7_341_666_123_577_520_203;
const LOCK: &str = "\u{1F512} ";
const DEVICE_BROWSER: i64 = 2;

pub struct ComicFuz {
    info: SourceInfo,
    net: Net,
    now: Clock,
    hide_locked: AtomicBool,
}

impl ComicFuz {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "COMIC FUZ".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("COMIC FUZ ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            hide_locked: AtomicBool::new(true),
        }
    }

    fn api_url() -> String {
        format!("{}/v1", api_url(BASE_URL))
    }

    fn cdn_url() -> String {
        cdn_url(BASE_URL)
    }

    async fn fetch(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn post_raw(
        &self,
        url: &str,
        body: Vec<u8>,
    ) -> Result<ext_common::Response, SourceError> {
        self.net
            .send(
                Request::post(url, body)
                    .header("Content-Type", "application/x-protobuf")
                    .header("Accept", "application/x-protobuf"),
            )
            .await
    }

    async fn post(&self, url: &str, body: Vec<u8>) -> Result<Vec<u8>, SourceError> {
        Ok(self.post_raw(url, body).await?.success()?.body)
    }

    async fn search_request(
        &self,
        page: i32,
        query: &str,
    ) -> Result<(Vec<dto::Manga>, bool), SourceError> {
        let mut device = Vec::new();
        write_int(&mut device, 3, DEVICE_BROWSER);
        let mut body = Vec::new();
        write_message(&mut body, 1, &device);
        write_text(&mut body, 2, query.trim());
        write_int(&mut body, 4, i64::from(page));
        write_int(&mut body, 5, 1);
        let data = self
            .post(&format!("{}/search", Self::api_url()), body)
            .await?;
        let results = dto::search(&data)?;
        Ok((results.mangas, results.page_count > i64::from(page)))
    }

    async fn tag_request(&self, tag_id: i64) -> Result<Vec<dto::Manga>, SourceError> {
        let mut device = Vec::new();
        write_int(&mut device, 3, DEVICE_BROWSER);
        let mut body = Vec::new();
        write_message(&mut body, 1, &device);
        write_int(&mut body, 2, tag_id);
        let data = self
            .post(&format!("{}/manga_list", Self::api_url()), body)
            .await?;
        dto::manga_list(&data)
    }

    async fn details(&self, manga_id: i64) -> Result<MangaDetails, SourceError> {
        let mut device = Vec::new();
        write_int(&mut device, 3, DEVICE_BROWSER);
        let mut body = Vec::new();
        write_message(&mut body, 1, &device);
        write_int(&mut body, 2, manga_id);
        let data = self
            .post(&format!("{}/manga_detail", Self::api_url()), body)
            .await?;
        dto::manga_details(&data)
    }

    async fn viewer(&self, chapter_id: i64) -> Result<Vec<Page>, SourceError> {
        let mut device = Vec::new();
        write_int(&mut device, 3, DEVICE_BROWSER);
        let mut body = Vec::new();
        write_message(&mut body, 1, &device);
        write_int(&mut body, 2, 0);
        let mut points = Vec::new();
        write_int(&mut points, 1, 0);
        write_int(&mut points, 2, 0);
        write_message(&mut body, 3, &points);
        write_int(&mut body, 4, chapter_id);
        let response = self
            .post_raw(&format!("{}/web_manga_viewer_2", Self::api_url()), body)
            .await?;
        if matches!(response.code, 401 | 402) {
            return Ok(Vec::new());
        }
        let images = dto::viewer_pages(&response.success()?.body)?;
        let cdn = Self::cdn_url();
        Ok(images
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url(&cdn, image)),
                music_key: None,
            })
            .collect())
    }

    fn to_smanga(manga: &dto::Manga, details: Option<&MangaDetails>) -> SManga {
        let thumbnail = if manga.cover.is_empty() {
            None
        } else {
            Some(format!("{}{}", Self::cdn_url(), manga.cover))
        };
        let (genres, authors) = match details {
            Some(details) => (
                (!details.tags.is_empty()).then(|| details.tags.join(", ")),
                (!details.authors.is_empty()).then(|| details.authors.join(", ")),
            ),
            None => (None, None),
        };
        SManga {
            url: format!("/manga/{}", manga.id),
            title: Some(manga.title.clone()),
            thumbnail_url: thumbnail,
            description: markdown::description(&manga.description),
            genre: genres,
            author: authors,
            ..SManga::default()
        }
    }
}

fn api_url(base_url: &str) -> String {
    Url::parse(base_url).map_or_else(
        |_| "https://api.invalid".to_owned(),
        |parsed| format!("https://api.{}", parsed.host_str().unwrap_or_default()),
    )
}

fn cdn_url(base_url: &str) -> String {
    Url::parse(base_url).map_or_else(
        |_| "https://img.invalid".to_owned(),
        |parsed| format!("https://img.{}", parsed.host_str().unwrap_or_default()),
    )
}

fn image_url(cdn: &str, image: &dto::Image) -> String {
    let mut url = format!("{cdn}{}", image.url);
    if !image.encryption_key.is_empty() || !image.iv.is_empty() {
        let separator = if url.contains('?') { '&' } else { '?' };
        url.push(separator);
        url.push_str("key=");
        url.push_str(&image.encryption_key);
        url.push_str("&iv=");
        url.push_str(&image.iv);
    }
    url
}

fn parse_id(url: &str) -> Result<i64, SourceError> {
    let raw = url.rsplit('/').next().unwrap_or_default();
    raw.parse::<i64>()
        .map_err(|_error| SourceError::Other(format!("For input string: \"{raw}\"")))
}

fn to_schapter(chapter: &Chapter) -> SChapter {
    let name = if chapter.points > 0 {
        format!("{LOCK}{}", chapter.title)
    } else {
        chapter.title.clone()
    };
    SChapter {
        url: format!("/manga/viewer/{}", chapter.id),
        name,
        date_upload: date::parse_date(&chapter.date),
        ..SChapter::default()
    }
}

#[async_trait]
impl Source for ComicFuz {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filters())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::SwitchPreference {
            key: Some("hide_locked".into()),
            title: Some("Hide Locked Chapters".into()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(self.hide_locked.load(Ordering::Relaxed)),
            default: true,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let (0, PrefValue::Bool(hide)) = (position, value) {
            self.hide_locked.store(hide, Ordering::Relaxed);
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (mangas, has_next_page) = self.search_request(page, "").await?;
        Ok(MangasPage {
            mangas: mangas
                .iter()
                .map(|manga| Self::to_smanga(manga, None))
                .collect(),
            has_next_page,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mut device = Vec::new();
        write_int(&mut device, 3, DEVICE_BROWSER);
        let mut body = Vec::new();
        write_message(&mut body, 1, &device);
        write_int(&mut body, 2, date::day_of_week((self.now)()));
        let data = self
            .post(&format!("{}/mangas_by_day_of_week", Self::api_url()), body)
            .await?;
        let mangas = dto::manga_list(&data)?;
        Ok(MangasPage {
            mangas: mangas
                .iter()
                .map(|manga| Self::to_smanga(manga, None))
                .collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let tag = filters::selected_tag(changes);
        match tag {
            Some(tag_id) if query.trim().is_empty() => {
                let mangas = self.tag_request(tag_id).await?;
                Ok(MangasPage {
                    mangas: mangas
                        .iter()
                        .map(|manga| Self::to_smanga(manga, None))
                        .collect(),
                    has_next_page: false,
                })
            }
            _ => {
                let (mangas, has_next_page) = self.search_request(page, query).await?;
                Ok(MangasPage {
                    mangas: mangas
                        .iter()
                        .map(|manga| Self::to_smanga(manga, None))
                        .collect(),
                    has_next_page,
                })
            }
        }
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_id = parse_id(&manga.url)?;
        let details = self.details(manga_id).await?;
        let hide = self.hide_locked.load(Ordering::Relaxed);
        let chapters: Vec<SChapter> = details
            .chapters
            .iter()
            .filter(|c| !hide || c.points <= 0)
            .map(to_schapter)
            .collect();
        Ok(MangaUpdate {
            manga: SManga {
                initialized: true,
                ..Self::to_smanga(&details.manga, Some(&details))
            },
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
        let id = parse_id(&chapter.url)?;
        self.viewer(id).await
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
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
        let fetched = self.fetch(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_api_and_cdn_hosts_are_subdomains_of_the_base() {
        assert_eq!(
            api_url("https://comic-fuz.com"),
            "https://api.comic-fuz.com"
        );
        assert_eq!(
            cdn_url("https://comic-fuz.com"),
            "https://img.comic-fuz.com"
        );
    }

    #[test]
    fn image_urls_carry_the_key_and_iv_when_present() {
        let plain = dto::Image {
            url: "/a.webp".to_owned(),
            ..dto::Image::default()
        };
        assert_eq!(image_url("https://img.x", &plain), "https://img.x/a.webp");
        let encrypted = dto::Image {
            url: "/b.webp".to_owned(),
            iv: "iv".to_owned(),
            encryption_key: "key".to_owned(),
            ..dto::Image::default()
        };
        assert_eq!(
            image_url("https://img.x", &encrypted),
            "https://img.x/b.webp?key=key&iv=iv"
        );
    }

    #[test]
    fn chapter_ids_must_be_numbers() {
        assert!(parse_id("/manga/viewer/19852").is_ok_and(|id| id == 19_852));
        assert!(parse_id("/manga/zzzz-missing").is_err());
    }

    #[test]
    fn locked_chapters_are_marked() {
        let chapter = Chapter {
            id: 1,
            title: "第1話".to_owned(),
            date: "2019/12/15".to_owned(),
            points: 60,
        };
        let chapter = to_schapter(&chapter);
        assert_eq!(chapter.name, "🔒 第1話");
        assert_eq!(chapter.url, "/manga/viewer/1");
        assert_eq!(chapter.date_upload, 1_576_335_600_000);
    }
}
