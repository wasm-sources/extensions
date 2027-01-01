mod dates;
mod dto;
mod filters;
mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{Chapter, ChapterList, ChapterResult, ComicDetails, ComicList, Response};
use crate::filters::FilterState;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const API_URL: &str = "https://api.manga2026.xyz/api/v3";
const BASE_URL: &str = "https://m.2024manga.com";
const NAME: &str = "熱辣漫畫";
const SOURCE_ID: i64 = 5_741_863_568_975_065_801;
const PAGE_SIZE: i32 = 30;
const CHAPTER_PAGE_SIZE: i32 = 500;
const DOMAINS: &[&str] = &["2024manga.com", "manga2026.xyz"];

pub struct Relamanhua {
    info: SourceInfo,
    net: Net,
}

impl Relamanhua {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn api<T: DeserializeOwned>(
        &self,
        path: &str,
        parameters: &[(&str, Option<String>)],
    ) -> Result<T, SourceError> {
        let mut url = format!("{API_URL}/{path}");
        let mut separator = '?';
        for (name, value) in parameters {
            let Some(value) = value else {
                continue;
            };
            url.push(separator);
            separator = '&';
            url.push_str(name);
            url.push('=');
            url.push_str(&encode_query_value(value));
        }
        let response = self.net.send(Request::get(url)).await?.success()?;
        let wrapper: Response<T> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        if wrapper.code != 200 {
            return Err(SourceError::Other(wrapper.message));
        }
        Ok(wrapper.results)
    }

    async fn get_comic(&self, path_word: &str) -> Result<ComicDetails, SourceError> {
        self.api(
            &format!("comic2/{path_word}"),
            &[("platform", Some("1".to_owned()))],
        )
        .await
    }

    async fn get_comics(
        &self,
        page: i32,
        ordering: &str,
        theme: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let list: ComicList = self
            .api(
                "comics",
                &[
                    ("free_type", Some("1".to_owned())),
                    ("ordering", Some(ordering.to_owned())),
                    ("theme", theme.map(ToOwned::to_owned)),
                    ("limit", Some(PAGE_SIZE.to_string())),
                    ("offset", Some(((page - 1) * PAGE_SIZE).to_string())),
                ],
            )
            .await?;
        let (mangas, has_next_page) = list.to_mangas_page();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn get_chapters(
        &self,
        path_word: &str,
        group: &crate::dto::Group,
    ) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters: Vec<Chapter> = Vec::new();
        loop {
            let page: ChapterList = self
                .api(
                    &format!(
                        "comic/{path_word}/group/{}/chapters",
                        encode_path_segment(&group.path_word)
                    ),
                    &[
                        ("limit", Some(CHAPTER_PAGE_SIZE.to_string())),
                        ("offset", Some(chapters.len().to_string())),
                    ],
                )
                .await?;
            let total = page.total;
            let empty = page.list.is_empty();
            chapters.extend(page.list);
            if i64::try_from(chapters.len()).unwrap_or(i64::MAX) >= total || empty {
                break;
            }
        }
        Ok(chapters
            .iter()
            .rev()
            .map(|chapter| chapter.to_schapter(group))
            .collect())
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let host = url
            .host_str()
            .unwrap_or_default()
            .trim_start_matches("www.")
            .trim_start_matches("m.");
        if !DOMAINS.contains(&host) {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        let path_word = match segments.first() {
            Some(&"comic") => segments.get(1),
            Some(&"v2h5") => match segments.get(1) {
                Some(&"details") => segments.get(3),
                Some(&"comicContent") => segments.get(2),
                _ => None,
            },
            _ => None,
        };
        let Some(path_word) = path_word.filter(|path_word| !path_word.is_empty()) else {
            return Ok(None);
        };
        let details = self.get_comic(path_word).await?;
        let mut manga = details.comic.to_smanga_details();
        manga.initialized = true;
        Ok(Some(manga))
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

fn encode_query_value(value: &str) -> String {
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

fn encode_path_segment(value: &str) -> String {
    value
        .split('/')
        .map(encode_query_value)
        .collect::<Vec<_>>()
        .join("/")
}

#[async_trait]
impl Source for Relamanhua {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filter_list())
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
        self.get_comics(page, "-popular", None).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_comics(page, "-datetime_updated", None).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query) {
            let manga = self.manga_by_url(&url).await?;
            return Ok(MangasPage {
                mangas: manga.into_iter().collect(),
                has_next_page: false,
            });
        }
        let state = FilterState::from_changes(changes);
        if query.trim().is_empty() {
            return self
                .get_comics(page, &state.ordering(), state.theme())
                .await;
        }
        let list: ComicList = self
            .api(
                "search/comic",
                &[
                    ("platform", Some("1".to_owned())),
                    ("q", Some(query.trim().to_owned())),
                    ("q_type", Some(String::new())),
                    ("limit", Some(PAGE_SIZE.to_string())),
                    ("offset", Some(((page - 1) * PAGE_SIZE).to_string())),
                ],
            )
            .await?;
        let (mangas, has_next_page) = list.to_mangas_page();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = self.get_comic(&manga.url).await?;
        let mut list = Vec::new();
        if fetch_chapters {
            for (_, group) in details.groups.iter() {
                list.extend(self.get_chapters(&manga.url, group).await?);
            }
        } else {
            list = chapters;
        }
        let mut updated = details.comic.to_smanga_details();
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters: list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}/v2h5/details/comic/{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/v2h5/comicContent/{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let mut parts = chapter.url.split('/');
        let path_word = parts.next().unwrap_or_default();
        let uuid = parts.next().unwrap_or_default();
        let result: ChapterResult = self
            .api(
                &format!("comic/{path_word}/chapter/{uuid}"),
                &[("platform", Some("1".to_owned()))],
            )
            .await?;
        if result.is_lock {
            return Ok(Vec::new());
        }
        Ok(result
            .chapter
            .contents
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.url.clone()),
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
        let url = self.image_url(page).await?;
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
    fn api_urls_keep_the_parameter_order_and_skip_missing_values() {
        let mut url = format!("{API_URL}/comics");
        let mut separator = '?';
        for (name, value) in [
            ("free_type", Some("1")),
            ("ordering", Some("-popular")),
            ("theme", None),
            ("limit", Some("30")),
            ("offset", Some("0")),
        ] {
            let Some(value) = value else { continue };
            url.push(separator);
            separator = '&';
            url.push_str(name);
            url.push('=');
            url.push_str(value);
        }
        assert_eq!(
            url,
            "https://api.manga2026.xyz/api/v3/comics?free_type=1&ordering=-popular&limit=30&offset=0"
        );
    }

    #[test]
    fn chapter_urls_use_the_mobile_pages() {
        let chapter = SChapter {
            url: "modujingbingdenuli/dff1be17".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            format!("{BASE_URL}/v2h5/comicContent/{}", chapter.url),
            "https://m.2024manga.com/v2h5/comicContent/modujingbingdenuli/dff1be17"
        );
    }
}
