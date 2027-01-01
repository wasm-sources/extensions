mod date;
mod dto;
mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    BookList, GraphQlRequest, GraphQlResponse, Pool, SeriesData, SeriesDetails, SeriesVariables,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 3_055_331_830_444_123_651;
const BASE_URL: &str = "https://sankaku.app";
const API_URL: &str = "https://sankakuapi.com";
const PAGE_SIZE: i32 = 40;
const LOGIN_MESSAGE: &str = "Log in via WebView to read this book";
const BLACKLIST_MESSAGE: &str = "Every book in this series is hidden by your Sankaku blacklist";

const SORTS: &[(&str, &str); 7] = &[
    ("Popularity", "order:popularity"),
    ("Date", "order:date"),
    ("Quality", "order:quality"),
    ("Favorites", "order:favorites"),
    ("Recently favorited", "order:recently_favorited"),
    ("Recently voted", "order:recently_voted"),
    ("Random", "order:random"),
];

const RATINGS: &[(&str, Option<&str>); 4] = &[
    ("All", None),
    ("G", Some("rating:s")),
    ("R15+", Some("rating:q")),
    ("R18+", Some("rating:e")),
];

const LANGUAGES: &[(&str, Option<&str>); 12] = &[
    ("All", None),
    ("English", Some("english_language")),
    ("Japanese", Some("japanese_language")),
    ("Chinese", Some("chinese_language")),
    ("Korean", Some("korean_language")),
    ("Spanish", Some("spanish_language")),
    ("Portuguese", Some("portuguese_language")),
    ("French", Some("french_language")),
    ("German", Some("german_language")),
    ("Italian", Some("italian_language")),
    ("Dutch", Some("dutch_language")),
    ("Thai", Some("thai_language")),
];

const SERIES_QUERY: &str = r"
query Series($seriesId: StringOrInt!) {
  seriesV2(id: $seriesId) {
    name
    nameJa
    descriptionEn
    description
    isCompleted
    poolCount
    coverPool { coverPost { previewUrl } }
    tags { name nameEn tagType }
    pools {
      id
      name
      nameEn
      status
      isBlacklisted
      createdAt
      sequenceV2(seriesId: $seriesId)
      tags { name nameEn tagType }
    }
  }
}
";

pub struct SankakuComplex {
    info: SourceInfo,
    net: Net,
}

impl SankakuComplex {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Sankaku Complex".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Sankaku Complex ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn api_request(request: Request) -> Request {
        request
            .header("Accept", "application/vnd.sankaku.api+json;v=2")
            .header("Api-Version", "2")
            .header("Enable-New-Tag-Type", "true")
            .header("Platform", "web-app")
            .header("Referer", format!("{BASE_URL}/"))
    }

    async fn list(&self, page: i32, tags: &str, query: &str) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/poolseriesv2"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs
                .append_pair("lang", "en")
                .append_pair("filledPools", "true")
                .append_pair("offset", "0")
                .append_pair("limit", &PAGE_SIZE.to_string())
                .append_pair("tags", tags)
                .append_pair("page", &page.to_string())
                .append_pair("includes[]", "pools")
                .append_pair("exceptStatuses[]", "deleted");
            if !query.trim().is_empty() {
                pairs.append_pair("name", &replace_whitespace(query.trim()));
            }
        }
        let response = self
            .net
            .send(Self::api_request(Request::get(url.as_str())))
            .await?
            .success()?;
        let data: BookList = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mut entries: Vec<SManga> = data
            .series
            .data
            .iter()
            .map(dto::Series::to_smanga)
            .collect();
        entries.extend(data.pools.data.iter().filter_map(dto::Pool::to_smanga));
        let has_next_page = !entries.is_empty();
        Ok(MangasPage {
            mangas: entries,
            has_next_page,
        })
    }

    async fn fetch_pool(&self, id: &str) -> Result<Pool, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/pools/{id}"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("lang", "en")
            .append_pair("exceptStatuses[]", "deleted");
        let response = self
            .net
            .send(Self::api_request(Request::get(url.as_str())))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_series(&self, id: &str) -> Result<SeriesDetails, SourceError> {
        let body = GraphQlRequest {
            operation_name: "Series",
            query: SERIES_QUERY,
            variables: SeriesVariables { series_id: id },
        };
        let body =
            serde_json::to_vec(&body).map_err(|error| SourceError::Other(error.to_string()))?;
        let request = Self::api_request(Request::post(format!("{API_URL}/graphql"), body))
            .header("Content-Type", "application/json");
        let response = self.net.send(request).await?.success()?;
        let envelope: GraphQlResponse<SeriesData> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        if let Some(errors) = envelope.errors.as_ref().filter(|errors| !errors.is_empty()) {
            return Err(SourceError::Other(
                errors
                    .iter()
                    .map(|error| error.message.clone())
                    .collect::<Vec<_>>()
                    .join("\n"),
            ));
        }
        envelope
            .data
            .and_then(|data| data.series)
            .ok_or_else(|| SourceError::Other("GraphQL response has no series".to_owned()))
    }

    fn access_token() -> Option<String> {
        None
    }
}

fn replace_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_whitespace = false;
    for ch in text.chars() {
        if ch.is_ascii_whitespace() {
            if !in_whitespace {
                out.push('_');
                in_whitespace = true;
            }
        } else {
            out.push(ch);
            in_whitespace = false;
        }
    }
    out
}

#[async_trait]
impl Source for SankakuComplex {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sort by".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Rating".to_owned(),
                values: RATINGS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Language".to_owned(),
                values: LANGUAGES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Text {
                name: "Tags".to_owned(),
                default: String::new(),
            },
        ])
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
        self.list(page, SORTS[0].1, "").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, SORTS[1].1, "").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut sort = 0;
        let mut rating = 0;
        let mut language = 0;
        let mut tags = String::new();
        for change in filters {
            match change.position {
                0 => {
                    if let Some(index) = change
                        .select_state
                        .and_then(|index| usize::try_from(index).ok())
                    {
                        sort = index;
                    }
                }
                1 => {
                    if let Some(index) = change
                        .select_state
                        .and_then(|index| usize::try_from(index).ok())
                    {
                        rating = index;
                    }
                }
                2 => {
                    if let Some(index) = change
                        .select_state
                        .and_then(|index| usize::try_from(index).ok())
                    {
                        language = index;
                    }
                }
                3 => {
                    if let Some(text) = &change.text_state {
                        tags.clone_from(text);
                    }
                }
                _ => {}
            }
        }
        let sort_tag = SORTS.get(sort).map_or(SORTS[0].1, |(_, tag)| *tag);
        let rating_tag = RATINGS.get(rating).map_or(RATINGS[0].1, |(_, tag)| *tag);
        let language_tag = LANGUAGES
            .get(language)
            .map_or(LANGUAGES[0].1, |(_, tag)| *tag);
        let tags = [Some(sort_tag), rating_tag, language_tag, Some(tags.trim())]
            .into_iter()
            .flatten()
            .filter(|tag| !tag.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        self.list(page, &tags, query).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = manga.url.rsplit('/').next().unwrap_or_default();
        if manga.url.starts_with("/series/") {
            let logged_in = Self::access_token().is_some();
            let series = self.fetch_series(id).await?;
            if series.books().is_empty() && series.pool_count > 0 {
                let message = if logged_in {
                    BLACKLIST_MESSAGE
                } else {
                    LOGIN_MESSAGE
                };
                return Err(SourceError::Other(message.to_owned()));
            }
            let mut updated = series.to_details(&manga, logged_in);
            updated.initialized = true;
            return Ok(MangaUpdate {
                manga: updated,
                chapters: series.to_s_chapter_list(),
                related: None,
            });
        }
        let pool = self.fetch_pool(id).await?;
        let mut updated = pool.to_details(&manga)?;
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters: vec![pool.to_s_chapter()],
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
        let id = chapter.url.rsplit('/').next().unwrap_or_default();
        let pool = self.fetch_pool(id).await?;
        let gated = pool.redirect_to_signup
            || usize::try_from(pool.post_count).is_ok_and(|count| pool.posts.len() < count)
            || pool.posts.iter().any(|post| post.redirect_to_signup);
        if gated && Self::access_token().is_none() {
            return Err(SourceError::Other(LOGIN_MESSAGE.to_owned()));
        }
        let mut posts: Vec<&dto::Post> = pool
            .posts
            .iter()
            .filter(|post| post.file_url.is_some())
            .collect();
        posts.sort_by_key(|post| post.sequence);
        Ok(posts
            .iter()
            .enumerate()
            .map(|(index, post)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: post.file_url.clone(),
                music_key: None,
            })
            .collect())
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
    use super::replace_whitespace;

    #[test]
    fn collapses_whitespace_runs_to_underscores() {
        assert_eq!(replace_whitespace("a  b\tc"), "a_b_c");
        assert_eq!(replace_whitespace("love"), "love");
    }
}
