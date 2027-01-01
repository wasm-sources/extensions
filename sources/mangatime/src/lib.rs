mod dto;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write;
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

use crate::dto::{ChaptersDto, MangaListDto, PagesDto, SeriesDto, decode};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangatime.org";
const SOURCE_ID: i64 = 215_553_151_312_092_548;
const SOURCE_NAME: &str = "MangaTime";
const LIMIT: i32 = 24;

pub struct MangaTime {
    info: SourceInfo,
    net: Net,
}

#[derive(Serialize)]
struct Envelope<T> {
    #[serde(rename = "0")]
    first: Payload<T>,
}

#[derive(Serialize)]
struct Payload<T> {
    json: T,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SearchInput<'a> {
    page: i32,
    limit: i32,
    sort_by: &'a str,
    sort_order: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    query: Option<&'a str>,
}

#[derive(Serialize)]
struct SeriesSlug<'a> {
    slug: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChaptersQuery<'a> {
    series_id: &'a str,
    limit: i32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PagesQuery<'a> {
    series_slug: &'a str,
    chapter_number: i32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ViewQuery<'a> {
    series_id: &'a str,
    chapter_id: &'a str,
}

impl MangaTime {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: SOURCE_ID,
            name: SOURCE_NAME.to_owned(),
            lang: lang.to_owned(),
            supports_latest: true,
            is_configurable: false,
            display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
            base_url: Some(BASE_URL.to_owned()),
            home_url: Some(BASE_URL.to_owned()),
        };
        Self { info, net }
    }

    fn to_image(url: &str) -> String {
        let encoded = url.replace(' ', "%20");
        if encoded.starts_with("http") {
            encoded
        } else {
            format!("{BASE_URL}{encoded}")
        }
    }

    fn envelope<I: Serialize>(input: &I) -> Result<String, SourceError> {
        serde_json::to_string(&Envelope {
            first: Payload { json: input },
        })
        .map_err(|error| SourceError::Other(format!("invalid trpc input: {error}")))
    }

    async fn trpc_query<I: Serialize, O: DeserializeOwned>(
        &self,
        endpoint: &str,
        input: &I,
    ) -> Result<O, SourceError> {
        let payload = Self::envelope(input)?;
        let url = format!(
            "{BASE_URL}/api/trpc/{endpoint}?batch=1&input={}",
            encode_query(&payload)
        );
        let response = self.net.send(Request::get(url)).await?.success()?;
        decode(&response.body)
    }

    async fn search_series(
        &self,
        page: i32,
        sort_by: &str,
        query: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let result: MangaListDto = self
            .trpc_query(
                "search.searchSeries",
                &SearchInput {
                    page,
                    limit: LIMIT,
                    sort_by,
                    sort_order: "desc",
                    query,
                },
            )
            .await?;
        let to_image = |url: &str| Self::to_image(url);
        Ok(MangasPage {
            mangas: result
                .results
                .iter()
                .map(|series| series.to_smanga(&to_image))
                .collect(),
            has_next_page: result.has_more,
        })
    }

    async fn track_view(&self, series_id: &str, chapter_id: &str) {
        let Ok(payload) = Self::envelope(&ViewQuery {
            series_id,
            chapter_id,
        }) else {
            return;
        };
        let Ok(body) = serde_json::to_string(&payload) else {
            return;
        };
        let request = Request::post(
            format!("{BASE_URL}/api/trpc/content.trackView"),
            body.into_bytes(),
        )
        .header("Content-Type", "application/json");
        let _response = self.net.send(request).await;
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

fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let character = char::from(byte);
        if character.is_ascii_alphanumeric() || matches!(character, '-' | '.' | '_' | '~') {
            out.push(character);
        } else {
            out.push('%');
            let _formatted = write!(out, "{byte:02X}");
        }
    }
    out
}

fn path_segments(url: &str) -> Vec<&str> {
    let without_fragment = url.split(['?', '#']).next().unwrap_or(url);
    let path = without_fragment
        .split_once("://")
        .map_or(without_fragment, |(_, rest)| {
            rest.split_once('/').map_or("", |(_, path)| path)
        });
    path.split('/')
        .filter(|segment| !segment.is_empty())
        .collect()
}

fn path_of(url: &str) -> String {
    let segments = path_segments(url);
    format!("/{}", segments.join("/"))
}

#[async_trait]
impl Source for MangaTime {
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_series(page, "popularity", None).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_series(page, "recent", None).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.search_series(page, "popularity", Some(query)).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(SourceError::Other(
                "getMangaUpdate called with nothing to fetch".to_owned(),
            ));
        }
        let manga_url = format!("{BASE_URL}{}", manga.url);
        let segments = path_segments(&manga_url);
        let slug = segments.get(1).copied().unwrap_or_default();
        let mut updated = if fetch_details {
            let series: SeriesDto = self
                .trpc_query("content.getSeriesBySlug", &SeriesSlug { slug })
                .await?;
            let to_image = |url: &str| Self::to_image(url);
            series.to_smanga(&to_image)
        } else {
            manga
        };
        updated.initialized = true;
        let chapters = if fetch_chapters {
            let series_id = manga_url.split_once('#').map(|(_, id)| id).ok_or_else(|| {
                SourceError::Other("java.lang.NullPointerException: null".to_owned())
            })?;
            let result: ChaptersDto = self
                .trpc_query(
                    "content.getChapters",
                    &ChaptersQuery {
                        series_id,
                        limit: -1,
                    },
                )
                .await?;
            let path = path_of(&manga_url);
            result
                .chapters
                .iter()
                .map(|chapter| chapter.to_schapter(&path))
                .collect()
        } else {
            chapters
        };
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = format!("{BASE_URL}{}", chapter.url);
        let segments = path_segments(&chapter_url);
        let slug = segments.get(1).copied().unwrap_or_default();
        let number = segments
            .get(3)
            .and_then(|number| number.parse::<i32>().ok())
            .ok_or_else(|| SourceError::Other("missing chapter number".to_owned()))?;
        let result: PagesDto = self
            .trpc_query(
                "content.getChapterPages",
                &PagesQuery {
                    series_slug: slug,
                    chapter_number: number,
                },
            )
            .await?;
        if !result.is_unlocked {
            return Err(SourceError::Other("Chapter is locked".to_owned()));
        }
        self.track_view(&result.series_id, &result.id).await;
        Ok(result
            .pages
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(Self::to_image(image)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_encoding_matches_the_recorded_urls() {
        let payload = MangaTime::envelope(&SearchInput {
            page: 1,
            limit: 24,
            sort_by: "popularity",
            sort_order: "desc",
            query: None,
        })
        .unwrap();
        assert_eq!(
            encode_query(&payload),
            "%7B%220%22%3A%7B%22json%22%3A%7B%22page%22%3A1%2C%22limit%22%3A24%2C%22sortBy%22%3A%22popularity%22%2C%22sortOrder%22%3A%22desc%22%7D%7D%7D"
        );
    }

    #[test]
    fn search_inputs_append_the_query_last() {
        let payload = MangaTime::envelope(&SearchInput {
            page: 2,
            limit: 24,
            sort_by: "popularity",
            sort_order: "desc",
            query: Some("love"),
        })
        .unwrap();
        assert_eq!(
            payload,
            r#"{"0":{"json":{"page":2,"limit":24,"sortBy":"popularity","sortOrder":"desc","query":"love"}}}"#
        );
    }

    #[test]
    fn paths_and_fragments_split_like_okhttp() {
        assert_eq!(
            path_segments("https://mangatime.org/manga/blue-lock#697d"),
            ["manga", "blue-lock"]
        );
        assert_eq!(
            path_of("https://mangatime.org/manga/blue-lock#697d"),
            "/manga/blue-lock"
        );
        assert_eq!(
            *path_segments("https://mangatime.org/manga/blue-lock/chapter/370")
                .get(3)
                .unwrap(),
            "370"
        );
    }

    #[test]
    fn images_are_absolute_and_space_encoded() {
        assert_eq!(
            MangaTime::to_image("/uploads/a b.webp"),
            "https://mangatime.org/uploads/a%20b.webp"
        );
        assert_eq!(
            MangaTime::to_image("https://cdn.example/a.webp"),
            "https://cdn.example/a.webp"
        );
    }
}
