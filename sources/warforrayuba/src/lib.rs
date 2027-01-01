#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use indexmap::IndexMap;
use serde::Deserialize;
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://xrabohrok.github.io/WarMap/#/";
const CONTENTS_URL: &str = "https://api.github.com/repos/xrabohrok/WarMap/contents/tools";
const CUBARI_PREFIX: &str = "https://cubari.moe";
const BROWSER_UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:86.0) Gecko/20100101 Firefox/86.0 ";
const CUBARI_UA: &str = "(Android 11; Google Pixel 5) Tachiyomi/1.6.0 12345";

#[derive(Deserialize)]
struct GithubFileDto {
    name: String,
    download_url: String,
}

#[derive(Deserialize)]
struct RoundDto {
    title: String,
    description: String,
    artist: String,
    author: String,
    cover: String,
    chapters: IndexMap<String, ChapterDto>,
}

#[derive(Deserialize)]
struct ChapterDto {
    title: String,
    #[serde(rename = "volume")]
    _volume: LooseInt,
    groups: ChapterGroupDto,
    last_updated: LooseInt,
}

#[derive(Deserialize)]
struct ChapterGroupDto {
    primary: String,
}

#[derive(Deserialize)]
struct PageDto {
    #[serde(rename = "description")]
    _description: String,
    src: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum LooseInt {
    Int(i64),
    Text(String),
}

impl LooseInt {
    fn value(&self) -> Result<i64, SourceError> {
        match self {
            Self::Int(number) => Ok(*number),
            Self::Text(text) => text
                .parse::<i64>()
                .map_err(|error| SourceError::Other(error.to_string())),
        }
    }
}

pub struct WarForRayuba {
    info: SourceInfo,
    net: Net,
}

impl WarForRayuba {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 9_161_629_559_428_486_377,
                name: "War For Rayuba".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("War For Rayuba ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
        user_agent: &str,
    ) -> Result<T, SourceError> {
        let response: Response = self
            .net
            .send(Request::get(url).header("User-Agent", user_agent))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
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
impl Source for WarForRayuba {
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
        let files: Vec<GithubFileDto> = self.get_json(CONTENTS_URL, BROWSER_UA).await?;
        let mangas = files
            .into_iter()
            .filter(|file| {
                file.name
                    .rsplit_once('.')
                    .is_some_and(|(_, ext)| ext == "json")
            })
            .map(|file| SManga {
                title: Some(file.name),
                url: file.download_url,
                ..SManga::default()
            })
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
        _query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: Vec::new(),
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
        let round: RoundDto = self.get_json(&manga.url, BROWSER_UA).await?;
        let mut chapters = round
            .chapters
            .iter()
            .map(|(number, chapter)| {
                let number = number
                    .parse::<i64>()
                    .map_err(|error| SourceError::Other(error.to_string()))?;
                Ok(SChapter {
                    url: format!("{CUBARI_PREFIX}{}", chapter.groups.primary),
                    name: format!("{number} {}", chapter.title),
                    chapter_number: f32_from(number),
                    date_upload: chapter.last_updated.value()?,
                    ..SChapter::default()
                })
            })
            .collect::<Result<Vec<_>, SourceError>>()?;
        chapters.reverse();
        Ok(MangaUpdate {
            manga: SManga {
                title: Some(round.title),
                description: Some(round.description),
                thumbnail_url: Some(round.cover),
                author: Some(round.author),
                artist: Some(round.artist),
                initialized: true,
                ..SManga::default()
            },
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|_| BASE_URL.to_owned());
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter.url.clone()))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let pages: Vec<PageDto> = self.get_json(&chapter.url, CUBARI_UA).await?;
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: page_url_stem(&page.src),
                image_url: Some(page.src),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))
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

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "chapter numbers are small integers, as in the original's Int.toFloat()"
)]
fn f32_from(number: i64) -> f32 {
    number as f32
}

fn page_url_stem(src: &str) -> String {
    src.rfind('.')
        .map_or_else(String::new, |dot| src[..=dot].to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_stems_keep_the_dot() {
        assert_eq!(
            page_url_stem("https://i.imgur.com/abc.jpg"),
            "https://i.imgur.com/abc."
        );
        assert_eq!(page_url_stem("no-extension"), "");
        assert_eq!(page_url_stem("a.b.c"), "a.b.");
    }

    #[test]
    fn loose_ints_accept_quoted_numbers() {
        assert_eq!(LooseInt::Int(5).value().ok(), Some(5));
        assert_eq!(LooseInt::Text("12".to_owned()).value().ok(), Some(12));
        assert_eq!(LooseInt::Text("x".to_owned()).value().ok(), None);
    }

    #[test]
    fn chapters_keep_the_document_order() {
        let round: RoundDto = serde_json::from_str(
            r#"{"title":"t","description":"d","artist":"a","author":"a","cover":"c","chapters":{
                "2":{"title":"two","volume":"1","groups":{"primary":"/p/2/"},"last_updated":"20"},
                "10":{"title":"ten","volume":1,"groups":{"primary":"/p/10/"},"last_updated":100}
            }}"#,
        )
        .unwrap();
        let keys: Vec<&str> = round.chapters.keys().map(String::as_str).collect();
        assert_eq!(keys, ["2", "10"]);
        assert_eq!(
            round.chapters.get("10").unwrap().last_updated.value().ok(),
            Some(100)
        );
    }
}
