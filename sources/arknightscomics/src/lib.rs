use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://arknights.global";
const SOURCE_ID: i64 = 5_973_713_386_239_249_589;
const URI_EXTRA: &str = "_-!.~'()*";
const QUERY_EXTRA: &str = "-._~";
const NO_ELEMENT: &str =
    "java.util.NoSuchElementException: Collection contains no element matching the predicate.";

pub struct ArknightsComics {
    info: SourceInfo,
    net: Net,
}

impl ArknightsComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Arknights Comics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Arknights Comics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn fetch_comics(&self) -> Result<Vec<Comic>, SourceError> {
        let response = self
            .net
            .send(
                Request::get(format!("{BASE_URL}/api/resource/comic/list"))
                    .header("X-Requested-With", "XMLHttpRequest"),
            )
            .await?
            .success()?;
        let body: ApiResponse<Comic> = parse_json(&response.text())?;
        Ok(body.data.rows)
    }

    async fn fetch_chapters(
        &self,
        name: &str,
        chapter: Option<&str>,
    ) -> Result<Vec<ComicChapter>, SourceError> {
        let mut url = format!(
            "{BASE_URL}/api/resource/comic/details?name={}&index=1&size=9999",
            encode(name, QUERY_EXTRA)
        );
        if let Some(chapter) = chapter {
            url.push_str("&chapter=");
            url.push_str(&encode(chapter, QUERY_EXTRA));
        }
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        let body: ApiResponse<ComicChapter> = parse_json(&response.text())?;
        Ok(body.data.rows)
    }

    async fn fetch_bytes(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[derive(Deserialize)]
struct ApiResponse<T> {
    data: Rows<T>,
}

#[derive(Deserialize)]
struct Rows<T> {
    rows: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Comic {
    name: String,
    small_image: Value,
    #[serde(default, rename = "comicDescribe")]
    describe: Option<String>,
}

impl Comic {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/comic?name={}", encode(&self.name, URI_EXTRA)),
            title: Some(self.name.clone()),
            thumbnail_url: thumbnail(&self.small_image),
            description: self.describe.as_deref().map(fragment_text),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ComicChapter {
    name: String,
    chapter: i32,
    details_name: String,
    publish_time: i64,
    #[serde(default)]
    details_content: Vec<String>,
}

impl ComicChapter {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "SChapter.chapter_number is f32 (ADR-010)"
    )]
    fn to_schapter(&self) -> SChapter {
        SChapter {
            url: format!(
                "/comic-detail?name={}&chapter={}",
                encode(&self.name, URI_EXTRA),
                self.chapter
            ),
            name: self.details_name.clone(),
            chapter_number: self.chapter as f32,
            date_upload: self.publish_time,
            ..SChapter::default()
        }
    }
}

fn parse_json<T: serde::de::DeserializeOwned>(body: &str) -> Result<T, SourceError> {
    serde_json::from_str(body).map_err(|error| SourceError::Other(error.to_string()))
}

fn encode(value: &str, extra: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let character = char::from(byte);
        if character.is_ascii_alphanumeric() || extra.contains(character) {
            out.push(character);
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn thumbnail(value: &Value) -> Option<String> {
    let value = match value {
        Value::Array(items) => items.first()?,
        other @ (Value::Null
        | Value::Bool(_)
        | Value::Number(_)
        | Value::String(_)
        | Value::Object(_)) => other,
    };
    value.as_str().map(str::to_owned)
}

fn fragment_text(html: &str) -> String {
    let document = Html::parse_fragment(html);
    document
        .root_element()
        .text()
        .collect::<String>()
        .trim()
        .to_owned()
}

fn comic_name(url: &str) -> Result<String, SourceError> {
    Url::parse(&format!("{BASE_URL}{url}"))
        .map_err(|error| SourceError::Other(error.to_string()))?
        .query_pairs()
        .find(|(key, _)| key == "name")
        .map(|(_, value)| value.into_owned())
        .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))
}

#[async_trait]
impl Source for ArknightsComics {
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mangas = self
            .fetch_comics()
            .await?
            .iter()
            .map(Comic::to_smanga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let needle = query.to_lowercase();
        let mangas = self
            .fetch_comics()
            .await?
            .iter()
            .filter(|comic| comic.name.to_lowercase().contains(&needle))
            .map(Comic::to_smanga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let name = comic_name(&manga.url)?;
        let details = if fetch_details {
            Some(
                self.fetch_comics()
                    .await?
                    .into_iter()
                    .find(|comic| comic.name == name)
                    .ok_or_else(|| SourceError::Other(NO_ELEMENT.to_owned()))?
                    .to_smanga(),
            )
        } else {
            None
        };
        let chapter_list = if fetch_chapters {
            let mut list: Vec<SChapter> = self
                .fetch_chapters(&name, None)
                .await?
                .iter()
                .map(ComicChapter::to_schapter)
                .collect();
            list.sort_by(|left, right| right.chapter_number.total_cmp(&left.chapter_number));
            Some(list)
        } else {
            None
        };
        let mut updated = details.unwrap_or(manga);
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters: chapter_list.unwrap_or(chapters),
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
        let chapter_url = Url::parse(&format!("{BASE_URL}{}", chapter.url))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let number = chapter_url
            .query_pairs()
            .find(|(key, _)| key == "chapter")
            .map(|(_, value)| value.into_owned());
        let name = comic_name(&chapter.url)?;
        let chapters = self.fetch_chapters(&name, number.as_deref()).await?;
        Ok(chapters
            .iter()
            .flat_map(|chapter| chapter.details_content.iter())
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url.clone()),
                music_key: None,
            })
            .collect())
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
        let fetched = self.fetch_bytes(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_bytes(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_encoding_matches_android_uri_encode() {
        assert_eq!(
            encode("Wandering Records: Generalissimo, Forward!", URI_EXTRA),
            "Wandering%20Records%3A%20Generalissimo%2C%20Forward!"
        );
        assert_eq!(
            encode("Sui's Daily Slices: Time for Reunion", URI_EXTRA),
            "Sui's%20Daily%20Slices%3A%20Time%20for%20Reunion"
        );
    }

    #[test]
    fn query_encoding_matches_okhttp() {
        assert_eq!(
            encode("Wandering Records: Generalissimo, Forward!", QUERY_EXTRA),
            "Wandering%20Records%3A%20Generalissimo%2C%20Forward%21"
        );
    }

    #[test]
    fn thumbnails_accept_a_string_or_a_list() {
        assert_eq!(
            thumbnail(&Value::from("https://a/1.png")),
            Some("https://a/1.png".to_owned())
        );
        assert_eq!(
            thumbnail(&serde_json::json!(["https://a/2.png"])),
            Some("https://a/2.png".to_owned())
        );
        assert_eq!(thumbnail(&serde_json::json!([])), None);
        assert_eq!(thumbnail(&Value::Null), None);
    }

    #[test]
    fn comic_names_come_from_the_query() {
        assert_eq!(
            comic_name("/comic?name=Let's%20Eat%20Together!"),
            Ok("Let's Eat Together!".to_owned())
        );
        assert!(comic_name("/zzzz-missing").is_err());
    }

    #[test]
    fn descriptions_lose_their_markup() {
        assert_eq!(fragment_text(" Who says a kid? "), "Who says a kid?");
        assert_eq!(fragment_text("<p>Es &amp; alt</p>"), "Es & alt");
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
