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
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
const BASE_URL: &str = "https://www.zealplane.com";
pub struct ZealPlane {
    info: SourceInfo,
    net: Net,
}
impl ZealPlane {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 1_110_833_543_886_426_521,
                name: "ZealPlane".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("ZealPlane ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.into()),
                home_url: Some(BASE_URL.into()),
            },
            net,
        }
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
impl Source for ZealPlane {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![])
    }
    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }
    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }
    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|m| format!("{BASE_URL}{}", m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{BASE_URL}{}", c.url)))
                .collect(),
        ))
    }
    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mut series = self.series().await?;
        series.sort_by_key(|s| std::cmp::Reverse(s.iter().map(|p| p.views).sum::<i64>()));
        Ok(list(&series))
    }
    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mut series = self.series().await?;
        series.sort_by_key(|s| std::cmp::Reverse(s.last().map(|p| p.created_at)));
        Ok(list(&series))
    }
    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut series = self.series().await?;
        let query = query.trim().to_lowercase();
        if let Ok(url) = Url::parse(&query)
            && url.host_str() == Some("www.zealplane.com")
            && let Some(("details" | "viewer", path)) =
                url.path().trim_start_matches('/').split_once('/')
        {
            let id = path.split(['-', '/']).next().unwrap_or_default();
            series.retain(|s| s.iter().any(|p| p.id == id));
        } else {
            series.retain(|s| s.iter().any(|p| p.name.to_lowercase().contains(&query)));
        }
        Ok(list(&series))
    }
    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let series = self
            .series()
            .await?
            .into_iter()
            .find(|s| s.iter().any(|p| format!("/details/{}", p.id) == manga.url))
            .ok_or_else(|| SourceError::Other("This title is no longer on ZealPlane".into()))?;
        let mut chapters: Vec<_> = series
            .iter()
            .map(|p| p.chapter(series.len() == 1))
            .collect();
        chapters.sort_by(|a, b| {
            b.chapter_number
                .total_cmp(&a.chapter_number)
                .then_with(|| b.date_upload.cmp(&a.date_upload))
        });
        Ok(MangaUpdate {
            manga: series
                .first()
                .ok_or_else(|| SourceError::Other("invalid series index".to_owned()))?
                .manga(),
            chapters,
            related: None,
        })
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let mut project = self
            .projects()
            .await?
            .into_iter()
            .find(|p| chapter.url.rsplit('/').next() == Some(p.id.as_str()))
            .ok_or_else(|| SourceError::Other("This chapter is no longer on ZealPlane".into()))?;
        if project.all_images.is_empty() {
            project.all_images = project.thumbnail_images;
            project.all_images.extend(project.comic_pages);
        }
        Ok(project
            .all_images
            .into_iter()
            .enumerate()
            .map(|(i, url)| Page {
                index: i32::try_from(i).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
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
use ext_common::markdown::MarkdownDescription;
use regex::Regex;
use std::sync::LazyLock;

static NUMBER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(?:Chapter|Episode|Issue)\s+(\d+)").ok());
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Project {
    #[serde(rename = "projectId")]
    id: String,
    name: String,
    chapter_number: Option<f32>,
    chapter_title: Option<String>,
    description: Option<String>,
    thumbnail_image: Option<String>,
    thumbnail_images: Vec<String>,
    comic_pages: Vec<String>,
    #[serde(default)]
    all_images: Vec<String>,
    author: Option<String>,
    publisher: Option<String>,
    tags: Vec<String>,
    subtags: Vec<String>,
    license: Option<String>,
    license_url: Option<String>,
    original_source: Option<String>,
    views: i64,
    #[serde(deserialize_with = "parse_time")]
    created_at: i64,
}
fn parse_time<'de, D: serde::Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    chrono::DateTime::parse_from_rfc3339(&String::deserialize(d)?)
        .map(|t| t.timestamp_millis())
        .map_err(serde::de::Error::custom)
}
impl Project {
    fn title(&self) -> &str {
        self.name
            .split_once(" - ")
            .map_or(self.name.as_str(), |v| v.0)
            .trim()
    }
    fn manga(&self) -> SManga {
        let mut desc = MarkdownDescription::default();
        if let Some(s) = &self.description {
            desc.description_html(s, BASE_URL, false);
        }
        desc.field("Publisher", self.publisher.as_deref());
        desc.links(
            &[
                (
                    self.license.clone().unwrap_or_else(|| "License".into()),
                    self.license_url.clone().unwrap_or_default(),
                ),
                (
                    "Original source".into(),
                    self.original_source.clone().unwrap_or_default(),
                ),
            ],
            "Links",
        );
        let mut seen = std::collections::HashSet::new();
        let genre = self
            .tags
            .iter()
            .chain(self.subtags.iter().filter(|s| {
                NUMBER
                    .as_ref()
                    .and_then(|re| re.find(s))
                    .is_none_or(|m| m.as_str() != s.as_str())
            }))
            .filter(|s| seen.insert(s.to_lowercase()))
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        SManga {
            url: format!("/details/{}", self.id),
            title: Some(self.title().into()),
            author: self.author.clone(),
            thumbnail_url: self.thumbnail_image.clone(),
            extra_info: self
                .publisher
                .iter()
                .map(|v| ext_common::api::ExtraInfo {
                    label: "Publisher".to_owned(),
                    value: v.clone(),
                })
                .collect(),
            external_links: [
                (
                    self.license.as_deref().unwrap_or("License"),
                    &self.license_url,
                ),
                ("Original source", &self.original_source),
            ]
            .into_iter()
            .filter_map(|(label, url)| {
                Some(ext_common::api::ExternalLink {
                    label: label.to_owned(),
                    url: url.clone().filter(|v| !v.is_empty())?,
                    language: None,
                })
            })
            .collect(),
            description: desc.build(),
            genre: Some(genre),
            initialized: true,
            ..SManga::default()
        }
    }
    fn chapter(&self, single: bool) -> SChapter {
        let part = self.name.split_once(" - ").map_or("", |v| v.1.trim());
        let name = [
            Some(part).filter(|s| !s.is_empty()),
            self.chapter_title.as_deref(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(": ");
        let chapter_number = self
            .chapter_number
            .or_else(|| {
                NUMBER
                    .as_ref()?
                    .captures(part)?
                    .get(1)?
                    .as_str()
                    .parse()
                    .ok()
            })
            .unwrap_or(if single { 1.0 } else { -1.0 });
        SChapter {
            url: format!("/viewer/{}", self.id),
            name: if name.is_empty() {
                "Chapter".into()
            } else {
                name
            },
            number: (chapter_number >= 0.0).then(|| chapter_number.to_string()),
            chapter_number,
            date_upload: self.created_at,
            ..SChapter::default()
        }
    }
}
fn list(series: &[Vec<Project>]) -> MangasPage {
    MangasPage {
        mangas: series
            .iter()
            .filter_map(|s| s.first().map(Project::manga))
            .collect(),
        has_next_page: false,
    }
}
impl ZealPlane {
    async fn projects(&self) -> Result<Vec<Project>, SourceError> {
        let response = self
            .net
            .send(Request::get("https://api.zealplane.com/api/projects"))
            .await?
            .success()?;
        serde_json::from_str(&response.text()).map_err(|e| SourceError::Other(e.to_string()))
    }
    async fn series(&self) -> Result<Vec<Vec<Project>>, SourceError> {
        let mut projects = self.projects().await?;
        projects.sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
        let mut indexes = HashMap::new();
        let mut series: Vec<Vec<Project>> = Vec::new();
        for p in projects {
            let i = *indexes.entry(p.title().to_lowercase()).or_insert_with(|| {
                series.push(vec![]);
                series.len() - 1
            });
            series
                .get_mut(i)
                .ok_or_else(|| SourceError::Other("invalid series index".to_owned()))?
                .push(p);
        }
        Ok(series)
    }
}
