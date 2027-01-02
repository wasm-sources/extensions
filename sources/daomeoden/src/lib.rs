#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod dto;
mod filters;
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
use tokio::sync::mpsc::Sender;

use crate::dto::{ChapterDetailResponse, ChapterList, DetailResponse, SearchResponse};
use crate::settings::{Settings, api_url};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://daomeoden.net";
const SOURCE_ID: i64 = 3_635_786_412_332_322_062;
const PAGE_SIZE: &str = "24";

const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

pub struct DaoMeoDen {
    info: SourceInfo,
    net: Net,
    settings: Settings,
}

impl DaoMeoDen {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "DaoMeoDen".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("DaoMeoDen ({})", lang.to_uppercase()),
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

    fn api_url(&self) -> String {
        api_url(&self.base_url())
    }

    fn encode(value: &str) -> String {
        utf8_percent_encode(value, OKHTTP_QUERY_SET).to_string()
    }

    fn search_url(&self, page: i32, params: &[(&str, String)]) -> String {
        let mut all: Vec<(&str, String)> =
            vec![("page", page.to_string()), ("limit", PAGE_SIZE.to_owned())];
        all.extend(params.iter().map(|(key, value)| (*key, value.clone())));
        let query = all
            .iter()
            .map(|(key, value)| format!("{}={}", Self::encode(key), Self::encode(value)))
            .collect::<Vec<_>>()
            .join("&");
        format!("{}/api/search/advanced?{query}", self.api_url())
    }

    async fn get<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let body = self.net.send(Request::get(url)).await?.success()?.text();
        serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn search_page(
        &self,
        page: i32,
        params: &[(&str, String)],
    ) -> Result<MangasPage, SourceError> {
        let response: SearchResponse = self.get(&self.search_url(page, params)).await?;
        let (mangas, has_next_page) = response.into_page();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn detail(&self, id: i32) -> Result<dto::Detail, SourceError> {
        let response: DetailResponse = self
            .get(&format!("{}/api/manga/{id}", self.api_url()))
            .await?;
        Ok(response.into_detail())
    }

    async fn chapters(&self, id: i32) -> Result<Vec<SChapter>, SourceError> {
        let response: ChapterList = self
            .get(&format!("{}/api/manga/{id}/chapters", self.api_url()))
            .await?;
        Ok(response.into_chapters())
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.base_url(), chapter.url)
    }
}

fn manga_id(manga: &SManga) -> Option<i32> {
    manga.url.rsplit('-').next()?.parse::<i32>().ok()
}

fn chapter_id(chapter: &SChapter) -> Option<i32> {
    let last = chapter.url.rsplit('/').next()?;
    let after = last.split_once("chuong-").map(|(_, rest)| rest)?;
    after.split('-').nth(1)?.parse::<i32>().ok()
}

#[async_trait]
impl Source for DaoMeoDen {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filters())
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
        self.search_page(page, &[("sort", "views".to_owned())])
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_page(page, &[("sort", "latest".to_owned())])
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut params: Vec<(&str, String)> = Vec::new();
        if !query.is_empty() {
            params.push(("q", query.to_owned()));
        }
        if let Some(status) =
            filters::selected(changes, filters::STATUS_POSITION, filters::STATUSES)
        {
            params.push(("status", status.to_owned()));
        }
        if let Some(adult) = filters::selected(changes, filters::ADULT_POSITION, filters::ADULTS) {
            params.push(("adult", adult.to_owned()));
        }
        let sort = filters::selected(changes, filters::SORT_POSITION, filters::SORTS)
            .unwrap_or(filters::SORTS[0].1);
        params.push(("sort", sort.to_owned()));
        self.search_page(page, &params).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let Some(id) = manga_id(&manga) else {
            return Ok(MangaUpdate {
                manga: SManga {
                    initialized: fetch_details || manga.initialized,
                    ..manga
                },
                chapters,
                related: None,
            });
        };
        let details = if fetch_details {
            let mut updated = self.detail(id).await?.into_smanga(&manga.url);
            updated.initialized = true;
            updated
        } else {
            manga
        };
        let updated_chapters = if fetch_chapters {
            self.chapters(id).await?
        } else {
            chapters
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
        let manga_url = manga.map(|manga| format!("{base}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let Some(id) = chapter_id(chapter) else {
            return Ok(Vec::new());
        };
        let chapter_url = self.chapter_url(chapter);
        let response: ChapterDetailResponse = self
            .get(&format!("{}/api/chapters/{id}", self.api_url()))
            .await?;
        Ok(response
            .into_images()
            .iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: chapter_url.clone(),
                image_url: Some(image_url.clone()),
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let referer = if page.url.is_empty() {
            format!("{}/", self.base_url())
        } else {
            page.url.clone()
        };
        let fetched = self
            .net
            .send(Request::get(url).header("Referer", referer))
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
    fn manga_ids_come_after_the_last_dash() {
        assert_eq!(
            manga_id(&manga("/truyen-tranh/kotoriba-11619")),
            Some(11_619)
        );
        assert_eq!(manga_id(&manga("/truyen-tranh/zzzz-missing")), None);
    }

    #[test]
    fn chapter_ids_are_the_second_dash_segment() {
        assert_eq!(
            chapter_id(&chapter(
                "/doc-truyen-tranh/kotoriba-11619/chuong-32-553520-0"
            )),
            Some(553_520)
        );
        assert_eq!(
            chapter_id(&chapter("/doc-truyen-tranh/x/chuong-31.2-502507-0")),
            Some(502_507)
        );
        assert_eq!(chapter_id(&chapter("/plain")), None);
    }

    #[test]
    fn the_search_url_pins_the_page_and_limit_first() {
        let source = DaoMeoDen::new("vi", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(
            source.search_url(1, &[("sort", "latest".to_owned())]),
            "https://api.daomeoden.net/api/search/advanced?page=1&limit=24&sort=latest"
        );
        assert_eq!(
            source.search_url(
                2,
                &[("q", "love".to_owned()), ("sort", "latest".to_owned())]
            ),
            "https://api.daomeoden.net/api/search/advanced?page=2&limit=24&q=love&sort=latest"
        );
    }

    fn manga(url: &str) -> SManga {
        SManga {
            url: url.to_owned(),
            ..SManga::default()
        }
    }

    fn chapter(url: &str) -> SChapter {
        SChapter {
            url: url.to_owned(),
            ..SChapter::default()
        }
    }
}
