#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{Html, Node};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://sp.manga.nicovideo.jp";
const API_URL: &str = "https://api.nicomanga.jp/api/v1/app/manga";
const LOGIN_URL: &str = "https://account.nicovideo.jp/api/public/v2/user.json";
const SOURCE_ID: i64 = 1_452_408_892_924_080_686;
const NAME: &str = "Nicovideo Seiga";

static IMAGE_URL_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"https://drm\.cdn\.nicomanga\.jp/image/([a-f0-9]+)_\d+/\d+p(\.[a-z]+)?(\?\d+)?")
        .ok()
});

#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMany<T> {
    Many(Vec<T>),
    One(T),
}

impl<T> OneOrMany<T> {
    fn into_vec(self) -> Vec<T> {
        match self {
            Self::Many(items) => items,
            Self::One(item) => vec![item],
        }
    }
}

#[derive(Deserialize)]
struct ApiResponse<T> {
    data: Data<T>,
}

#[derive(Deserialize)]
struct Data<T> {
    result: OneOrMany<T>,
    extra: Option<Extra>,
}

#[derive(Deserialize)]
struct Extra {
    #[serde(rename = "has_next")]
    has_next: Option<bool>,
}

#[derive(Deserialize)]
struct PopularManga {
    id: i64,
    title: String,
    author: String,
    #[serde(rename = "thumbnail_url")]
    thumbnail_url: String,
}

impl PopularManga {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.title.clone()),
            author: Some(self.author.clone()),
            thumbnail_url: Some(self.thumbnail_url.clone()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct Manga {
    id: i64,
    meta: MangaMetadata,
}

#[derive(Deserialize)]
struct MangaMetadata {
    title: String,
    #[serde(rename = "display_author_name")]
    author: String,
    description: String,
    #[serde(rename = "serial_status")]
    serial_status: String,
    #[serde(rename = "square_image_url")]
    thumbnail_url: Option<String>,
}

impl Manga {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.meta.title.clone()),
            author: Some(self.meta.author.clone()),
            description: Some(whole_text(&self.meta.description)),
            thumbnail_url: self.meta.thumbnail_url.clone(),
            status: match self.meta.serial_status.as_str() {
                "serial" => 1,
                "concluded" => 2,
                _ => 0,
            },
            initialized: true,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct Frame {
    meta: FrameMetadata,
}

#[derive(Deserialize)]
struct FrameMetadata {
    #[serde(rename = "source_url")]
    source_url: String,
}

#[derive(Deserialize)]
struct Chapter {
    id: i64,
    meta: ChapterMetadata,
    #[serde(rename = "own_status")]
    ownership: Ownership,
}

#[derive(Deserialize)]
struct ChapterMetadata {
    title: String,
    number: i32,
    #[serde(rename = "created_at")]
    created_at: i64,
}

#[derive(Deserialize)]
struct Ownership {
    #[serde(rename = "sell_status")]
    sell_status: String,
}

impl Chapter {
    fn to_schapter(&self) -> SChapter {
        let prefix = match self.ownership.sell_status.as_str() {
            "selling" => "\u{1F4B4} ",
            "pre_selling" => "\u{23F3}\u{1F4B4} ",
            _ => "",
        };
        SChapter {
            url: self.id.to_string(),
            name: format!("{prefix}{}", self.meta.title),
            date_upload: self.meta.created_at * 1000,
            chapter_number: chapter_number_f32(self.meta.number),
            ..SChapter::default()
        }
    }
}

fn chapter_number_f32(number: i32) -> f32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "SChapter.chapter_number is f32 (ADR-010)"
    )]
    let value = number as f32;
    value
}

fn whole_text(html: &str) -> String {
    let document = Html::parse_fragment(html);
    let mut text = String::new();
    for node in document.root_element().descendants() {
        match node.value() {
            Node::Text(part) => text.push_str(part),
            Node::Element(element) if element.name() == "br" => text.push('\n'),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    text
}

fn parse_json<T: serde::de::DeserializeOwned>(
    response: &ext_common::Response,
) -> Result<T, SourceError> {
    serde_json::from_str(&response.text()).map_err(|error| SourceError::Other(error.to_string()))
}

fn image_key(url: &str) -> Option<String> {
    let regex = IMAGE_URL_RE.as_ref()?;
    regex
        .captures(url)
        .and_then(|captures| captures.get(1))
        .map(|key| key.as_str().to_owned())
}

fn decrypt_image(key: &str, image: &mut [u8]) -> Result<(), SourceError> {
    let mut key_set = [0_u8; 8];
    for (index, slot) in key_set.iter_mut().enumerate() {
        let chunk: String = key.chars().skip(index * 2).take(2).collect();
        *slot = u8::from_str_radix(&chunk, 16)
            .map_err(|_error| SourceError::Other("invalid image key".to_owned()))?;
    }
    for (index, byte) in image.iter_mut().enumerate() {
        *byte ^= *key_set
            .get(index % 8)
            .ok_or_else(|| SourceError::Other("invalid key_set index".to_owned()))?;
    }
    Ok(())
}

fn image_type(image: &[u8]) -> &'static str {
    match image {
        [0xff, 0xd8, .., 0xff, 0xd9] => "jpeg",
        [0x89, 0x50, 0x4e, 0x47, ..] => "png",
        [0x47, 0x49, 0x46, 0x38, ..] => "gif",
        _ => "webp",
    }
}

fn search_url(query: &str, page: i32) -> Result<String, SourceError> {
    let raw = format!(
        "{API_URL}/contents?mode=keyword&sort=score&q={query}&limit=20&offset={}",
        (page - 1) * 20
    );
    Url::parse(&raw)
        .map(|url| url.to_string())
        .map_err(|error| SourceError::Other(format!("invalid url: {error}")))
}

pub struct NicovideoSeiga {
    info: SourceInfo,
    net: Net,
}

impl NicovideoSeiga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/comic/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/watch/mg{}", chapter.url)
    }

    async fn get(&self, url: &str) -> Result<ext_common::Response, SourceError> {
        self.net.send(Request::get(url)).await?.success()
    }

    async fn fetch_manga(&self, id: &str) -> Result<SManga, SourceError> {
        let response = self.get(&format!("{API_URL}/contents/{id}")).await?;
        let parsed: ApiResponse<Manga> = parse_json(&response)?;
        parsed
            .data
            .result
            .into_vec()
            .into_iter()
            .next()
            .map(|manga| manga.to_smanga())
            .ok_or_else(|| SourceError::Other("empty manga response".to_owned()))
    }

    async fn fetch_chapters(&self, id: &str) -> Result<Vec<SChapter>, SourceError> {
        let response = self
            .get(&format!("{API_URL}/contents/{id}/episodes"))
            .await?;
        let parsed: ApiResponse<Chapter> = parse_json(&response)?;
        let mut chapters: Vec<SChapter> = parsed
            .data
            .result
            .into_vec()
            .iter()
            .filter(|chapter| chapter.ownership.sell_status != "publication_finished")
            .map(Chapter::to_schapter)
            .collect();
        chapters.sort_by(|left, right| {
            right
                .chapter_number
                .partial_cmp(&left.chapter_number)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        Ok(chapters)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url).await?.into_fetched())
    }
}

#[async_trait]
impl Source for NicovideoSeiga {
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
        let response = self
            .get(&format!(
                "{BASE_URL}/manga/ajax/ranking?span=total&category=all&page={page}"
            ))
            .await?;
        let mangas: Vec<PopularManga> = parse_json(&response)?;
        Ok(MangasPage {
            mangas: mangas.iter().map(PopularManga::to_smanga).collect(),
            has_next_page: page < 5,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let response = self.get(&search_url(query, page)?).await?;
        let parsed: ApiResponse<Manga> = parse_json(&response)?;
        let has_next_page = parsed
            .data
            .extra
            .and_then(|extra| extra.has_next)
            .unwrap_or(false);
        Ok(MangasPage {
            mangas: parsed
                .data
                .result
                .into_vec()
                .iter()
                .map(Manga::to_smanga)
                .collect(),
            has_next_page,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga = if fetch_details {
            self.fetch_manga(&manga.url).await?
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            self.fetch_chapters(&manga.url).await?
        } else {
            chapters
        };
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
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!(
                "{API_URL}/episodes/{}/frames?enable_webp=true",
                chapter.url
            )))
            .await?;
        match response.code {
            403 => {
                let login = self.net.send(Request::get(LOGIN_URL)).await?;
                match login.code {
                    200 => Err(SourceError::Other(
                        "公式アプリで購入してください".to_owned(),
                    )),
                    400 => Err(SourceError::Other(
                        "まず、WebViewでログインしてください".to_owned(),
                    )),
                    code => Err(SourceError::Other(format!("HTTP error {code}"))),
                }
            }
            200 => {
                let parsed: ApiResponse<Frame> = parse_json(&response)?;
                Ok(parsed
                    .data
                    .result
                    .into_vec()
                    .iter()
                    .enumerate()
                    .map(|(index, frame)| Page {
                        index: i32::try_from(index).unwrap_or(i32::MAX),
                        url: String::new(),
                        image_url: Some(frame.meta.source_url.clone()),
                        music_key: None,
                    })
                    .collect())
            }
            code => Err(SourceError::Other(format!("HTTP error {code}"))),
        }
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
        let response = self.get(&url).await?;
        let fetched = match image_key(&url) {
            Some(key) => {
                let mut body = response.body;
                decrypt_image(&key, &mut body)?;
                Fetched {
                    content_type: format!("image/{}", image_type(&body)),
                    body,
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
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_text_keeps_line_breaks_and_drops_tags() {
        assert_eq!(
            whole_text("<font size=\"3\"><b>one<br>\ntwo</b></font><br><br>\nthree"),
            "one\n\ntwo\n\n\nthree"
        );
        assert_eq!(whole_text("plain &amp; text"), "plain & text");
    }

    #[test]
    fn decrypts_with_the_key_cycles() {
        let mut image = vec![0_u8, 1, 2, 3, 4, 5, 6, 7, 8, 9];
        decrypt_image("0102030405060708", &mut image).expect("valid key");
        assert_eq!(*image.get(..8).unwrap(), [1, 3, 1, 7, 1, 3, 1, 15]);
        assert_eq!(*image.get(8).unwrap(), 9);
        assert!(decrypt_image("01", &mut image).is_err());
    }

    #[test]
    fn sniffs_image_types_by_magic_numbers() {
        assert_eq!(image_type(&[0xFF, 0xD8, 0, 0, 0, 0xFF, 0xD9]), "jpeg");
        assert_eq!(image_type(&[0x89, 0x50, 0x4E, 0x47, 0]), "png");
        assert_eq!(image_type(&[0x47, 0x49, 0x46, 0x38, 0]), "gif");
        assert_eq!(image_type(&[0x52, 0x49, 0x46, 0x46, 0]), "webp");
        assert_eq!(image_type(&[0xFF, 0xD8]), "webp");
    }

    #[test]
    fn extracts_the_image_key_from_drm_urls() {
        assert_eq!(
            image_key(
                "https://drm.cdn.nicomanga.jp/image/68b70365eabd713840fc760eb7b46b4429b434c5_10397/23403912p.webp?1793247376"
            ),
            Some("68b70365eabd713840fc760eb7b46b4429b434c5".to_owned())
        );
        assert_eq!(
            image_key("https://deliver.cdn.nicomanga.jp/thumb/mg_thumb/23403914q?1793247378"),
            None
        );
    }

    #[test]
    fn builds_search_urls_like_the_original() {
        assert_eq!(
            search_url("love", 2).expect("valid url"),
            "https://api.nicomanga.jp/api/v1/app/manga/contents?mode=keyword&sort=score&q=love&limit=20&offset=20"
        );
    }
}
