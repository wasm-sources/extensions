#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDateTime, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use tokio::sync::mpsc::Sender;

use crate::dto::ComicsResponse;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://explosm.net";
const SOURCE_ID: i64 = 491_094_567_635_736_188;
const NAME: &str = "Cyanide & Happiness";
const AUTHOR: &str = "Explosm.net";
const ARCHIVE_PATH: &str = "/comics";
const THUMBNAIL_URL: &str = "https://vhx.imgix.net/vitalyuncensored/assets/13ea3806-5ebf-4987-bcf1-82af2b689f77/S2E4_Still1.jpg";
const DATE_FORMAT: &str = "%Y-%m-%d %H:%M:%S";
const ZONE_OFFSET_SECS: i32 = 7 * 3600;

pub struct Explosm {
    info: SourceInfo,
    net: Net,
}

impl Explosm {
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

    async fn get_archive(&self) -> Result<ComicsResponse, SourceError> {
        let page = self
            .net
            .send(Request::get(format!("{BASE_URL}{ARCHIVE_PATH}")))
            .await?
            .success()?;
        let json_path = archive_json_path(&page.text())?;
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{json_path}")))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid archive json: {error}")))
    }
}

fn archive_json_path(html: &str) -> Result<String, SourceError> {
    let doc = Html::parse_document(html);
    let sel = selector("head > script")?;
    let src = doc
        .select(&sel)
        .next_back()
        .and_then(|script| script.attr("src"))
        .ok_or_else(|| SourceError::Other("missing archive script".to_owned()))?;
    let replaced = src.replace("static", "data");
    Ok(match replaced.rfind('/') {
        Some(index) => format!("{}comics.json", &replaced[..=index]),
        None => replaced,
    })
}

fn parse_publish_date(raw: &str) -> i64 {
    let Ok(naive) = NaiveDateTime::parse_from_str(raw.trim(), DATE_FORMAT) else {
        return 0;
    };
    let Some(zone) = FixedOffset::east_opt(ZONE_OFFSET_SECS) else {
        return 0;
    };
    zone.from_local_datetime(&naive)
        .single()
        .map_or(0, |dt| dt.timestamp_millis())
}

#[async_trait]
impl Source for Explosm {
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
        let archive = self.get_archive().await?;
        let mut mangas: Vec<SManga> = archive
            .page_props
            .comic_archive_data
            .iter()
            .map(|(year, _)| SManga {
                initialized: true,
                title: Some(format!("C&H {year}")),
                url: year.clone(),
                thumbnail_url: Some(THUMBNAIL_URL.to_owned()),
                author: Some(AUTHOR.to_owned()),
                ..SManga::default()
            })
            .collect();
        mangas.reverse();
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
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut details = manga.clone();
        details.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: details,
                chapters,
                related: None,
            });
        }
        let archive = self.get_archive().await?;
        let year = archive
            .page_props
            .comic_archive_data
            .get(&manga.url)
            .ok_or_else(|| SourceError::Other("Error with main jsonObject".to_owned()))?;
        let mut count = 0_i32;
        let mut list: Vec<SChapter> = Vec::new();
        for (_month, comics) in year.iter() {
            for comic in comics {
                count = count.saturating_add(1);
                list.push(SChapter {
                    url: format!("/comics/{}#{}", comic.slug, comic.image_url()),
                    name: comic.slug.clone(),
                    date_upload: parse_publish_date(&comic.publish_at),
                    scanlator: comic.author_name.clone(),
                    chapter_number: u16::try_from(count)
                        .map_or_else(|_| f32::from(u16::MAX), f32::from),
                    ..SChapter::default()
                });
            }
        }
        list.reverse();
        Ok(MangaUpdate {
            manga: details,
            chapters: list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/comics#{}-01", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        Ok(vec![Page {
            index: 0,
            url: String::new(),
            image_url: Some(chapter_image_url(&chapter.url)),
            music_key: None,
        }])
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
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn chapter_image_url(chapter_url: &str) -> String {
    chapter_url
        .split_once('#')
        .map_or(chapter_url, |(_, image_url)| image_url)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_json_path_replaces_static_with_data() {
        let html = r#"<html><head>
            <script src="/_next/static/chunks/main-8fc94d0ec45f1199.js"></script>
            <script src="/_next/static/7xmsePNl4rCy2zxQmqwFq/_middlewareManifest.js"></script>
        </head></html>"#;
        assert_eq!(
            archive_json_path(html).unwrap(),
            "/_next/data/7xmsePNl4rCy2zxQmqwFq/comics.json"
        );
    }

    #[test]
    fn publish_date_is_read_in_the_recording_zone() {
        assert_eq!(parse_publish_date("2023-07-04 18:30:00"), 1_688_470_200_000);
        assert_eq!(parse_publish_date("2021-01-31 07:15:00"), 1_612_052_100_000);
        assert_eq!(parse_publish_date("not a date"), 0);
    }

    #[test]
    fn page_list_reads_the_image_url_after_the_hash() {
        assert_eq!(
            chapter_image_url("/comics/example#https://example.com/images/example.png"),
            "https://example.com/images/example.png"
        );
        assert_eq!(chapter_image_url("/comics/example"), "/comics/example");
    }
}
