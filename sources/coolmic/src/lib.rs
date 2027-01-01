#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod dto;
mod filters;
mod image;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Selector;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{DetailsResponse, KeyResponse, PageResponse, SeriesResponse, ViewerResponse};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://coolmic.me";
const CDN_URL: &str = "https://en-img.coolmic.me";
const API_URL: &str = "https://coolmic.me/api/v1";
const SOURCE_ID: i64 = 5_279_120_461_134_453_793;
const SEARCH_SIZE: i32 = 20;
const HIDE_LOCKED_PREF_KEY: &str = "hide_locked";

pub struct Coolmic {
    info: SourceInfo,
    net: Net,
    hide_locked: Mutex<bool>,
    csrf_token: Mutex<Option<String>>,
}

impl Coolmic {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Coolmic".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Coolmic ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            hide_locked: Mutex::new(false),
            csrf_token: Mutex::new(None),
        }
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

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn search_page(&self, page: i32, url: String) -> Result<MangasPage, SourceError> {
        let result: SeriesResponse = self.get_json(url).await?;
        let total = result.total;
        let mangas = result
            .results
            .into_iter()
            .map(|item| {
                let id = format!("{:09}", item.title_id);
                let first = id.get(..3).unwrap_or_default();
                let second = id.get(..6).unwrap_or_default();
                SManga {
                    url: item.title_id.to_string(),
                    title: Some(item.title_name),
                    thumbnail_url: Some(format!(
                        "{CDN_URL}/titles/{first}/{second}/{id}/{id}_large_vertical.jpg"
                    )),
                    ..SManga::default()
                }
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: i64::from(page) * i64::from(SEARCH_SIZE) < total,
        })
    }

    async fn episode_images(&self, id: &str) -> Result<Vec<Url>, SourceError> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(SourceError::NotFound);
        }
        let request = Request::get(format!("{API_URL}/viewer/comic/episodes/{id}"))
            .header("X-Requested-With", "XMLHttpRequest")
            .header("Referer", format!("{BASE_URL}/episodes/{id}"));
        let response = self.net.send(request).await?.success()?;
        let result: ViewerResponse = serde_json::from_slice(&response.body)
            .map_err(|e| SourceError::Other(e.to_string()))?;
        let images = result.image_data.ok_or_else(|| {
            SourceError::Other("Log in via WebView and purchase this chapter to read.".into())
        })?;
        images
            .into_iter()
            .map(|img| Url::parse(&img.path).map_err(|e| SourceError::Other(e.to_string())))
            .collect()
    }

    async fn csrf_token(&self, refresh: bool) -> Result<String, SourceError> {
        if refresh && let Ok(mut guard) = self.csrf_token.lock() {
            *guard = None;
        }
        if let Ok(guard) = self.csrf_token.lock()
            && let Some(token) = guard.as_ref()
        {
            return Ok(token.clone());
        }
        let response = self.net.send(Request::get(BASE_URL)).await?.success()?;
        let token = extract_csrf(&response.text())?;
        if let Ok(mut guard) = self.csrf_token.lock() {
            *guard = Some(token.clone());
        }
        Ok(token)
    }

    async fn request_key(
        &self,
        encrypted_key: &str,
        file_name: &str,
        token: &str,
    ) -> Result<ext_common::Response, SourceError> {
        let body = key_request_body(encrypted_key, file_name)?;
        let request = Request::post(format!("{API_URL}/decryption_keys"), body.into_bytes())
            .header("Content-Type", "application/json")
            .header("X-CSRF-TOKEN", token)
            .header("X-Requested-With", "XMLHttpRequest");
        self.net.send(request).await
    }

    async fn fetch_key(&self, encrypted_key: &str, file_name: &str) -> Result<String, SourceError> {
        let mut response = self
            .request_key(encrypted_key, file_name, &self.csrf_token(false).await?)
            .await?;
        if !(200..300).contains(&response.code) {
            response = self
                .request_key(encrypted_key, file_name, &self.csrf_token(true).await?)
                .await?;
        }
        let key: KeyResponse = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(key.decrypted_key)
    }
}

fn extract_csrf(html: &str) -> Result<String, SourceError> {
    let doc = scraper::Html::parse_document(html);
    let selector = Selector::parse("meta[name=csrf-token]")
        .map_err(|error| SourceError::Other(error.to_string()))?;
    doc.select(&selector)
        .next()
        .and_then(|meta| meta.attr("content"))
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other("missing csrf token".to_owned()))
}

fn key_request_body(encrypted_key: &str, file_name: &str) -> Result<String, SourceError> {
    #[derive(serde::Serialize)]
    struct KeyRequestBody<'a> {
        encrypted_key: &'a str,
        file_name: &'a str,
    }
    serde_json::to_string(&KeyRequestBody {
        encrypted_key,
        file_name,
    })
    .map_err(|error| SourceError::Other(error.to_string()))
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

fn search_url(page: i32, keyword: &str, sort: &str, status: &str) -> String {
    let mut params = vec![
        ("keyword", keyword.to_owned()),
        ("page", page.to_string()),
        ("per", SEARCH_SIZE.to_string()),
        ("search_field", "all".to_owned()),
        ("sort", sort.to_owned()),
    ];
    if !status.is_empty()
        && let Some((name, number)) = status.split_once(':')
    {
        params.push(("status_filters[0][field]", name.to_owned()));
        params.push(("status_filters[0][value]", number.to_owned()));
    }
    let query: Vec<String> = params
        .into_iter()
        .map(|(key, value)| format!("{}={}", encode_query(key), encode_query(&value)))
        .collect();
    format!("{API_URL}/search_titles?{}", query.join("&"))
}

fn parse_page_objects(html: &str) -> Result<DetailsResponse, SourceError> {
    let doc = scraper::Html::parse_document(html);
    let selector =
        Selector::parse("title-page").map_err(|error| SourceError::Other(error.to_string()))?;
    let objects = doc
        .select(&selector)
        .next()
        .and_then(|element| element.attr(":page-objects"))
        .ok_or_else(|| SourceError::Other("missing title-page objects".to_owned()))?;
    serde_json::from_str(objects).map_err(|error| SourceError::Other(error.to_string()))
}

fn chapter_from_episode(episode: &dto::Episode) -> SChapter {
    let lock = if episode.is_locked() {
        "\u{1f512} "
    } else {
        ""
    };
    SChapter {
        url: episode.id.to_string(),
        name: format!("{lock}Chapter {}", episode.number),
        date_upload: date::parse_start_of_day(episode.start_at.as_deref()),
        number: episode
            .number
            .parse::<f64>()
            .ok()
            .map(ext_common::metadata::chapter_number_string),
        content_access: if episode.is_locked() {
            ext_common::api::ContentAccess::Locked
        } else {
            ext_common::api::ContentAccess::Open
        },
        chapter_number: episode
            .display_order
            .and_then(|order| i16::try_from(order).ok())
            .map_or(-1.0, f32::from),
        ..SChapter::default()
    }
}

fn manga_from_title(title: &dto::Title) -> SManga {
    let mut description = ext_common::markdown::MarkdownDescription::default();
    if let Some(summary) = &title.summary {
        description.description_text(summary);
    }
    description.field("Publisher", title.agency.as_deref());
    let mature = title.is_mature == Some(true);
    description.field("Rating", mature.then_some("18+"));
    let genres = title.genres();
    SManga {
        title: Some(title.name.clone()),
        artist: title.artists.as_ref().map(|artists| {
            artists
                .iter()
                .map(|artist| artist.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        }),
        description: description.build(),
        extra_info: [
            ("Publisher", title.agency.clone()),
            ("Rating", mature.then(|| "18+".to_owned())),
        ]
        .into_iter()
        .filter_map(|(label, value)| {
            Some(ext_common::api::ExtraInfo {
                label: label.into(),
                value: value.filter(|v| !v.trim().is_empty())?,
            })
        })
        .collect(),
        content_rating: mature.then_some(ext_common::api::ContentRating::Adults),
        genre: Some(genres.join(", ")),
        genres,
        status: if title.is_completed == Some(true) {
            2
        } else {
            1
        },
        thumbnail_url: title
            .vertical_thumbnail_url
            .as_ref()
            .map(|url| url.replace("_vertical.jpg", "_large_vertical.jpg")),
        initialized: true,
        ..SManga::default()
    }
}

#[async_trait]
impl Source for Coolmic {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filter_list())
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_page(page, search_url(page, "", filters::SORTS[3].1, ""))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_page(page, search_url(page, "", filters::SORTS[1].1, ""))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.search_page(
            page,
            search_url(
                page,
                query,
                filters::sort_value(filters),
                filters::status_value(filters),
            ),
        )
        .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/titles/{}", manga.url)))
            .await?
            .success()?;
        let details = parse_page_objects(&response.text())?;
        let hide_locked = self.hides_locked();
        let mut chapters: Vec<SChapter> = details
            .episodes
            .iter()
            .filter(|episode| !hide_locked || !episode.is_locked())
            .map(chapter_from_episode)
            .collect();
        chapters.reverse();
        let mut updated = manga_from_title(&details.title);
        updated.url.clone_from(&manga.url);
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/titles/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/episodes/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.episode_images(&chapter.url)
            .await?
            .into_iter()
            .enumerate()
            .map(|(index, mut url)| {
                url.set_fragment(Some(&chapter.url));
                Ok(Page {
                    index: i32::try_from(index)
                        .map_err(|_error| SourceError::Other("Too many pages".into()))?,
                    url: String::new(),
                    image_url: Some(url.into()),
                    music_key: None,
                })
            })
            .collect()
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        if let Some(url) = &page.image_url
            && !url.is_empty()
        {
            return Ok(url.clone());
        }
        let response = self
            .net
            .send(Request::get(page.url.clone()).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        let url = response.url.clone();
        let parsed: PageResponse = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let key = self
            .fetch_key(&parsed.kms_encrypted_data_key, &parsed.file_name)
            .await?;
        Ok(format!("{url}#key={key}"))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let mut url = Url::parse(&self.image_url(page).await?)
            .map_err(|e| SourceError::Other(e.to_string()))?;
        let fragment = url.fragment().map(str::to_owned);
        url.set_fragment(None);
        let mut response = self.net.send(Request::get(url.as_str())).await?;
        if response.code == 403
            && let Some(id) = fragment
                .as_deref()
                .filter(|v| v.bytes().all(|b| b.is_ascii_digit()))
        {
            let fresh = self
                .episode_images(id)
                .await?
                .into_iter()
                .find(|image| image.path() == url.path())
                .ok_or(SourceError::NotFound)?;
            response = self.net.send(Request::get(fresh.as_str())).await?;
        }
        let response = response.success()?;
        let key = fragment.as_deref().and_then(|v| v.strip_prefix("key="));
        let fetched = match key {
            Some(key) => {
                let parsed: PageResponse = serde_json::from_str(&response.text())
                    .map_err(|error| SourceError::Other(error.to_string()))?;
                Fetched {
                    content_type: "image/jpeg".to_owned(),
                    body: image::decrypt_page(
                        key,
                        &parsed.salt,
                        &parsed.iv,
                        parsed.iterations,
                        &parsed.encrypted_image,
                    )?,
                }
            }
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
    fn search_urls_keep_the_original_parameter_order() {
        assert_eq!(
            search_url(1, "love", "relevance", ""),
            "https://coolmic.me/api/v1/search_titles?keyword=love&page=1&per=20&search_field=all&sort=relevance"
        );
        assert_eq!(
            search_url(2, "", "like_vote", ""),
            "https://coolmic.me/api/v1/search_titles?keyword=&page=2&per=20&search_field=all&sort=like_vote"
        );
    }

    #[test]
    fn status_filters_are_split_into_field_and_value() {
        let url = search_url(1, "", "relevance", "is_mature:1");
        assert!(url.contains("&status_filters%5B0%5D%5Bfield%5D=is_mature"));
        assert!(url.contains("&status_filters%5B0%5D%5Bvalue%5D=1"));
    }

    #[test]
    fn key_requests_serialize_both_fields_in_order() {
        assert_eq!(
            key_request_body("abc", "1.jpg").expect("body"),
            r#"{"encrypted_key":"abc","file_name":"1.jpg"}"#
        );
    }
}
