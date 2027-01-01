#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod settings;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::Sender;

use crate::dto::{Album, ChapterDetail, Manga, TopWorksResponse, Work, WorksResponse};
use crate::settings::Settings;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://sinhsieusao.com";
const SOURCE_ID: i64 = 4_780_099_289_691_520_887;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const PAGE_SIZE: &str = "24";
const ALBUM_PAGE_SIZE: usize = 100;

const KINDS: &[(&str, &str)] = &[
    ("Tất cả", ""),
    ("Series", "series"),
    ("Oneshot", "oneshot"),
    ("Short Manga", "short-manga"),
    ("Album ảnh", "album-anh"),
];

const SORTS: &[(&str, &str)] = &[("Mới nhất", ""), ("Xem nhiều nhất", "views")];

const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

pub struct SinhSieuSao {
    info: SourceInfo,
    net: Net,
    settings: Settings,
}

impl SinhSieuSao {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "SinhSieuSao".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("SinhSieuSao ({})", lang.to_uppercase()),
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

    fn encode(value: &str) -> String {
        utf8_percent_encode(value, OKHTTP_QUERY_SET).to_string()
    }

    fn with_query(&self, path: &str, params: &[(&str, String)]) -> String {
        if params.is_empty() {
            return format!("{}{path}", self.base_url());
        }
        let query = params
            .iter()
            .map(|(key, value)| format!("{}={}", Self::encode(key), Self::encode(value)))
            .collect::<Vec<_>>()
            .join("&");
        format!("{}{path}?{query}", self.base_url())
    }

    async fn get<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let body = self.net.send(Request::get(url)).await?.success()?.text();
        serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn get_work(&self, work_id: i32) -> Result<Work, SourceError> {
        self.get(&self.with_query(&format!("/api/v1/works/{work_id}"), &[]))
            .await
    }

    async fn fetch_works(
        &self,
        page: i32,
        params: &[(&str, String)],
    ) -> Result<MangasPage, SourceError> {
        let mut all = params.to_vec();
        all.push(("items", PAGE_SIZE.to_owned()));
        all.push(("page", page.to_string()));
        let response: WorksResponse = self.get(&self.with_query("/api/v1/works", &all)).await?;
        let (mangas, has_next_page) = response.into_page();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn fetch_album(
        &self,
        album_id: i32,
        limit: usize,
        offset: usize,
    ) -> Result<Album, SourceError> {
        let params = [
            ("limit", limit.to_string()),
            ("offset", offset.to_string()),
            ("photos_sort", "oldest".to_owned()),
        ];
        self.get(&self.with_query(&format!("/api/v1/albums/{album_id}"), &params))
            .await
    }

    async fn fetch_album_photos(&self, album_id: i32) -> Result<Vec<(i32, String)>, SourceError> {
        let first = self.fetch_album(album_id, ALBUM_PAGE_SIZE, 0).await?;
        let total = first.photos_total();
        let mut photos = first.photos();
        let mut offset = photos.len();
        while offset < total {
            let page = self.fetch_album(album_id, ALBUM_PAGE_SIZE, offset).await?;
            photos.extend(page.photos());
            offset += ALBUM_PAGE_SIZE;
        }
        photos.sort_by_key(|(order, _)| *order);
        Ok(photos)
    }

    async fn fetch_album_chapter(&self, work: &Work) -> Result<Vec<SChapter>, SourceError> {
        let album_id = work.workable_id.unwrap_or(work.id);
        let album = self.fetch_album(album_id, 1, 0).await?;
        Ok(vec![album.to_s_chapter(work.id)])
    }

    async fn fetch_manga_chapters(
        &self,
        manga_id: i32,
        work_id: i32,
    ) -> Result<Vec<SChapter>, SourceError> {
        let manga: Manga = self
            .get(&self.with_query(&format!("/api/v1/mangas/{manga_id}"), &[]))
            .await?;
        Ok(manga.into_chapters(work_id))
    }

    async fn chapter_pages(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if let Some(album_id) = memo_int(&chapter.memo, "albumId") {
            let photos = self.fetch_album_photos(album_id).await?;
            return Ok(photos
                .iter()
                .enumerate()
                .map(|(index, (_, image_url))| Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url.clone()),
                    music_key: None,
                })
                .collect());
        }
        let chapter_id = memo_string(&chapter.memo, "chapterId").unwrap_or_else(|| {
            chapter
                .url
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_owned()
        });
        let detail: ChapterDetail = self
            .get(&self.with_query(&format!("/api/v1/chapters/{chapter_id}"), &[]))
            .await?;
        Ok(detail.into_pages())
    }

    async fn fetch(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn memo_int(memo: &serde_json::Map<String, Value>, key: &str) -> Option<i32> {
    memo.get(key).and_then(|value| match value {
        Value::String(text) => text.parse::<i32>().ok(),
        Value::Number(number) => number.as_i64().and_then(|n| i32::try_from(n).ok()),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
    })
}

fn memo_string(memo: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    match memo.get(key)? {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
    }
}

fn select_slug<'a>(
    changes: &[FilterChange],
    position: usize,
    table: &'a [(&str, &str)],
) -> Option<&'a str> {
    changes
        .iter()
        .find(|change| usize::try_from(change.position).ok() == Some(position))
        .and_then(|change| change.select_state)
        .and_then(|index| usize::try_from(index).ok())
        .and_then(|index| table.get(index))
        .map(|(_, slug)| *slug)
        .filter(|slug| !slug.is_empty())
}

#[async_trait]
impl Source for SinhSieuSao {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let select = |name: &str, table: &[(&str, &str)]| Filter::Select {
            name: name.to_owned(),
            values: table.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        };
        Ok(vec![
            select("Hình thức", KINDS),
            select("Sắp xếp", SORTS),
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ])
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
        Ok(self.settings.preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        if page > 1 {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let response: TopWorksResponse = self
            .get(&self.with_query("/api/v1/works/top", &[("period", "monthly".to_owned())]))
            .await?;
        Ok(MangasPage {
            mangas: response.into_mangas(),
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_works(page, &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut params: Vec<(&str, String)> = Vec::new();
        if !query.is_empty() {
            params.push(("q", query.to_owned()));
        }
        if let Some(slug) = select_slug(filters, 1, SORTS) {
            params.push(("sort", slug.to_owned()));
        }
        if let Some(slug) = select_slug(filters, 0, KINDS) {
            params.push(("tags[]", slug.to_owned()));
        }
        self.fetch_works(page, &params).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let Ok(work_id) = manga.url.parse::<i32>() else {
            return Ok(MangaUpdate {
                manga: SManga {
                    initialized: manga.initialized || fetch_details,
                    ..manga
                },
                chapters,
                related: None,
            });
        };
        let work = self.get_work(work_id).await?;
        let updated_chapters = if fetch_chapters {
            if work.is_album() {
                self.fetch_album_chapter(&work).await?
            } else {
                let manga_id = work.workable_id.unwrap_or(work.id);
                self.fetch_manga_chapters(manga_id, work.id).await?
            }
        } else {
            chapters
        };
        let details = if fetch_details {
            SManga {
                initialized: true,
                ..work.to_smanga()
            }
        } else {
            SManga {
                memo: work.to_memo(),
                ..manga
            }
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.base_url();
        let manga_url = manga.map(|manga| format!("{base}/works/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.chapter_pages(chapter).await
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

    fn source() -> SinhSieuSao {
        SinhSieuSao::new("vi", Net::Tape("unused".into()), Arc::new(|| 0))
    }

    #[test]
    fn query_values_use_okhttp_percent_encoding() {
        assert_eq!(SinhSieuSao::encode("tags[]"), "tags%5B%5D");
        assert_eq!(SinhSieuSao::encode("love"), "love");
        assert_eq!(SinhSieuSao::encode("a b&c"), "a%20b%26c");
        assert_eq!(SinhSieuSao::encode("keep-._~*"), "keep-._~*");
    }

    #[test]
    fn urls_pin_the_base_url_first() {
        let source = source();
        assert_eq!(
            source.with_query("/api/v1/works/top", &[("period", "monthly".to_owned())]),
            "https://sinhsieusao.com/api/v1/works/top?period=monthly"
        );
        assert_eq!(
            source.with_query("/api/v1/works", &[]),
            "https://sinhsieusao.com/api/v1/works"
        );
    }

    #[test]
    fn select_slugs_skip_the_empty_default() {
        let none = vec![FilterChange {
            position: 0,
            select_state: Some(0),
            ..FilterChange::default()
        }];
        assert_eq!(select_slug(&none, 0, KINDS), None);
        let album = vec![FilterChange {
            position: 0,
            select_state: Some(4),
            ..FilterChange::default()
        }];
        assert_eq!(select_slug(&album, 0, KINDS), Some("album-anh"));
        assert_eq!(select_slug(&album, 1, SORTS), None);
    }

    #[test]
    fn memo_lookups_accept_numbers_and_strings() {
        let memo = serde_json::json!({"albumId": 12, "chapterId": "243"});
        let memo = memo.as_object().unwrap();
        assert_eq!(memo_int(memo, "albumId"), Some(12));
        assert_eq!(memo_string(memo, "chapterId").as_deref(), Some("243"));
        assert_eq!(memo_int(memo, "chapterId"), Some(243));
        assert_eq!(memo_string(memo, "missing"), None);
    }
}
