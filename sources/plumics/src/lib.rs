#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod dto;
mod filters;
mod markdown;
mod parse;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    ChapterList, PageList, Project, ProjectDetails, ProjectList, ProjectResponse, ReaderResponse,
};
use crate::parse::{chapter_to_schapter, details_to_manga, project_to_manga, single_chapter};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://plumics.com";
const BASE_HOST: &str = "plumics.com";
const SERIES_TYPES: &[&str] = &["pro", "starter"];

const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

pub struct Plumics {
    info: SourceInfo,
    net: Net,
}

impl Plumics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = match lang {
            "es" => 70_765_312_798_086_453,
            "fr" => 6_064_081_531_524_027_890,
            _ => 6_032_776_058_439_691_872,
        };
        Self {
            info: SourceInfo {
                id,
                name: "Plumics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Plumics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn api_url() -> String {
        format!("{BASE_URL}/api")
    }

    fn encode(value: &str) -> String {
        utf8_percent_encode(value, OKHTTP_QUERY_SET).to_string()
    }

    fn query(params: &[(&str, String)]) -> String {
        params
            .iter()
            .map(|(key, value)| format!("{}={}", Self::encode(key), Self::encode(value)))
            .collect::<Vec<_>>()
            .join("&")
    }

    fn projects_url(
        kind: &str,
        sort: &str,
        lang: &str,
        page: i32,
        extra: &[(&str, String)],
    ) -> String {
        let mut params: Vec<(&str, String)> = vec![
            (sort, "1".to_owned()),
            ("lang", lang.to_owned()),
            ("page", page.to_string()),
        ];
        params.extend(extra.iter().cloned());
        format!(
            "{}/project/{kind}?{}",
            Self::api_url(),
            Self::query(&params)
        )
    }

    fn search_url(query: &str, page: i32) -> String {
        format!(
            "{}/search?q={}&c=project&page={page}",
            Self::api_url(),
            Self::encode(query.trim())
        )
    }

    fn project_url(id: &str) -> String {
        format!("{}/project/{id}", Self::api_url())
    }

    fn chapters_url(project_id: i64, page: i32) -> String {
        format!(
            "{}/project/{project_id}/chapters?page={page}",
            Self::api_url()
        )
    }

    fn pages_url(owner: &str, id: &str) -> String {
        format!("{}/{owner}/{id}/pages", Self::api_url())
    }

    fn reader_url(chapter_id: &str) -> String {
        format!("{}/reader/{chapter_id}", Self::api_url())
    }

    async fn get(&self, url: &str) -> Result<Response, SourceError> {
        self.net.send(Request::get(url)).await?.success()
    }

    async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.get(url).await?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn get_project(&self, id: &str) -> Result<ProjectDetails, SourceError> {
        let response: ProjectResponse = self.get_json(&Self::project_url(id)).await?;
        Ok(response.project)
    }

    async fn chapter_page(&self, project_id: i64, page: i32) -> Result<ChapterList, SourceError> {
        self.get_json(&Self::chapters_url(project_id, page)).await
    }

    async fn projects(
        &self,
        page: i32,
        sort: &str,
        types: &[&str],
        extra: &[(&str, String)],
    ) -> Result<MangasPage, SourceError> {
        let mut lists: Vec<ProjectList> = Vec::new();
        for kind in types {
            let url = Self::projects_url(kind, sort, &self.info.lang, page, extra);
            lists.push(self.get_json(&url).await?);
        }
        let mut projects: Vec<Project> = Vec::new();
        for list in &mut lists {
            projects.append(&mut list.data);
        }
        if sort == "recent" {
            projects.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
        }
        let has_next_page = lists.iter().any(|list| list.next_page_url.is_some());
        Ok(MangasPage {
            mangas: projects
                .iter()
                .map(|project| project_to_manga(project, BASE_URL))
                .collect(),
            has_next_page,
        })
    }

    async fn chapter_list(&self, project: &ProjectDetails) -> Result<Vec<SChapter>, SourceError> {
        if !project.chapter_mode {
            return Ok(vec![single_chapter(project)]);
        }
        let first = self.chapter_page(project.id, 1).await?;
        let last_page = first.last_page();
        let mut chapters: Vec<SChapter> = first.data.iter().map(chapter_to_schapter).collect();
        let mut page = 2;
        while page <= last_page {
            let next = self.chapter_page(project.id, page).await?;
            chapters.extend(next.data.iter().map(chapter_to_schapter));
            page += 1;
        }
        chapters.reverse();
        Ok(chapters)
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let host = url.host_str().unwrap_or_default();
        let host = host.strip_prefix("www.").unwrap_or(host);
        if host != BASE_HOST {
            return Ok(None);
        }
        let segments: Vec<String> = url
            .path_segments()
            .map_or_else(Vec::new, |segments| segments.map(str::to_owned).collect());
        let project_id = match segments.first().map(String::as_str) {
            Some("manga" | "comics" | "webtoon" | "bd") => segments
                .get(1)
                .map(|slug| slug.rsplit('_').next().unwrap_or(slug).to_owned()),
            Some("reader") => match (segments.get(1).map(String::as_str), segments.get(2)) {
                (Some("p"), Some(id)) => Some(id.clone()),
                (Some("c"), Some(id)) => {
                    let reader: ReaderResponse = self.get_json(&Self::reader_url(id)).await?;
                    Some(reader.chapter.project_id.to_string())
                }
                _ => None,
            },
            _ => None,
        };
        let Some(project_id) = project_id else {
            return Ok(None);
        };
        let project = self.get_project(&project_id).await?;
        if project.lang != self.info.lang || project.category == "novel" {
            return Ok(None);
        }
        Ok(Some(details_to_manga(&project, BASE_URL)))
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

#[async_trait]
impl Source for Plumics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::build())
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
        self.projects(page, "popular", SERIES_TYPES, &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.projects(page, "recent", SERIES_TYPES, &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = Url::parse(query.trim())
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https"))
        {
            return Ok(match self.manga_by_url(&url).await? {
                Some(manga) => MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                },
                None => MangasPage::default(),
            });
        }
        if query.trim().is_empty() {
            let kind = filters::selected(changes, filters::TYPE_POSITION, filters::TYPES)
                .unwrap_or_default();
            let sort = filters::selected(changes, filters::SORT_POSITION, filters::SORTS)
                .unwrap_or_else(|| "popular".to_owned());
            let mut extra: Vec<(&str, String)> = Vec::new();
            for (name, position, options) in [
                ("category", filters::CATEGORY_POSITION, filters::CATEGORIES),
                ("genre", filters::GENRE_POSITION, filters::GENRES),
                ("status", filters::STATUS_POSITION, filters::STATUSES),
                ("format", filters::FORMAT_POSITION, filters::FORMATS),
            ] {
                if let Some(value) = filters::selected(changes, position, options)
                    && !value.is_empty()
                {
                    extra.push((name, value));
                }
            }
            let types: Vec<&str> = if kind.is_empty() {
                SERIES_TYPES.to_vec()
            } else {
                vec![kind.as_str()]
            };
            return self.projects(page, &sort, &types, &extra).await;
        }
        let result: ProjectList = self.get_json(&Self::search_url(query, page)).await?;
        let lang = self.info.lang.as_str();
        let mangas = result
            .data
            .iter()
            .filter(|project| project.lang == lang && project.category != "novel")
            .map(|project| project_to_manga(project, BASE_URL))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: result.next_page_url.is_some(),
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = manga.url.rsplit('_').next().unwrap_or(&manga.url);
        let project = self.get_project(id).await?;
        let chapters = if fetch_chapters {
            self.chapter_list(&project).await?
        } else {
            chapters
        };
        let mut details = details_to_manga(&project, BASE_URL);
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
        let rest = chapter.url.strip_prefix("/reader/").unwrap_or(&chapter.url);
        let mut parts = rest.split('/');
        let mode = parts.next().unwrap_or_default();
        let id = parts
            .next()
            .ok_or_else(|| SourceError::Other(format!("invalid chapter url {}", chapter.url)))?;
        let owner = if mode == "p" { "project" } else { "chapter" };
        let list: PageList = self.get_json(&Self::pages_url(owner, id)).await?;
        Ok(list
            .pages
            .iter()
            .enumerate()
            .map(|(index, entry)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{}/page/{}", Self::api_url(), entry.id)),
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
    fn builds_the_project_listing_request() {
        assert_eq!(
            Plumics::projects_url("pro", "popular", "en", 1, &[]),
            "https://plumics.com/api/project/pro?popular=1&lang=en&page=1"
        );
        assert_eq!(
            Plumics::projects_url(
                "starter",
                "recent",
                "fr",
                2,
                &[("genre", "Martial Arts".to_owned())]
            ),
            "https://plumics.com/api/project/starter?recent=1&lang=fr&page=2&genre=Martial%20Arts"
        );
    }

    #[test]
    fn builds_the_search_and_reader_requests() {
        assert_eq!(
            Plumics::search_url(" love ", 2),
            "https://plumics.com/api/search?q=love&c=project&page=2"
        );
        assert_eq!(
            Plumics::project_url("/manga/zzzz-missing"),
            "https://plumics.com/api/project//manga/zzzz-missing"
        );
        assert_eq!(
            Plumics::pages_url("chapter", "1410"),
            "https://plumics.com/api/chapter/1410/pages"
        );
    }
}
