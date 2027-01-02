mod dto;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    COVER_FRAGMENT, LatestDto, ProjectDto, ProjectListDto, ReaderChapterDto, ReaderDto, SeriesDto,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 5_157_242_904_926_355_900;
const BASE_URL: &str = "https://twatt.fr";
const DATA_IMAGE_PREFIX: &str = "https://127.0.0.1/?image";

const TYPE_OPTIONS: &[(&str, Option<&str>)] = &[
    ("Tous les types", None),
    ("Manhwa", Some("manhwa")),
    ("Manhua", Some("manhua")),
];

const STATUS_OPTIONS: &[(&str, Option<&str>)] = &[
    ("Tous les statuts", None),
    ("En cours", Some("ongoing")),
    ("Terminé", Some("completed")),
    ("En pause", Some("paused")),
];

pub struct Twatt {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl Twatt {
    #[must_use]
    pub fn new(net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Twatt".to_owned(),
                lang: "fr".to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: "Twatt (FR)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    async fn fetch_json<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
    ) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_projects(&self) -> Result<Vec<ProjectDto>, SourceError> {
        let data: ProjectListDto = self.fetch_json(&format!("{BASE_URL}/api/projects")).await?;
        Ok(data.projects)
    }

    async fn fetch_series(&self, id: &str) -> Result<SeriesDto, SourceError> {
        self.fetch_json(&format!("{BASE_URL}/api/series/{id}"))
            .await
    }

    async fn fetch_chapter(&self, id: &str) -> Result<ReaderChapterDto, SourceError> {
        let data: ReaderDto = self
            .fetch_json(&format!("{BASE_URL}/api/chapters/{id}"))
            .await?;
        Ok(data.chapter)
    }

    fn to_mangas_page(projects: &[ProjectDto]) -> MangasPage {
        MangasPage {
            mangas: projects
                .iter()
                .filter(|project| !project.is_novel())
                .map(|project| project.to_smanga(BASE_URL))
                .collect(),
            has_next_page: false,
        }
    }

    async fn fetch_or_decode_image(&self, url: &str) -> Result<Fetched, SourceError> {
        if let Some(fetched) = decode_data_image(url)? {
            return Ok(fetched);
        }
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn decode_data_image(url: &str) -> Result<Option<Fetched>, SourceError> {
    if !url.starts_with(DATA_IMAGE_PREFIX) {
        return Ok(None);
    }
    let data = url.split_once('?').map_or("", |(_, rest)| rest);
    let content_type = data
        .split([';', ','])
        .next()
        .filter(|value| !value.is_empty())
        .unwrap_or("application/octet-stream")
        .to_owned();
    let body = if let Some((_, encoded)) = data.split_once("base64,") {
        let cleaned: String = encoded.chars().filter(|ch| !ch.is_whitespace()).collect();
        STANDARD
            .decode(&cleaned)
            .or_else(|_| STANDARD_NO_PAD.decode(cleaned.trim_end_matches('=')))
            .map_err(|error| SourceError::Other(error.to_string()))?
    } else {
        data.split_once(',')
            .map_or("", |(_, rest)| rest)
            .as_bytes()
            .to_vec()
    };
    Ok(Some(Fetched { content_type, body }))
}

fn selected_option(
    filters: &[FilterChange],
    position: i32,
    options: &[(&str, Option<&'static str>)],
) -> Option<&'static str> {
    let state = filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .unwrap_or(0);
    let index = usize::try_from(state).ok()?;
    options.get(index).and_then(|(_, value)| *value)
}

#[async_trait]
impl Source for Twatt {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mut projects = self.fetch_projects().await?;
        projects.sort_by_key(|project| std::cmp::Reverse(project.read_count));
        Ok(Self::to_mangas_page(&projects))
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let data: LatestDto = self
            .fetch_json(&format!("{BASE_URL}/api/chapters/latest"))
            .await?;
        let mut seen = HashSet::new();
        let projects: Vec<ProjectDto> = data
            .chapters
            .into_iter()
            .map(|item| item.project)
            .filter(|project| seen.insert(project.id.clone()))
            .collect();
        Ok(Self::to_mangas_page(&projects))
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let selected_type = selected_option(filters, 0, TYPE_OPTIONS);
        let selected_status = selected_option(filters, 1, STATUS_OPTIONS);
        let projects: Vec<ProjectDto> = self
            .fetch_projects()
            .await?
            .into_iter()
            .filter(|project| {
                project.matches(query)
                    && selected_type.is_none_or(|value| project.kind == value)
                    && selected_status.is_none_or(|value| project.status == value)
            })
            .collect();
        Ok(Self::to_mangas_page(&projects))
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Type".to_owned(),
                values: TYPE_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Statut".to_owned(),
                values: STATUS_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ])
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = manga
            .url
            .rsplit_once('/')
            .map_or(manga.url.as_str(), |(_, rest)| rest);
        let series = self.fetch_series(id).await?;
        Ok(MangaUpdate {
            manga: series.project.to_smanga(BASE_URL),
            chapters: series.to_schapter_list()?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|item| format!("{BASE_URL}{}", item.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let id = chapter
            .url
            .rsplit_once('/')
            .map_or(chapter.url.as_str(), |(_, rest)| rest);
        let reader = self.fetch_chapter(id).await?;
        Ok(reader.to_pages(BASE_URL))
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_or_decode_image(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        if let Ok(mut parsed) = Url::parse(url)
            && parsed.fragment() == Some(COVER_FRAGMENT)
        {
            parsed.set_fragment(None);
            let series: SeriesDto = self.fetch_json(parsed.as_str()).await?;
            let cover = series.project.cover_url(BASE_URL)?;
            return self.fetch_or_decode_image(&cover).await;
        }
        self.fetch_or_decode_image(url).await
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Ok(false);
        };
        if parsed.host_str() != Some("twatt.fr") {
            return Ok(false);
        }
        let mut segments = parsed.path_segments().into_iter().flatten();
        let first = segments.next();
        let second = segments.next().filter(|seg| !seg.is_empty());
        Ok(matches!(first, Some("serie" | "chapitre")) && second.is_some())
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Err(SourceError::NotFound);
        };
        if parsed.host_str() != Some("twatt.fr") {
            return Err(SourceError::NotFound);
        }
        let mut segments = parsed.path_segments().into_iter().flatten();
        let first = segments.next();
        let second = segments.next().filter(|seg| !seg.is_empty());
        let series_id = match (first, second) {
            (Some("serie"), Some(id)) => id.to_owned(),
            (Some("chapitre"), Some(id)) => self.fetch_chapter(id).await?.project_id,
            _ => return Err(SourceError::NotFound),
        };
        let series = self.fetch_series(&series_id).await?;
        if series.project.is_novel() {
            return Err(SourceError::NotFound);
        }
        Ok(ResolvedResource::Manga {
            manga: series.project.to_smanga(BASE_URL),
            chapter: None,
        })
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
}
