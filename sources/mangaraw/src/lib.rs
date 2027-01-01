#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangaraw.co.uk";
const API_URL: &str = "https://api.mangarw.com/api/v1";
const SOURCE_ID: i64 = 7_355_525_645_759_373_300;
const PAGE_LIMIT: &str = "24";

const SORT_LABELS: &[&str] = &["月間人気", "週間人気", "日間人気", "最新更新"];
const SORT_VALUES: &[&str] = &["views_month", "views_week", "views_day", "latest"];

pub struct MangaRaw {
    info: SourceInfo,
    net: Net,
}

#[derive(Deserialize)]
struct PaginationDto {
    #[serde(rename = "hasMore")]
    has_more: bool,
}

#[derive(Deserialize)]
struct MangaListDto {
    data: Vec<MangaDto>,
    #[serde(default)]
    pagination: Option<PaginationDto>,
}

#[derive(Deserialize)]
struct GenreDto {
    name: String,
}

#[derive(Deserialize)]
struct MangaDto {
    id: i64,
    title: String,
    #[serde(default)]
    image: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    alternative: Option<String>,
    #[serde(default)]
    genres: Vec<GenreDto>,
    #[serde(default)]
    tags: Vec<GenreDto>,
}

#[derive(Deserialize)]
struct ApiResponse<T> {
    data: T,
}

#[derive(Deserialize)]
struct ChapterDto {
    id: i64,
    title: String,
    index: f32,
    #[serde(rename = "createdAt", default)]
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct ReaderDto {
    #[serde(rename = "storageUrl")]
    storage_url: String,
    content: Vec<ContentDto>,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum ContentDto {
    #[serde(rename = "selfhosted")]
    SelfHosted { data: ImageTemplateDto },
    #[serde(rename = "hotlink")]
    Hotlink { data: Vec<String> },
    #[serde(rename = "external")]
    External { data: Vec<String> },
}

#[derive(Deserialize)]
struct ImageTemplateDto {
    from: i64,
    to: i64,
    url: String,
}

fn parse_instant(text: Option<&str>) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    DateTime::parse_from_rfc3339(text).map_or(0, |datetime| datetime.timestamp_millis())
}

fn status_code(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => 1,
        Some("completed") => 2,
        _ => 0,
    }
}

impl MangaDto {
    fn to_manga(&self) -> SManga {
        let mut parts: Vec<&str> = Vec::new();
        if let Some(description) = self.description.as_deref() {
            parts.push(description);
        }
        if let Some(alternative) = self.alternative.as_deref()
            && !alternative.trim().is_empty()
        {
            parts.push(alternative);
        }
        let mut distinct: Vec<&str> = Vec::new();
        for name in self
            .genres
            .iter()
            .chain(self.tags.iter())
            .map(|genre| genre.name.as_str())
        {
            if !distinct.contains(&name) {
                distinct.push(name);
            }
        }
        SManga {
            url: self.id.to_string(),
            title: Some(self.title.clone()),
            thumbnail_url: self.image.clone(),
            description: Some(parts.join("\n\n")),
            genre: Some(distinct.join(", ")),
            status: status_code(self.status.as_deref()),
            ..SManga::default()
        }
    }
}

impl ChapterDto {
    fn to_chapter(&self) -> SChapter {
        SChapter {
            url: self.id.to_string(),
            name: self.title.clone(),
            chapter_number: self.index,
            date_upload: parse_instant(self.created_at.as_deref()),
            ..SChapter::default()
        }
    }
}

impl ReaderDto {
    fn to_pages(&self) -> Vec<Page> {
        self.content
            .iter()
            .flat_map(|content| content.image_urls(&self.storage_url))
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            })
            .collect()
    }
}

impl ContentDto {
    fn image_urls(&self, storage_url: &str) -> Vec<String> {
        match self {
            Self::SelfHosted { data } => (data.from..=data.to)
                .map(|page| {
                    format!(
                        "{storage_url}{}",
                        data.url.replace("{page}", &page.to_string())
                    )
                })
                .collect(),
            Self::Hotlink { data } => data.clone(),
            Self::External { data } => data
                .iter()
                .map(|path| format!("{storage_url}{path}"))
                .collect(),
        }
    }
}

impl MangaRaw {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangaRaw".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MangaRaw ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn read<T: DeserializeOwned>(&self, url: Url) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn browse(&self, page: i32, sort: &str) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/browse/"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("page", &page.to_string())
            .append_pair("limit", PAGE_LIMIT)
            .append_pair("sort", sort);
        let parsed: MangaListDto = self.read(url).await?;
        Ok(MangasPage {
            has_next_page: parsed
                .pagination
                .is_some_and(|pagination| pagination.has_more),
            mangas: parsed.data.iter().map(MangaDto::to_manga).collect(),
        })
    }
}

fn sort_value(filters: &[FilterChange]) -> &'static str {
    let state = filters
        .iter()
        .rev()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0);
    SORT_VALUES.get(state).copied().unwrap_or("views_month")
}

#[async_trait]
impl Source for MangaRaw {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "並び順".to_owned(),
            values: SORT_LABELS
                .iter()
                .map(|label| (*label).to_owned())
                .collect(),
            default: 0,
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
        self.browse(page, "views_month").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, "latest").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            return self.browse(page, sort_value(filters)).await;
        }
        let mut url = Url::parse(&format!("{API_URL}/search/"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut().append_pair("keyword", query);
        let parsed: MangaListDto = self.read(url).await?;
        Ok(MangasPage {
            has_next_page: parsed
                .pagination
                .is_some_and(|pagination| pagination.has_more),
            mangas: parsed.data.iter().map(MangaDto::to_manga).collect(),
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let updated = if fetch_details {
            let url = Url::parse(&format!("{API_URL}/manga/{}", manga.url))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let parsed: ApiResponse<MangaDto> = self.read(url).await?;
            parsed.data.to_manga()
        } else {
            manga.clone()
        };
        let chapters = if fetch_chapters {
            let url = Url::parse(&format!(
                "{API_URL}/manga/{}/chapters?order=desc",
                manga.url
            ))
            .map_err(|error| SourceError::Other(error.to_string()))?;
            let parsed: ApiResponse<Vec<ChapterDto>> = self.read(url).await?;
            parsed.data.iter().map(ChapterDto::to_chapter).collect()
        } else {
            chapters
        };
        let mut updated = updated;
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters,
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
            .map(|chapter| Some(format!("{BASE_URL}/chapter/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = Url::parse(&format!("{API_URL}/chapter/{}", chapter.url))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let parsed: ApiResponse<ReaderDto> = self.read(url).await?;
        Ok(parsed.data.to_pages())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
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

    fn parse(json: &str) -> MangaDto {
        serde_json::from_str(json).expect("manga dto")
    }

    #[test]
    fn joins_description_and_alternative() {
        let manga = parse(r#"{"id":1,"title":"T","description":"D","alternative":"A"}"#);
        assert_eq!(manga.to_manga().description.as_deref(), Some("D\n\nA"));
        let blank = parse(r#"{"id":1,"title":"T","description":"D","alternative":" "}"#);
        assert_eq!(blank.to_manga().description.as_deref(), Some("D"));
        let empty = parse(r#"{"id":1,"title":"T"}"#);
        assert_eq!(empty.to_manga().description.as_deref(), Some(""));
    }

    #[test]
    fn merges_genres_and_tags_without_duplicates() {
        let manga = parse(
            r#"{"id":1,"title":"T","genres":[{"name":"A"},{"name":"B"}],"tags":[{"name":"B"},{"name":"C"}]}"#,
        );
        assert_eq!(manga.to_manga().genre.as_deref(), Some("A, B, C"));
    }

    #[test]
    fn maps_status_names() {
        assert_eq!(status_code(Some("ongoing")), 1);
        assert_eq!(status_code(Some("COMPLETED")), 2);
        assert_eq!(status_code(Some("hiatus")), 0);
        assert_eq!(status_code(None), 0);
    }

    #[test]
    fn expands_selfhosted_page_templates() {
        let content: ContentDto = serde_json::from_str(
            r#"{"type":"selfhosted","data":{"from":0,"to":2,"url":"/library/1/2/{page}.webp"}}"#,
        )
        .expect("content");
        assert_eq!(
            content.image_urls("https://cdn"),
            vec![
                "https://cdn/library/1/2/0.webp",
                "https://cdn/library/1/2/1.webp",
                "https://cdn/library/1/2/2.webp"
            ]
        );
    }

    #[test]
    fn expands_hotlink_and_external_content() {
        let hotlink: ContentDto =
            serde_json::from_str(r#"{"type":"hotlink","data":["https://a/1.jpg"]}"#)
                .expect("hotlink");
        assert_eq!(hotlink.image_urls("https://cdn"), vec!["https://a/1.jpg"]);
        let external: ContentDto =
            serde_json::from_str(r#"{"type":"external","data":["/x.jpg"]}"#).expect("external");
        assert_eq!(
            external.image_urls("https://cdn"),
            vec!["https://cdn/x.jpg"]
        );
    }

    #[test]
    fn parses_iso_instants() {
        assert_eq!(
            parse_instant(Some("2025-09-01T02:02:01.577Z")),
            1_756_692_121_577
        );
        assert_eq!(parse_instant(Some("nonsense")), 0);
        assert_eq!(parse_instant(None), 0);
    }

    #[test]
    fn maps_sort_filter_state_to_api_value() {
        let change = FilterChange {
            position: 0,
            select_state: Some(3),
            ..FilterChange::default()
        };
        assert_eq!(sort_value(&[change]), "latest");
        assert_eq!(sort_value(&[]), "views_month");
    }
}
