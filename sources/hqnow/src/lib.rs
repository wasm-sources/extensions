#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use unicode_normalization::UnicodeNormalization;
use url::Url;

use crate::dto::{
    ChapterByIdDto, ComicBookDto, Envelope, HqsByFiltersDto, HqsByIdDto, HqsByNameDto,
    RecentlyUpdatedHqsDto,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.hq-now.com";
const GRAPHQL_URL: &str = "https://admin.hq-now.com/graphql";
const SOURCE_ID: i64 = 1_639_829_368_022_947_378;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;

const POPULAR_QUERY: &str = r"query getHqsByFilters(
    $orderByViews: Boolean,
    $limit: Int,
    $publisherId: Int,
    $loadCovers: Boolean
) {
    getHqsByFilters(
        orderByViews: $orderByViews,
        limit: $limit,
        publisherId: $publisherId,
        loadCovers: $loadCovers
    ) {
        id
        name
        editoraId
        status
        publisherName
        hqCover
        synopsis
        updatedAt
    }
}";

const LATEST_QUERY: &str = r"query getRecentlyUpdatedHqs {
    getRecentlyUpdatedHqs {
        name
        hqCover
        synopsis
        id
        updatedAt
        updatedChapters
    }
}";

const SEARCH_QUERY: &str = r"query getHqsByName($name: String!) {
    getHqsByName(name: $name) {
        id
        name
        editoraId
        status
        publisherName
        impressionsCount
    }
}";

const DETAIL_QUERY: &str = r"query getHqsById($id: Int!) {
    getHqsById(id: $id) {
        id
        name
        synopsis
        editoraId
        status
        publisherName
        hqCover
        impressionsCount
        capitulos {
            name
            id
            number
        }
    }
}";

const PAGE_QUERY: &str = r"query getChapterById($chapterId: Int!) {
    getChapterById(chapterId: $chapterId) {
        name
        number
        oneshot
        pictures {
            pictureUrl
        }
    }
}";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GraphQlRequest<V> {
    #[serde(skip_serializing_if = "Option::is_none")]
    operation_name: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    query: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    variables: Option<V>,
}

#[derive(Serialize)]
struct PopularVariables {
    #[serde(rename = "orderByViews")]
    order_by_views: bool,
    #[serde(rename = "loadCovers")]
    load_covers: bool,
    limit: i32,
}

#[derive(Serialize)]
struct NameVariables {
    name: String,
}

#[derive(Serialize)]
struct IdVariables {
    id: i32,
}

#[derive(Serialize)]
struct ChapterVariables {
    #[serde(rename = "chapterId")]
    chapter_id: i32,
}

pub struct HQNow {
    info: SourceInfo,
    net: Net,
}

fn chapter_id(chapter: &SChapter) -> Result<i32, SourceError> {
    chapter
        .url
        .split_once("/chapter/")
        .map(|(_, rest)| rest.split('/').next().unwrap_or_default())
        .and_then(|id| id.parse::<i32>().ok())
        .ok_or_else(|| SourceError::Other(format!("invalid chapter url: {}", chapter.url)))
}

fn to_slug(text: &str) -> String {
    let ascii: String = text.nfd().filter(char::is_ascii).collect();
    let cleaned: String = ascii
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || ch.is_ascii_whitespace())
        .collect();
    cleaned
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
        .to_lowercase()
}

fn status_code(status: &str) -> i32 {
    match status {
        "Concluído" => COMPLETED,
        "Em Andamento" => ONGOING,
        _ => 0,
    }
}

fn comic_url(comic: &ComicBookDto) -> String {
    format!("/hq/{}/{}", comic.id, to_slug(&comic.name))
}

fn to_manga(comic: &ComicBookDto) -> SManga {
    SManga {
        url: comic_url(comic),
        title: Some(comic.name.clone()),
        thumbnail_url: Some(comic.cover.clone()),
        ..SManga::default()
    }
}

fn chapter_url(comic: &ComicBookDto, chapter: &crate::dto::ChapterDto) -> String {
    format!(
        "/hq-reader/{}/{}/chapter/{}/page/1",
        comic.id,
        to_slug(&comic.name),
        chapter.id
    )
}

fn to_chapter(comic: &ComicBookDto, chapter: &crate::dto::ChapterDto) -> SChapter {
    SChapter {
        url: chapter_url(comic, chapter),
        name: if chapter.name.is_empty() {
            format!("#{}", chapter.number)
        } else {
            format!("#{} - {}", chapter.number, chapter.name)
        },
        ..SChapter::default()
    }
}

impl HQNow {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "HQ Now!".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("HQ Now! ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn graphql<V: Serialize, T: DeserializeOwned>(
        &self,
        operation: &'static str,
        query: &'static str,
        variables: Option<V>,
    ) -> Result<T, SourceError> {
        let body = GraphQlRequest {
            operation_name: Some(operation),
            query: Some(query),
            variables,
        };
        let payload = serde_json::to_vec(&body)
            .map_err(|error| SourceError::Other(format!("invalid request body: {error}")))?;
        let request = Request::post(GRAPHQL_URL, payload)
            .header("Content-Type", "application/json")
            .header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?.success()?;
        let envelope: Envelope<T> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid json response: {error}")))?;
        if let Some(errors) = envelope.errors.filter(|errors| !errors.is_empty()) {
            let messages = errors
                .iter()
                .map(|error| error.message.clone())
                .collect::<Vec<_>>()
                .join("\n");
            return Err(SourceError::Other(messages));
        }
        envelope.data.ok_or_else(|| {
            SourceError::Other("GraphQL response is missing the 'data' field".to_owned())
        })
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
impl Source for HQNow {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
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
        let data: HqsByFiltersDto = self
            .graphql(
                "getHqsByFilters",
                POPULAR_QUERY,
                Some(PopularVariables {
                    order_by_views: true,
                    load_covers: true,
                    limit: 300,
                }),
            )
            .await?;
        Ok(MangasPage {
            mangas: data.items.iter().map(to_manga).collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let data: RecentlyUpdatedHqsDto = self
            .graphql("getRecentlyUpdatedHqs", LATEST_QUERY, None::<()>)
            .await?;
        Ok(MangasPage {
            mangas: data.items.iter().map(to_manga).collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return Err(SourceError::Other(
                "getMangaByUrl not implemented".to_owned(),
            ));
        }
        let data: HqsByNameDto = self
            .graphql(
                "getHqsByName",
                SEARCH_QUERY,
                Some(NameVariables {
                    name: query.to_owned(),
                }),
            )
            .await?;
        Ok(MangasPage {
            mangas: data.items.iter().map(to_manga).collect(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = manga
            .url
            .split_once("/hq/")
            .map(|(_, rest)| rest.split('/').next().unwrap_or_default())
            .and_then(|id| id.parse::<i32>().ok())
            .ok_or_else(|| SourceError::Other(format!("invalid manga url: {}", manga.url)))?;
        let data: HqsByIdDto = self
            .graphql("getHqsById", DETAIL_QUERY, Some(IdVariables { id }))
            .await?;
        let comic = data
            .items
            .first()
            .ok_or_else(|| SourceError::Other("no comic with that id".to_owned()))?;
        manga.title = Some(comic.name.clone());
        manga.thumbnail_url = Some(comic.cover.clone());
        manga.description = Some(comic.synopsis.clone());
        manga.author = Some(comic.publisher_name.clone());
        manga.status = status_code(&comic.status);
        manga.initialized = true;
        let chapters = comic
            .chapters
            .iter()
            .rev()
            .map(|chapter| to_chapter(comic, chapter))
            .collect();
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let request = chapter_id(chapter)?;
        let data: ChapterByIdDto = self
            .graphql(
                "getChapterById",
                PAGE_QUERY,
                Some(ChapterVariables {
                    chapter_id: request,
                }),
            )
            .await?;
        Ok(data
            .chapter
            .pictures
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.picture_url.clone()),
                music_key: None,
            })
            .collect())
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
    fn builds_the_slug_the_way_the_site_does() {
        assert_eq!(to_slug("Invencível (2003)"), "invencivel-2003");
        assert_eq!(to_slug("The Walking Dead"), "the-walking-dead");
        assert_eq!(
            to_slug("Batman - Cavaleiro Branco do Futuro (2022)"),
            "batman-cavaleiro-branco-do-futuro-2022"
        );
        assert_eq!(to_slug("Love"), "love");
    }

    #[test]
    fn maps_the_site_statuses() {
        assert_eq!(status_code("Concluído"), 2);
        assert_eq!(status_code("Em Andamento"), 1);
        assert_eq!(status_code("Outro"), 0);
    }

    #[test]
    fn builds_the_manga_url_and_chapters() {
        let comic = ComicBookDto {
            chapters: Vec::new(),
            cover: String::new(),
            id: 2219,
            name: "Invencível (2003)".to_owned(),
            publisher_name: String::new(),
            status: String::new(),
            synopsis: String::new(),
        };
        assert_eq!(to_manga(&comic).url, "/hq/2219/invencivel-2003");
        let chapter = crate::dto::ChapterDto {
            id: 28007,
            name: String::new(),
            number: "144".to_owned(),
            pictures: Vec::new(),
        };
        let parsed = to_chapter(&comic, &chapter);
        assert_eq!(
            parsed.url,
            "/hq-reader/2219/invencivel-2003/chapter/28007/page/1"
        );
        assert_eq!(parsed.name, "#144");
    }

    #[test]
    fn appends_the_chapter_name_when_present() {
        let comic = ComicBookDto {
            chapters: Vec::new(),
            cover: String::new(),
            id: 1,
            name: "A B".to_owned(),
            publisher_name: String::new(),
            status: String::new(),
            synopsis: String::new(),
        };
        let chapter = crate::dto::ChapterDto {
            id: 2,
            name: "Final".to_owned(),
            number: "10".to_owned(),
            pictures: Vec::new(),
        };
        assert_eq!(to_chapter(&comic, &chapter).name, "#10 - Final");
    }

    #[test]
    fn serializes_the_request_like_kotlin_does() {
        let body = GraphQlRequest {
            operation_name: Some("getHqsByFilters"),
            query: Some(POPULAR_QUERY),
            variables: Some(PopularVariables {
                order_by_views: true,
                load_covers: true,
                limit: 300,
            }),
        };
        let text = serde_json::to_string(&body).unwrap();
        assert!(
            text.starts_with(
                r#"{"operationName":"getHqsByFilters","query":"query getHqsByFilters("#
            )
        );
        assert!(
            text.ends_with(r#""variables":{"orderByViews":true,"loadCovers":true,"limit":300}}"#)
        );
        let body = GraphQlRequest::<()> {
            operation_name: Some("getRecentlyUpdatedHqs"),
            query: Some(LATEST_QUERY),
            variables: None,
        };
        let text = serde_json::to_string(&body).unwrap();
        assert!(!text.contains("variables"));
    }

    #[test]
    fn parses_the_chapter_id_out_of_the_reader_url() {
        let chapter = SChapter {
            url: "/hq-reader/2219/invencivel-2003/chapter/28007/page/1".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(chapter_id(&chapter).ok(), Some(28007));
    }
}
