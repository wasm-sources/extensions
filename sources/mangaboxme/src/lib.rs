#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use unicode_normalization::UnicodeNormalization;
use url::Url;

use crate::dto::{
    DetailsResponse, Episode, FeaturedResponse, HonshiManga, ImagesResponse, MangaDetails,
    MovieRentalStatus, SearchResponse, SectionItem,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.mangabox.me";
const API_URL: &str = "https://www.mangabox.me/api/honshi/graphql";
const JSONRPC_URL: &str = "https://www.mangabox.me/api/honshi/jsonrpc";
const SOURCE_ID: i64 = 1_624_494_110_013_319_952;
const HIDE_LOCKED_PREF_KEY: &str = "hide_locked";

const RANKING_QUERY: &str = "query Ranking {\n  featured {\n    sections {\n      ... on RankingSection {\n        items {\n          mangaID\n          title\n        }\n      }\n    }\n  }\n}";
const NEW_ARRIVALS_QUERY: &str = "query NewArrivals {\n  featured {\n    sections {\n      ... on NewArrivalsSection {\n        items {\n          mangaID\n          title\n        }\n      }\n    }\n  }\n}";
const SEARCH_QUERY: &str =
    "query Search {\n  honshiMangas {\n    mangaID\n    title\n    searchKeywords\n  }\n}";

pub struct Mangaboxme {
    info: SourceInfo,
    net: Net,
    now: Clock,
    hide_locked: Mutex<bool>,
}

impl Mangaboxme {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangaBox".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("MangaBox ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(format!("{BASE_URL}/reader/")),
            },
            net,
            now,
            hide_locked: Mutex::new(false),
        }
    }

    fn now_seconds(&self) -> i64 {
        (self.now)() / 1000
    }

    fn hides_locked(&self) -> bool {
        self.hide_locked.lock().is_ok_and(|guard| *guard)
    }

    fn preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF_KEY.to_owned()),
            title: Some("Hide Locked Chapters".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(self.hides_locked()),
            default: false,
        }]
    }

    async fn post_json(&self, url: &str, body: String) -> Result<String, SourceError> {
        let request = Request::post(url, body.into_bytes())
            .header("Content-Type", "application/json")
            .header("X-Requested-With", "XMLHttpRequest");
        Ok(self.net.send(request).await?.success()?.text())
    }

    async fn graphql<T: DeserializeOwned>(
        &self,
        query: &str,
        operation: &str,
    ) -> Result<T, SourceError> {
        let body = graphql_body(query, operation)?;
        let text = self.post_json(API_URL, body).await?;
        let envelope: Value =
            serde_json::from_str(&text).map_err(|error| SourceError::Other(error.to_string()))?;
        if let Some(errors) = envelope.get("errors").and_then(Value::as_array)
            && !errors.is_empty()
        {
            let messages: Vec<&str> = errors
                .iter()
                .map(|error| error.get("message").and_then(Value::as_str).unwrap_or(""))
                .collect();
            return Err(SourceError::Other(messages.join("\n")));
        }
        let data = envelope.get("data").cloned().ok_or_else(|| {
            SourceError::Other("GraphQL response is missing the 'data' field".to_owned())
        })?;
        serde_json::from_value(data).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn featured(&self, query: &str, operation: &str) -> Result<MangasPage, SourceError> {
        let response: FeaturedResponse = self.graphql(query, operation).await?;
        let mangas = response
            .featured
            .sections
            .iter()
            .flat_map(|section| section.items.iter())
            .map(section_item_manga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }
}

fn graphql_body(query: &str, operation: &str) -> Result<String, SourceError> {
    #[derive(serde::Serialize)]
    struct GraphQlBody<'a> {
        #[serde(rename = "operationName")]
        operation_name: &'a str,
        query: &'a str,
    }
    serde_json::to_string(&GraphQlBody {
        operation_name: operation,
        query,
    })
    .map_err(|error| SourceError::Other(error.to_string()))
}

fn rpc_body(manga_id: &str) -> Result<String, SourceError> {
    #[derive(serde::Serialize)]
    struct RpcRequest<'a> {
        jsonrpc: &'a str,
        method: &'a str,
        params: MangaParams<'a>,
    }
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct MangaParams<'a> {
        manga_id: &'a str,
        with_tags: i32,
    }
    serde_json::to_string(&RpcRequest {
        jsonrpc: "2.0",
        method: "get_all_episodes_by_manga_id",
        params: MangaParams {
            manga_id,
            with_tags: 1,
        },
    })
    .map_err(|error| SourceError::Other(error.to_string()))
}

fn section_item_manga(item: &SectionItem) -> SManga {
    SManga {
        url: item.manga_id.to_string(),
        title: Some(item.title.clone()),
        thumbnail_url: Some(dto::thumbnail(item.manga_id)),
        ..SManga::default()
    }
}

fn honshi_manga(item: &HonshiManga) -> SManga {
    SManga {
        url: item.manga_id.to_string(),
        title: Some(item.title.clone()),
        thumbnail_url: Some(dto::thumbnail(item.manga_id)),
        ..SManga::default()
    }
}

fn normalize(value: &str) -> String {
    value.nfkc().collect::<String>().to_lowercase()
}

fn join_names(lists: &[&Option<Vec<dto::Tag>>]) -> String {
    let mut names = Vec::new();
    for list in lists {
        for tag in list.iter().flatten() {
            names.push(tag.name.clone());
        }
    }
    names.join(", ")
}

fn details_to_manga(details: &MangaDetails) -> SManga {
    SManga {
        title: Some(details.title.clone()),
        description: details.description.clone(),
        thumbnail_url: Some(dto::thumbnail(details.id)),
        author: details.authors.as_ref().map(|authors| {
            authors
                .iter()
                .map(|author| author.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        }),
        genre: details
            .tags
            .as_ref()
            .map(|tags| join_names(&[&tags.genre, &tags.subgenre, &tags.original])),
        initialized: true,
        ..SManga::default()
    }
}

fn volume_label(volume: f32) -> String {
    if volume.fract() == 0.0 {
        format!("{volume:.0}")
    } else {
        format!("{volume}")
    }
}

fn is_open(episode: &Episode, now: i64) -> bool {
    match (episode.published_date, episode.expired_date) {
        (Some(published), Some(expired)) => published <= now && now < expired,
        _ => false,
    }
}

fn is_locked(episode: &Episode, now: i64) -> bool {
    let purchased = episode
        .coin_rental_status
        .as_ref()
        .and_then(|status| status.purchased);
    let expired = episode
        .free_rental_status
        .as_ref()
        .and_then(|status| status.expired)
        .or_else(|| {
            episode
                .coin_rental_status
                .as_ref()
                .and_then(|status| status.expired)
        });
    purchased.is_none() && !is_open(episode, now) && expired.is_none_or(|date| date < now)
}

fn episode_date(episode: &Episode, now: i64) -> i64 {
    let started = episode
        .free_rental_status
        .as_ref()
        .and_then(|status| status.started)
        .into_iter()
        .chain(
            episode
                .coin_rental_status
                .as_ref()
                .and_then(|status| status.started),
        )
        .chain(
            episode
                .movie_rental_status
                .as_ref()
                .and_then(|status: &MovieRentalStatus| status.started),
        )
        .chain(episode.published_date.filter(|_| is_open(episode, now)));
    let candidates: Vec<i64> = episode
        .appeared_date
        .into_iter()
        .chain(started)
        .filter(|date| (1_385_823_600..4_070_908_800).contains(date))
        .collect();
    candidates.into_iter().min().map_or(0, |date| date * 1000)
}

fn episode_to_chapter(episode: &Episode, manga_id: &str, now: i64) -> SChapter {
    let lock = if is_locked(episode, now) {
        "\u{1f512} "
    } else {
        ""
    };
    let name = episode
        .display_volume
        .clone()
        .unwrap_or_else(|| format!("第{}話", volume_label(episode.volume)));
    let mut memo = Map::new();
    memo.insert("mangaId".to_owned(), Value::String(manga_id.to_owned()));
    SChapter {
        url: episode.id.to_string(),
        name: format!("{lock}{name}"),
        chapter_number: episode.volume,
        date_upload: episode_date(episode, now),
        memo,
        ..SChapter::default()
    }
}

fn encode_query(value: &str) -> String {
    use std::fmt::Write;

    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn image_page_url(image_url: &str, mask: i64) -> String {
    format!(
        "{BASE_URL}/api/honshi/image?d={}#{mask}",
        encode_query(image_url)
    )
}

fn chapter_url(chapter: &SChapter) -> String {
    let manga_id = chapter
        .memo
        .get("mangaId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    format!("{BASE_URL}/reader/{manga_id}/episodes/{}/", chapter.url)
}

#[async_trait]
impl Source for Mangaboxme {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Self::preferences(self))
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(value) = value
            && let Ok(mut guard) = self.hide_locked.lock()
        {
            *guard = value;
        }
        Ok(Self::preferences(self))
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.featured(RANKING_QUERY, "Ranking").await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.featured(NEW_ARRIVALS_QUERY, "NewArrivals").await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let response: SearchResponse = self.graphql(SEARCH_QUERY, "Search").await?;
        let keyword = normalize(query);
        let mangas = response
            .honshi_mangas
            .iter()
            .filter(|manga| {
                manga
                    .search_keywords
                    .iter()
                    .chain(std::iter::once(&manga.title))
                    .any(|value| normalize(value).contains(&keyword))
            })
            .map(honshi_manga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let body = rpc_body(&manga.url)?;
        let text = self.post_json(JSONRPC_URL, body).await?;
        let details: DetailsResponse =
            serde_json::from_str(&text).map_err(|error| SourceError::Other(error.to_string()))?;
        let result = details.result;
        let now = self.now_seconds();
        let hide_locked = self.hides_locked();
        let mut chapters: Vec<SChapter> = result
            .episodes
            .iter()
            .filter(|episode| {
                episode.downloadable_date <= now && (!hide_locked || !is_locked(episode, now))
            })
            .map(|episode| episode_to_chapter(episode, &manga.url, now))
            .collect();
        chapters.reverse();
        Ok(MangaUpdate {
            manga: details_to_manga(&result),
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/reader/{}/episodes/", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{BASE_URL}/api/honshi/episode/{}/images", chapter.url);
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?;
        if response.code == 404 {
            return Err(SourceError::Other(
                "Log in via WebView and rent or purchase this chapter to read.".to_owned(),
            ));
        }
        let response = response.success()?;
        let images: ImagesResponse = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(images
            .image_urls
            .iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_page_url(image_url, images.mask)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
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
        let key = Url::parse(&url)
            .ok()
            .and_then(|url| url.fragment().map(str::to_owned))
            .and_then(|fragment| fragment.parse::<i8>().ok())
            .map(i8::cast_unsigned);
        let response = self.net.send(Request::get(url)).await?.success()?;
        let fetched = match key {
            Some(key) => Fetched {
                content_type: response
                    .header("content-type")
                    .unwrap_or("image/jpeg")
                    .to_owned(),
                body: response.body.iter().map(|byte| byte ^ key).collect(),
            },
            None => response.into_fetched(),
        };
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
    fn graphql_bodies_name_the_operation_first() {
        let body = graphql_body("query X { y }", "X").expect("body");
        assert_eq!(body, r#"{"operationName":"X","query":"query X { y }"}"#);
    }

    #[test]
    fn rpc_bodies_carry_the_manga_id_as_a_string() {
        assert_eq!(
            rpc_body("78226").expect("body"),
            r#"{"jsonrpc":"2.0","method":"get_all_episodes_by_manga_id","params":{"mangaId":"78226","withTags":1}}"#
        );
    }

    #[test]
    fn image_urls_percent_encode_the_target_and_keep_the_mask() {
        assert_eq!(
            image_page_url("https://image.cdn.mangabox.me/a/b.webp?1", 48),
            "https://www.mangabox.me/api/honshi/image?d=https%3A%2F%2Fimage.cdn.mangabox.me%2Fa%2Fb.webp%3F1#48"
        );
    }

    #[test]
    fn volume_labels_drop_the_float_suffix() {
        assert_eq!(volume_label(186.0), "186");
        assert_eq!(volume_label(1.5), "1.5");
        assert_eq!(volume_label(0.0), "0");
    }

    #[test]
    fn search_normalization_folds_width_and_case() {
        assert_eq!(normalize("ＬＯＶＥ"), "love");
        assert_eq!(normalize("Love"), "love");
    }
}
