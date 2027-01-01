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
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://sas-api.fly.dev";
const ARCHIVE_URL: &str = "https://sas.ewanb.me";
const SOURCE_ID: i64 = 7_250_486_205_199_627_024;
const TITLE: &str = "Solar and Sundry";
const THUMBNAIL: &str =
    "https://imagedelivery.net/zthi1l8fKrUGB5ig08mq-Q/de292ba7-f164-4f43-ec17-1876a7a44600/public";
const DESCRIPTION: &str = "a sci-fi horror webcomic about life blooming against all odds";

#[derive(Deserialize)]
struct SasPage {
    page_number: i32,
    image_url: String,
    name: String,
    published_at: String,
}

pub struct SolarAndSundry {
    info: SourceInfo,
    net: Net,
}

impl SolarAndSundry {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: TITLE.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{TITLE} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn pages(&self, url: String) -> Result<Vec<SasPage>, SourceError> {
        let body = self.net.send(Request::get(url)).await?.success()?.body;
        serde_json::from_slice(&body)
            .map_err(|error| SourceError::Other(format!("invalid page list: {error}")))
    }
}

fn fixed_manga() -> SManga {
    SManga {
        url: "/page".to_owned(),
        title: Some(TITLE.to_owned()),
        author: Some("Ewan Breakey".to_owned()),
        artist: Some("Ewan Breakey".to_owned()),
        status: 1,
        description: Some(DESCRIPTION.to_owned()),
        thumbnail_url: Some(THUMBNAIL.to_owned()),
        ..SManga::default()
    }
}

fn parse_instant(value: &str) -> i64 {
    DateTime::parse_from_rfc3339(value).map_or(0, |instant| instant.timestamp_millis())
}

fn kotlin_float(value: f32) -> String {
    let mut text = value.to_string();
    if !text.contains(['.', 'e', 'E']) {
        text.push_str(".0");
    }
    text
}

fn chapter_url(chapter: &SChapter) -> String {
    format!(
        "{ARCHIVE_URL}/comic/{}",
        kotlin_float(chapter.chapter_number)
    )
}

#[async_trait]
impl Source for SolarAndSundry {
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
        Ok(MangasPage {
            mangas: vec![fixed_manga()],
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
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut details = if fetch_details { fixed_manga() } else { manga };
        details.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: details,
                chapters,
                related: None,
            });
        }
        let pages = self.pages(format!("{BASE_URL}{}", details.url)).await?;
        let mut chapters: Vec<SChapter> = pages
            .into_iter()
            .map(|page| SChapter {
                url: format!("/page/{}", page.page_number),
                name: page.name,
                chapter_number: num_to_f32(page.page_number),
                scanlator: None,
                date_upload: parse_instant(&page.published_at),
                memo: serde_json::Map::new(),
                ..Default::default()
            })
            .collect();
        chapters.reverse();
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        _manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            Some(ARCHIVE_URL.to_owned()),
            chapters
                .iter()
                .map(|chapter| Some(chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let body = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", chapter.url)))
            .await?
            .success()?
            .body;
        let page: SasPage = serde_json::from_slice(&body)
            .map_err(|error| SourceError::Other(format!("invalid page: {error}")))?;
        Ok(vec![Page {
            index: 0,
            url: String::new(),
            image_url: Some(page.image_url),
            music_key: None,
        }])
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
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

fn num_to_f32(value: i32) -> f32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "SChapter.chapter_number is f32"
    )]
    let number = value as f32;
    number
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instants_are_parsed_to_milliseconds() {
        assert_eq!(parse_instant("2023-12-10T04:15:10.846Z"), 1_702_181_710_846);
        assert_eq!(parse_instant("2023-03-05T12:08:00Z"), 1_678_018_080_000);
        assert_eq!(parse_instant("not a date"), 0);
    }

    #[test]
    fn chapter_urls_use_the_kotlin_float_text() {
        let chapter = SChapter {
            chapter_number: 10.0,
            ..SChapter::default()
        };
        assert_eq!(chapter_url(&chapter), "https://sas.ewanb.me/comic/10.0");
        let chapter = SChapter {
            chapter_number: 1.5,
            ..SChapter::default()
        };
        assert_eq!(chapter_url(&chapter), "https://sas.ewanb.me/comic/1.5");
    }

    #[test]
    fn kotlin_float_always_keeps_a_decimal_point() {
        assert_eq!(kotlin_float(10.0), "10.0");
        assert_eq!(kotlin_float(1.5), "1.5");
        assert_eq!(kotlin_float(0.0), "0.0");
    }
}
