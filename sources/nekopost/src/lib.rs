mod crypto;
mod date;
mod dto;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde::Serialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;

use crate::crypto::crypto_js_decrypt;
use crate::date::parse_instant;
use crate::dto::{
    ChapterInfoRequest, PagingInfo, ProjectRequest, RawChapterInfo, RawLatestChapterList,
    RawProjectInfo, RawProjectInfoData, RawProjectSearchSummaryList, SearchRequest, UpdatesRequest,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.nekopost.net";
const PROJECT_DATA_ENDPOINT: &str = "https://www.nekopost.net/api/project/detail2";
const WWW_FILE_HOST: &str = "https://www.osemocphoto.com";
const FS_FILE_HOST: &str = "https://fs.osemocphoto.com";
const FILE_HOST_THRESHOLD: i32 = 17_500;
const POPULAR_PAGE_SIZE: i32 = 15;
const LATEST_PAGE_SIZE: i32 = 15;
const SEARCH_PAGE_SIZE: i32 = 100;
const CIPHER_PASSPHRASE: &str = "AeyTest";
const SOURCE_ID: i64 = 4_353_470_354_941_192_417;

pub struct Nekopost {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl Nekopost {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Nekopost".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Nekopost ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    async fn post_json<B: Serialize>(&self, url: &str, body: &B) -> Result<Vec<u8>, SourceError> {
        let body =
            serde_json::to_vec(body).map_err(|error| SourceError::Other(error.to_string()))?;
        let request =
            Request::post(url.to_owned(), body).header("Content-Type", "application/json");
        Ok(self.net.send(request).await?.success()?.body)
    }

    async fn get_project(
        &self,
        endpoint: &str,
        body: &UpdatesRequest<'_>,
    ) -> Result<Vec<u8>, SourceError> {
        self.post_json(&format!("{BASE_URL}/api/project/{endpoint}"), body)
            .await
    }

    async fn project_info(&self, project_id: i32) -> Result<RawProjectInfo, SourceError> {
        let body = self
            .post_json(PROJECT_DATA_ENDPOINT, &ProjectRequest { pid: project_id })
            .await?;
        serde_json::from_slice(&body)
            .map_err(|error| SourceError::Other(format!("project info: {error}")))
    }
}

fn get_status(status: i32) -> i32 {
    match status {
        1 => 1,
        2 => 2,
        3 => 3,
        _ => 0,
    }
}

fn file_host(project_id: i32) -> &'static str {
    if project_id > FILE_HOST_THRESHOLD {
        FS_FILE_HOST
    } else {
        WWW_FILE_HOST
    }
}

fn build_cover_url(project_id: i32, cover_version: Option<i32>) -> String {
    let base = format!(
        "{}/collectManga/{project_id}/{project_id}_cover.jpg",
        file_host(project_id)
    );
    match cover_version {
        Some(version) => format!("{base}?ver={version}"),
        None => base,
    }
}

fn format_chapter_number(number: f32) -> String {
    let text = number.to_string();
    match text.strip_suffix(".0") {
        Some(whole) => whole.to_owned(),
        None => text,
    }
}

fn manga_from_project_info(info: &RawProjectInfoData) -> SManga {
    let project = &info.project;
    SManga {
        url: project.project_id.to_string(),
        title: Some(project.project_name.clone()),
        artist: Some(project.artist_name.clone()),
        author: Some(project.author_name.clone()),
        description: Some(project.info.clone()),
        status: get_status(project.status),
        thumbnail_url: Some(build_cover_url(project.project_id, None)),
        genre: Some(
            info.category
                .as_ref()
                .map_or_else(String::new, |categories| {
                    categories
                        .iter()
                        .map(|category| category.category_name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                }),
        ),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::default(),
        ..Default::default()
    }
}

fn chapter_list_parse(info: &RawProjectInfoData) -> Result<Vec<SChapter>, SourceError> {
    if get_status(info.project.status) == 3 {
        return Err(SourceError::Other("Licensed".to_owned()));
    }
    let project_id = info.project.project_id;
    Ok(info.chapter.as_ref().map_or_else(Vec::new, |chapters| {
        chapters
            .iter()
            .map(|chapter| SChapter {
                url: format!(
                    "{project_id}/{}/{project_id}_{}.json",
                    chapter.chapter_id, chapter.chapter_id
                ),
                name: chapter.chapter_name.clone(),
                chapter_number: chapter.chapter_no.parse::<f32>().unwrap_or_default(),
                date_upload: parse_instant(Some(&chapter.publish_date.value)),
                scanlator: Some(chapter.provider_name.clone()),
                memo: Map::default(),
                ..Default::default()
            })
            .collect()
    }))
}

fn parse_project_list(
    body: &[u8],
    filter_types: Option<&[&str]>,
    is_paginated: bool,
) -> Result<MangasPage, SourceError> {
    let list: RawProjectSearchSummaryList = serde_json::from_slice(body)
        .map_err(|error| SourceError::Other(format!("project list: {error}")))?;
    let projects = list.list_project.unwrap_or_default();
    if projects.is_empty() {
        return Ok(MangasPage {
            mangas: Vec::new(),
            has_next_page: false,
        });
    }
    let mangas: Vec<SManga> = projects
        .iter()
        .filter(|project| {
            filter_types.is_none_or(|types| types.contains(&project.project_type.as_str()))
        })
        .map(|project| SManga {
            url: project.pid.to_string(),
            title: Some(project.project_name.clone()),
            status: project.status,
            thumbnail_url: Some(build_cover_url(project.pid, Some(project.cover_version))),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::default(),
            ..SManga::default()
        })
        .collect();
    let has_next_page =
        is_paginated && mangas.len() == usize::try_from(SEARCH_PAGE_SIZE).unwrap_or(usize::MAX);
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn parse_latest_updates(body: &[u8]) -> Result<MangasPage, SourceError> {
    let list: RawLatestChapterList = serde_json::from_slice(body)
        .map_err(|error| SourceError::Other(format!("latest chapter list: {error}")))?;
    let chapters = list.list_chapter.unwrap_or_default();
    if chapters.is_empty() {
        return Ok(MangasPage {
            mangas: Vec::new(),
            has_next_page: false,
        });
    }
    let mangas: Vec<SManga> = chapters
        .iter()
        .map(|chapter| {
            let status = chapter.status.parse::<i32>().unwrap_or_default();
            SManga {
                url: chapter.pid.to_string(),
                title: Some(chapter.project_name.clone()),
                status: get_status(status),
                thumbnail_url: Some(build_cover_url(chapter.pid, Some(chapter.cover_version))),
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: Map::default(),
                ..SManga::default()
            }
        })
        .collect();
    let has_next_page = mangas.len() == usize::try_from(LATEST_PAGE_SIZE).unwrap_or(usize::MAX);
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn chapter_url(chapter: &SChapter) -> String {
    let project_id = chapter.url.split('/').next().unwrap_or_default();
    format!(
        "{BASE_URL}/manga/{project_id}/{}",
        format_chapter_number(chapter.chapter_number)
    )
}

#[async_trait]
impl Source for Nekopost {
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
        let body = self
            .get_project(
                "list/popular",
                &UpdatesRequest {
                    kind: "mc",
                    paging: PagingInfo {
                        page_no: 1,
                        page_size: POPULAR_PAGE_SIZE,
                    },
                },
            )
            .await?;
        parse_project_list(&body, None, false)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let body = self
            .get_project(
                "latest",
                &UpdatesRequest {
                    kind: "m",
                    paging: PagingInfo {
                        page_no: page,
                        page_size: LATEST_PAGE_SIZE,
                    },
                },
            )
            .await?;
        parse_latest_updates(&body)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let body = SearchRequest {
            keyword: query.trim(),
            status: 0,
            paging: PagingInfo {
                page_no: page,
                page_size: SEARCH_PAGE_SIZE,
            },
        };
        let response = self
            .post_json(&format!("{BASE_URL}/api/project/search"), &body)
            .await?;
        parse_project_list(&response, Some(&["m"]), true)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let project_id = manga.url.parse::<i32>().map_err(|_error| {
            SourceError::Other(format!(
                "java.lang.NumberFormatException: For input string: \"{}\"",
                manga.url
            ))
        })?;
        let info = self.project_info(project_id).await?;
        let data = info
            .info
            .ok_or_else(|| SourceError::Other("missing project info".to_owned()))?;
        Ok(MangaUpdate {
            manga: manga_from_project_info(&data),
            chapters: chapter_list_parse(&data)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/manga/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let segments: Vec<&str> = chapter.url.split('/').collect();
        let project_id = segments
            .first()
            .and_then(|segment| segment.parse::<i32>().ok())
            .ok_or_else(|| SourceError::Other("invalid chapter url".to_owned()))?;
        let chapter_id = segments
            .get(1)
            .and_then(|segment| segment.parse::<i32>().ok())
            .ok_or_else(|| SourceError::Other("invalid chapter url".to_owned()))?;
        let body = self
            .post_json(
                &format!("{BASE_URL}/api/handler/cinfo"),
                &ChapterInfoRequest {
                    project_id,
                    chapter_id,
                },
            )
            .await?;
        let encrypted = String::from_utf8(body)
            .map_err(|error| SourceError::Other(format!("chapter info: {error}")))?;
        let decrypted = crypto_js_decrypt(&encrypted, CIPHER_PASSPHRASE)?;
        let info: RawChapterInfo = serde_json::from_str(&decrypted)
            .map_err(|error| SourceError::Other(format!("chapter info: {error}")))?;
        let mut items = info.page_item;
        items.sort_by_key(|item| item.page_no);
        Ok(items
            .into_iter()
            .enumerate()
            .map(|(index, item)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(item.page_name),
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
    fn formats_whole_chapter_numbers_without_a_decimal_suffix() {
        assert_eq!(format_chapter_number(33.0), "33");
        assert_eq!(format_chapter_number(33.5), "33.5");
        assert_eq!(format_chapter_number(0.0), "0");
    }

    #[test]
    fn picks_the_file_host_by_project_id() {
        assert_eq!(
            build_cover_url(17_500, Some(0)),
            "https://www.osemocphoto.com/collectManga/17500/17500_cover.jpg?ver=0"
        );
        assert_eq!(
            build_cover_url(17_501, Some(2)),
            "https://fs.osemocphoto.com/collectManga/17501/17501_cover.jpg?ver=2"
        );
        assert_eq!(
            build_cover_url(16_870, None),
            "https://www.osemocphoto.com/collectManga/16870/16870_cover.jpg"
        );
    }

    #[test]
    fn maps_status_codes() {
        assert_eq!(get_status(1), 1);
        assert_eq!(get_status(2), 2);
        assert_eq!(get_status(3), 3);
        assert_eq!(get_status(9), 0);
    }

    #[test]
    fn builds_the_chapter_url_from_the_chapter_number() {
        let chapter = SChapter {
            url: "16870/274927/16870_274927.json".to_owned(),
            chapter_number: 33.0,
            ..SChapter::default()
        };
        assert_eq!(
            chapter_url(&chapter),
            "https://www.nekopost.net/manga/16870/33"
        );
    }

    #[test]
    fn trims_the_search_keyword() {
        assert_eq!(
            serde_json::to_string(&SearchRequest {
                keyword: "love".trim(),
                status: 0,
                paging: PagingInfo {
                    page_no: 2,
                    page_size: SEARCH_PAGE_SIZE
                },
            })
            .unwrap(),
            r#"{"keyword":"love","status":0,"paging":{"pageNo":2,"pageSize":100}}"#
        );
    }
}
