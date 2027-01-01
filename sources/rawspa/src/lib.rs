mod dto;
mod markdown;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterPageResponseDto, MangaDetailResponseDto, MangaListDto};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const STATUS_VALUES: [&str; 3] = ["", "ongoing", "completed"];
const SORT_VALUES: [&str; 3] = ["", "most_viewed", "most_viewed_today"];

pub struct RawSpa {
    config: Site,
    info: SourceInfo,
    net: Net,
}

impl RawSpa {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: false,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self { config, info, net }
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn search_url(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<Url, SourceError> {
        let mut url = self.base()?;
        let page = page.to_string();
        if query.is_empty() {
            url.set_path("/spa/genre/all");
            let status = select_value(filters, 1, 0, &STATUS_VALUES);
            let sort = select_value(filters, 2, 1, &SORT_VALUES);
            url.query_pairs_mut()
                .append_pair("status", status)
                .append_pair("sort", sort)
                .append_pair("page", &page);
        } else {
            url.set_path("/spa/search");
            url.query_pairs_mut()
                .append_pair("query", query)
                .append_pair("page", &page);
        }
        Ok(url)
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!(
            "{}/{}/{}{}",
            self.config.base_url, self.config.manga_path, self.config.id_prefix, manga.url
        )
    }

    fn chapter_dto_url(&self, manga_id: i32, number: &str) -> String {
        if self.config.has_quirk(Quirk::ApiChapterUrls) {
            format!("spa/manga/{manga_id}/{number}")
        } else {
            format!(
                "/{}/{}{manga_id}/chapter-{number}",
                self.config.reader_path, self.config.id_prefix
            )
        }
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        if self.config.has_quirk(Quirk::ApiChapterUrls) {
            let suffix = chapter
                .url
                .strip_prefix("spa/manga/")
                .unwrap_or(&chapter.url)
                .replace('/', "/chapter-");
            format!(
                "{}/{}/{}{suffix}",
                self.config.base_url, self.config.reader_path, self.config.id_prefix
            )
        } else {
            format!("{}{}", self.config.base_url, chapter.url)
        }
    }

    fn page_list_url(&self, chapter: &SChapter) -> String {
        let mut parts = chapter.url.rsplit('/');
        let chapter_number = parts.next().unwrap_or_default();
        let manga_id = parts.next().unwrap_or_default();
        let manga_id = manga_id
            .strip_prefix(&self.config.id_prefix)
            .unwrap_or(manga_id);
        let chapter_number = chapter_number
            .strip_prefix("chapter-")
            .unwrap_or(chapter_number);
        format!(
            "{}/spa/manga/{manga_id}/{chapter_number}",
            self.config.base_url
        )
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid json: {error}")))
    }

    async fn fetch_manga_detail(
        &self,
        manga_id: &str,
    ) -> Result<MangaDetailResponseDto, SourceError> {
        let url = format!("{}/spa/manga/{manga_id}", self.config.base_url);
        self.get_json(url).await
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        let first = segments.first().copied();
        if first != Some(self.config.manga_path.as_str())
            && first != Some(self.config.reader_path.as_str())
        {
            return Ok(None);
        }
        let Some(segment) = segments.get(1).copied().filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let manga_id = segment
            .strip_prefix(&self.config.id_prefix)
            .unwrap_or(segment);
        Ok(Some(self.fetch_manga_detail(manga_id).await?.to_s_manga()))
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

fn select_value<'a>(
    filters: &[FilterChange],
    position: i32,
    default: usize,
    values: &[&'a str],
) -> &'a str {
    let index = filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(default);
    values
        .get(index)
        .or_else(|| values.get(default))
        .copied()
        .unwrap_or_default()
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for RawSpa {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search(page, "", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}/spa/latest-manga?page={page}", self.config.base_url);
        let dto: MangaListDto = self.get_json(url).await?;
        Ok(dto.into_mangas_page())
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        let url = self.search_url(page, query, filters)?;
        let dto: MangaListDto = self.get_json(url.to_string()).await?;
        Ok(dto.into_mangas_page())
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Filters are ignored when using text search.".to_owned(),
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: vec![
                    "All".to_owned(),
                    "Ongoing".to_owned(),
                    "Completed".to_owned(),
                ],
                default: 0,
            },
            Filter::Select {
                name: "Sort by".to_owned(),
                values: vec![
                    "Recently updated".to_owned(),
                    "Most viewed".to_owned(),
                    "Most viewed today".to_owned(),
                ],
                default: 1,
            },
        ])
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let result = self.fetch_manga_detail(&manga.url).await?;
        let mut details = result.to_s_manga();
        details.initialized = true;
        let manga_id = result.manga_id();
        let chapters = result
            .chapters
            .iter()
            .map(|chapter| {
                let url = self.chapter_dto_url(manga_id, &chapter.number());
                chapter.to_s_chapter(url)
            })
            .collect();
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
        let manga_url = manga.map(|manga| self.manga_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = self.page_list_url(chapter);
        let dto: ChapterPageResponseDto = self.get_json(url).await?;
        dto.into_page_list()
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

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_source(stem: &str) -> RawSpa {
        RawSpa::new(
            sites::site(stem).unwrap(),
            Net::Tape("unused".into()),
            Arc::new(|| 0),
        )
    }

    #[test]
    fn search_and_popular_urls_match_theme() -> Result<(), SourceError> {
        let source = test_source("rawuwu");
        assert_eq!(
            source.search_url(1, "", &[])?.as_str(),
            "https://rawuwu.net/spa/genre/all?status=&sort=most_viewed&page=1"
        );
        let filters = [FilterChange {
            position: 1,
            select_state: Some(2),
            ..FilterChange::default()
        }];
        assert_eq!(
            source.search_url(2, "", &filters)?.as_str(),
            "https://rawuwu.net/spa/genre/all?status=completed&sort=most_viewed&page=2"
        );
        assert_eq!(
            source.search_url(1, "love", &filters)?.as_str(),
            "https://rawuwu.net/spa/search?query=love&page=1"
        );
        Ok(())
    }

    #[test]
    fn rawdevartart_api_chapter_url_quirk() {
        let source = test_source("rawdevartart");
        let dto_url = source.chapter_dto_url(579, "370");
        assert_eq!(dto_url, "spa/manga/579/370");
        let chapter = SChapter {
            url: dto_url,
            ..SChapter::default()
        };
        assert_eq!(
            source.chapter_url(&chapter),
            "https://rawdevart.art/read/ne579/chapter-370"
        );
        assert_eq!(
            source.page_list_url(&chapter),
            "https://rawdevart.art/spa/manga/579/370"
        );
    }

    #[test]
    fn rawsakura_prefix_handling() {
        let source = test_source("rawsakura");
        let manga = SManga {
            url: "579".to_owned(),
            ..SManga::default()
        };
        assert_eq!(
            source.manga_url(&manga),
            "https://rawsakura.org/title/sa579"
        );
        let dto_url = source.chapter_dto_url(579, "370");
        assert_eq!(dto_url, "/reader/sa579/chapter-370");
        let chapter = SChapter {
            url: dto_url,
            ..SChapter::default()
        };
        assert_eq!(
            source.chapter_url(&chapter),
            "https://rawsakura.org/reader/sa579/chapter-370"
        );
        assert_eq!(
            source.page_list_url(&chapter),
            "https://rawsakura.org/spa/manga/579/370"
        );
    }
}
