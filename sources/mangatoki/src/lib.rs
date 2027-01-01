#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = std::sync::Arc<dyn Fn() -> i64 + Send + Sync>;

const DEFAULT_BASE_URL: &str = "https://mg.mangatoki2.com";
const SOURCE_ID: i64 = 4_508_536_222_287_686_857;
const PAGE_SIZE: i32 = 30;
const VIEW_SORT: usize = 3;
const COMPLETED: i32 = 2;
const PREF_OVERRIDE_BASE_URL: &str = "overrideBaseUrl";
const PREF_TITLE: &str = "Custom Base URL";
const PREF_DIALOG_MESSAGE: &str = "Leave blank to use the default URL.";

const SEARCH_TYPES: &[(&str, &str)] = &[
    ("제목", "title"),
    ("작가", "artist"),
    ("캐릭터", "character"),
    ("태그", "tag"),
];

const SORTS: &[(&str, &str); 5] = &[
    ("최신순", "created_at"),
    ("주간 BEST", "week"),
    ("월간 BEST", "month"),
    ("조회수순", "view"),
    ("오래된순", "oldest"),
];

const DESCRIBED_NAMESPACES: &[&str] = &["artist", "group", "series", "character", "type"];

static MARKDOWN_SPECIAL: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[\\*_\[\]<`]").ok());

#[derive(Deserialize)]
struct MangaListDto {
    posts: Vec<MangaDto>,
    total: i32,
}

#[derive(Deserialize)]
struct MangaDto {
    id: i32,
    title: String,
    image: Option<String>,
    #[serde(default)]
    images: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(rename = "created_at")]
    created_at: Option<String>,
}

pub struct Mangatoki {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    base_url: Mutex<String>,
}

impl Mangatoki {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "망가토끼".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("망가토끼 ({})", lang.to_uppercase()),
                base_url: Some(DEFAULT_BASE_URL.to_owned()),
                home_url: Some(DEFAULT_BASE_URL.to_owned()),
            },
            net,
            _now: now,
            base_url: Mutex::new(DEFAULT_BASE_URL.to_owned()),
        }
    }

    fn base_url(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| DEFAULT_BASE_URL.to_owned(), |guard| guard.clone())
    }

    fn api_url(&self) -> Result<Url, SourceError> {
        let mut url = Url::parse(&self.base_url())
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid api url".to_owned()))?
            .extend(["api", "manga"]);
        Ok(url)
    }

    fn image_base_url(&self) -> Result<Url, SourceError> {
        let base = Url::parse(&self.base_url())
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let host = base
            .host_str()
            .ok_or_else(|| SourceError::Other("missing host".to_owned()))?;
        let stripped = host.strip_prefix("mg.").unwrap_or(host);
        Url::parse(&format!("https://img.{stripped}"))
            .map_err(|error| SourceError::Other(format!("invalid image url: {error}")))
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}/manga/{}", self.base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}/manga/{}", self.base_url(), chapter.url)
    }

    fn preferences(&self) -> Vec<Preference> {
        let current = self.base_url();
        vec![Preference::EditTextPreference {
            key: Some(PREF_OVERRIDE_BASE_URL.to_owned()),
            title: Some(PREF_TITLE.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(DEFAULT_BASE_URL.to_owned()),
            dialog_title: Some(PREF_TITLE.to_owned()),
            dialog_message: Some(PREF_DIALOG_MESSAGE.to_owned()),
            text: None,
        }]
    }

    async fn get_json(&self, url: &Url) -> Result<Vec<u8>, SourceError> {
        Ok(self
            .net
            .send(Request::get(url.as_str()))
            .await?
            .success()?
            .body)
    }

    async fn fetch_list(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let text = query.trim();
        let mut url = self.api_url()?;
        if !text.is_empty() {
            let (kind, value) = genre_tag(text).unwrap_or_else(|| {
                let kind = search_type(filters);
                let value = if kind == "tag" {
                    text.replace(' ', "_")
                } else {
                    text.to_owned()
                };
                (kind.to_owned(), value)
            });
            url.path_segments_mut()
                .map_err(|()| SourceError::Other("invalid api url".to_owned()))?
                .push("search");
            url.query_pairs_mut()
                .append_pair("type", &kind)
                .append_pair("q", &value);
        }
        url.query_pairs_mut()
            .append_pair("page", &page.to_string())
            .append_pair("limit", &PAGE_SIZE.to_string())
            .append_pair("sort", sort_value(filters));
        let body = self.get_json(&url).await?;
        let dto: MangaListDto = serde_json::from_slice(&body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let image_url = self.image_base_url()?;
        let mangas = dto
            .posts
            .iter()
            .map(|post| post.to_smanga(&image_url))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: has_next_page(page, dto.total),
        })
    }

    async fn fetch_manga(&self, id: &str) -> Result<MangaDto, SourceError> {
        let mut url = self.api_url()?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid api url".to_owned()))?
            .push(id);
        let body = self.get_json(&url).await?;
        serde_json::from_slice(&body).map_err(|error| SourceError::Other(format!("json: {error}")))
    }
}

fn has_next_page(page: i32, total: i32) -> bool {
    page * PAGE_SIZE < total
}

fn search_type(filters: &[FilterChange]) -> &'static str {
    filters
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|index| SEARCH_TYPES.get(index))
        .map_or("title", |(_, value)| *value)
}

fn sort_value(filters: &[FilterChange]) -> &'static str {
    filters
        .iter()
        .find(|change| change.position == 1)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|index| SORTS.get(index))
        .map_or(SORTS[0].1, |(_, value)| *value)
}

fn genre_tag(text: &str) -> Option<(String, String)> {
    let (namespace, rest) = if let Some(rest) = text.strip_suffix(" ♀") {
        ("female", rest)
    } else {
        let rest = text.strip_suffix(" ♂")?;
        ("male", rest)
    };
    Some((
        "tag".to_owned(),
        format!("{namespace}:{}", rest.trim().replace(' ', "_")),
    ))
}

fn readable(text: &str) -> String {
    text.replace('_', " ")
}

fn escape_markdown(text: &str) -> String {
    MARKDOWN_SPECIAL.as_ref().map_or_else(
        || text.to_owned(),
        |re| re.replace_all(text, "\\$0").into_owned(),
    )
}

fn parse_date(created_at: Option<&str>) -> i64 {
    created_at
        .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
        .map_or(0, |date| date.timestamp_millis())
}

impl MangaDto {
    fn to_smanga(&self, image_url: &Url) -> Result<SManga, SourceError> {
        Ok(SManga {
            url: self.id.to_string(),
            title: Some(self.title.clone()),
            thumbnail_url: self
                .image
                .as_deref()
                .map(|image| resolve(image_url, image))
                .transpose()?,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        })
    }

    fn to_details(&self, image_url: &Url) -> Result<SManga, SourceError> {
        let mut manga = self.to_smanga(image_url)?;
        let artists = self.tag_values("artist");
        manga.author = non_empty(&artists);
        if manga.author.is_none() {
            manga.author = non_empty(&self.tag_values("group"));
        }
        manga.artist = non_empty(&artists);
        manga.genres = self
            .tags
            .iter()
            .filter_map(|tag| Self::genre_value(tag))
            .collect();
        manga.genre = non_empty(&manga.genres);
        manga.extra_info = [
            ("Series", Some(self.tag_values("series").join(", "))),
            ("Characters", Some(self.tag_values("character").join(", "))),
            ("Groups", Some(self.tag_values("group").join(", "))),
            (
                "Pages",
                (!self.images.is_empty()).then(|| self.images.len().to_string()),
            ),
            ("Type", Some(self.tag_values("type").join(", "))),
        ]
        .into_iter()
        .filter_map(|(label, value)| {
            value
                .filter(|s| !s.trim().is_empty())
                .map(|value| ext_common::api::ExtraInfo {
                    label: label.to_owned(),
                    value,
                })
        })
        .collect();
        manga.description = self.description();
        manga.status = COMPLETED;
        manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
        manga.initialized = true;
        Ok(manga)
    }

    fn genre_value(tag: &str) -> Option<String> {
        let mut parts = tag.splitn(2, ':');
        let namespace = parts.next().unwrap_or_default();
        let Some(value) = parts.next() else {
            return Some(readable(tag));
        };
        match namespace {
            "female" => Some(format!("{} ♀", readable(value))),
            "male" => Some(format!("{} ♂", readable(value))),
            _ if DESCRIBED_NAMESPACES.contains(&namespace) => None,
            _ => Some(readable(value)),
        }
    }

    fn description(&self) -> Option<String> {
        let fields = [
            ("Series", self.tag_values("series").join(", ")),
            ("Characters", self.tag_values("character").join(", ")),
            ("Groups", self.tag_values("group").join(", ")),
            ("Type", self.tag_values("type").join(", ")),
            (
                "Pages",
                if self.images.is_empty() {
                    String::new()
                } else {
                    self.images.len().to_string()
                },
            ),
        ];
        let parts: Vec<String> = fields
            .into_iter()
            .filter(|(_, value)| !value.trim().is_empty())
            .map(|(label, value)| {
                format!(
                    "**{}:** {}",
                    escape_markdown(label),
                    escape_markdown(value.trim())
                )
            })
            .collect();
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(" · "))
        }
    }

    fn to_chapter(&self) -> SChapter {
        SChapter {
            url: self.id.to_string(),
            name: "Chapter".to_owned(),
            chapter_number: -1.0,
            scanlators: self.tag_values("group"),
            scanlator: non_empty(&self.tag_values("group")),
            date_upload: parse_date(self.created_at.as_deref()),
            ..SChapter::default()
        }
    }

    fn to_pages(&self, image_url: &Url) -> Result<Vec<Page>, SourceError> {
        self.images
            .iter()
            .enumerate()
            .map(|(index, path)| {
                Ok(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(resolve(image_url, path)?),
                    music_key: None,
                })
            })
            .collect()
    }

    fn tag_values(&self, namespace: &str) -> Vec<String> {
        let prefix = format!("{namespace}:");
        self.tags
            .iter()
            .filter(|tag| tag.starts_with(&prefix))
            .map(|tag| readable(tag.split_once(':').map_or("", |(_, value)| value)))
            .collect()
    }
}

fn non_empty(values: &[String]) -> Option<String> {
    let joined = values.join(", ");
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

fn resolve(base: &Url, path: &str) -> Result<String, SourceError> {
    base.join(path)
        .map(|url| url.to_string())
        .map_err(|error| SourceError::Other(format!("invalid image path {path}: {error}")))
}

#[async_trait]
impl Source for Mangatoki {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "검색 대상".to_owned(),
                values: SEARCH_TYPES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "정렬".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(text) = value
            && let Ok(mut guard) = self.base_url.lock()
        {
            *guard = if text.trim().is_empty() {
                DEFAULT_BASE_URL.to_owned()
            } else {
                text
            };
        }
        Ok(self.preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let filters = [FilterChange {
            position: 1,
            select_state: Some(i32::try_from(VIEW_SORT).unwrap_or_default()),
            ..FilterChange::default()
        }];
        self.fetch_list(page, "", &filters).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list(page, "", &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.fetch_list(page, query, filters).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let dto = self.fetch_manga(&manga.url).await?;
        let image_url = self.image_base_url()?;
        Ok(MangaUpdate {
            manga: dto.to_details(&image_url)?,
            chapters: vec![dto.to_chapter()],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| self.manga_url(manga)),
            chapters
                .iter()
                .map(|chapter| Some(self.chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let dto = self.fetch_manga(&chapter.url).await?;
        dto.to_pages(&self.image_base_url()?)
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
    fn gendered_genres_become_namespaced_tags() {
        assert_eq!(
            genre_tag("big breasts ♀"),
            Some(("tag".to_owned(), "female:big_breasts".to_owned()))
        );
        assert_eq!(
            genre_tag("school life ♂"),
            Some(("tag".to_owned(), "male:school_life".to_owned()))
        );
        assert_eq!(genre_tag("big breasts"), None);
    }

    #[test]
    fn genre_values_are_readable() {
        assert_eq!(
            MangaDto::genre_value("female:big_breasts").as_deref(),
            Some("big breasts ♀")
        );
        assert_eq!(MangaDto::genre_value("group:some_group"), None);
        assert_eq!(MangaDto::genre_value("plain").as_deref(), Some("plain"));
    }

    #[test]
    fn description_lists_only_filled_fields() {
        let dto = MangaDto {
            id: 1,
            title: "t".to_owned(),
            image: None,
            images: vec!["a".to_owned(), "b".to_owned()],
            tags: vec!["type:doujinshi".to_owned()],
            created_at: None,
        };
        assert_eq!(
            dto.description().as_deref(),
            Some("**Type:** doujinshi · **Pages:** 2")
        );
    }

    #[test]
    fn page_size_boundary_drives_the_next_page_flag() {
        assert!(has_next_page(1, 2523));
        assert!(has_next_page(2, 61));
        assert!(!has_next_page(2, 60));
    }
}
