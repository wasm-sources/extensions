mod crypto;
mod dto;
mod slug;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;

use crate::crypto::decrypt_image_urls;
use crate::dto::{
    ChapterDto, ChapterListResponse, ChapterResponse, ComicDto, DetailResponse, ListResponse,
    memo_string,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://cotruyenday1.com";
const BOOTSTRAP_API: &str = "https://api.truyenday3.work/api.php";
const SOURCE_ID: i64 = 6_522_965_402_984_639_110;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

pub struct CoTruyenDay {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    api_base: Mutex<Option<String>>,
}

impl CoTruyenDay {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "CoTruyenDay".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("CoTruyenDay ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            api_base: Mutex::new(None),
        }
    }

    async fn api_base(&self) -> Result<String, SourceError> {
        if let Ok(guard) = self.api_base.lock()
            && let Some(base) = guard.as_ref()
        {
            return Ok(base.clone());
        }
        let response = self
            .net
            .send(Request::get(BOOTSTRAP_API))
            .await?
            .success()?;
        let parsed: crate::dto::BootstrapResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("bootstrap: {error}")))?;
        let base = format!("{}/api", parsed.data.endpoint_api);
        if let Ok(mut guard) = self.api_base.lock() {
            *guard = Some(base.clone());
        }
        Ok(base)
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json {url}: {error}")))
    }

    async fn list_page(&self, url: &str) -> Result<MangasPage, SourceError> {
        let list: ListResponse = self.get_json(url).await?;
        Ok(MangasPage {
            mangas: list.data.comics.iter().map(ComicDto::to_smanga).collect(),
            has_next_page: list.data.page < list.data.total_page,
        })
    }

    async fn fetch_chapter_page(
        &self,
        base: &str,
        manga_id: &str,
        page: i32,
    ) -> Result<ChapterListResponse, SourceError> {
        self.get_json(&format!("{base}/chapter/list/{manga_id}?page={page}"))
            .await
    }

    async fn fetch_all_chapters(
        &self,
        base: &str,
        manga_id: &str,
    ) -> Result<Vec<ChapterDto>, SourceError> {
        let first = self.fetch_chapter_page(base, manga_id, 1).await?;
        let mut chapters = first.data.comics;
        for page in 2..=first.data.total_page {
            let next = self.fetch_chapter_page(base, manga_id, page).await?;
            chapters.extend(next.data.comics);
        }
        Ok(chapters)
    }

    fn manga_url(manga: &SManga) -> String {
        let slug = memo_string(&manga.memo, "mangaSlug")
            .map_or_else(|| format!("x-{}", manga.url), str::to_owned);
        format!("{BASE_URL}/truyen-tranh/{slug}")
    }

    fn chapter_url(chapter: &SChapter) -> String {
        let slug = memo_string(&chapter.memo, "mangaSlug").unwrap_or("x");
        let number = memo_string(&chapter.memo, "num").unwrap_or(&chapter.url);
        format!("{BASE_URL}/truyen-tranh/{slug}/chapter-{number}")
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

fn encode(part: &str) -> String {
    use std::fmt::Write as _;

    let mut out = String::new();
    for byte in part.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn genre_ids(changes: &[FilterChange]) -> Vec<String> {
    let mut ids = Vec::new();
    for change in changes {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        if inner.check_box_state == Some(true)
            && let Ok(position) = usize::try_from(inner.position)
        {
            ids.push(position.to_string());
        }
    }
    ids
}

fn search_url(base: &str, query: &str, changes: &[FilterChange], page: i32) -> String {
    if !query.trim().is_empty() {
        return format!("{base}/manga/list?search={}&page={page}", encode(query));
    }
    let ids = genre_ids(changes);
    if ids.is_empty() {
        return format!("{base}/manga/list?page={page}");
    }
    let mut pairs: Vec<String> = ids
        .iter()
        .enumerate()
        .map(|(index, id)| format!("{}={}", encode(&format!("genre_ids[{index}]")), encode(id)))
        .collect();
    pairs.push(format!("page={page}"));
    format!("{base}/manga/list?{}", pairs.join("&"))
}

#[async_trait]
impl Source for CoTruyenDay {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: FILTER_HINT.to_owned(),
        }])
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
        let base = self.api_base().await?;
        self.list_page(&format!("{base}/manga/list-pin?page={page}"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let base = self.api_base().await?;
        self.list_page(&format!("{base}/manga/list?page={page}"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let base = self.api_base().await?;
        let url = search_url(&base, query, filters, page);
        self.list_page(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let base = self.api_base().await?;
        let details = if fetch_details || fetch_chapters {
            let detail: DetailResponse = self
                .get_json(&format!("{base}/manga/{}", manga.url))
                .await?;
            detail.data.to_smanga(&manga.url)
        } else {
            manga.clone()
        };
        let updated = if fetch_chapters {
            let dtos = self.fetch_all_chapters(&base, &manga.url).await?;
            let slug = memo_string(&details.memo, "mangaSlug")
                .map_or_else(|| format!("x-{}", manga.url), str::to_owned);
            let scanlators: Vec<_> = details
                .extra_info
                .iter()
                .filter(|e| e.label == "Nhóm dịch")
                .map(|e| e.value.clone())
                .collect();
            let mut list: Vec<SChapter> = dtos
                .iter()
                .map(|chapter| {
                    let mut item = chapter.to_schapter(&slug);
                    item.scanlators.clone_from(&scanlators);
                    item
                })
                .collect();
            list.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
            list
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: updated,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let base = self.api_base().await?;
        let response: ChapterResponse = self
            .get_json(&format!("{base}/chapter/{}", chapter.url))
            .await?;
        let data = response.data;
        let urls = if !data.image_urls.is_empty() {
            data.image_urls
        } else if let Some(encrypted) = &data.encrypted_images {
            decrypt_image_urls(&encrypted.iv, &encrypted.encrypted_data)?
        } else {
            Vec::new()
        };
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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

#[cfg(test)]
mod tests {
    use ext_common::api::UpdateStrategy;
    use serde_json::Value;

    use super::*;

    #[test]
    fn info_matches_the_extension() {
        let source = CoTruyenDay::new("vi", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.info().id, SOURCE_ID);
        assert_eq!(source.info().display_name, "CoTruyenDay (VI)");
    }

    #[test]
    fn search_urls_use_search_or_genres() {
        let base = "https://system.test/api";
        assert_eq!(
            search_url(base, "love", &[], 2),
            "https://system.test/api/manga/list?search=love&page=2"
        );
        assert_eq!(
            search_url(base, "  ", &[], 1),
            "https://system.test/api/manga/list?page=1"
        );
    }

    #[test]
    fn urls_come_from_the_memo_slug() {
        let mut memo = serde_json::Map::new();
        memo.insert("mangaSlug".to_owned(), Value::String("a-1".to_owned()));
        let manga = SManga {
            url: "1".to_owned(),
            title: None,
            thumbnail_url: None,
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo,
            ..Default::default()
        };
        assert_eq!(
            CoTruyenDay::manga_url(&manga),
            "https://cotruyenday1.com/truyen-tranh/a-1"
        );
    }
}
