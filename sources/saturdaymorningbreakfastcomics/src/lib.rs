mod date;
mod html;
mod text;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_start_of_day;
use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://smbc-comics.com";
const SOURCE_ID: i64 = 3_035_799_230_093_482_569;
const NAME: &str = "Saturday Morning Breakfast Comics";
const AUTHOR: &str = "Zach Weinersmith";
const ARCHIVE_URL: &str = "/comic/archive";
const THUMBNAIL_URL: &str = "https://thumbnail/smbc.png";
const THUMBNAIL_HOST: &str = "thumbnail";
const DATE_FORMAT: &str = "%B %d, %Y";
const THUMBNAIL: &[u8] = include_bytes!("../assets/thumbnail.png");

pub struct SaturdayMorningBreakfastComics {
    info: SourceInfo,
    net: Net,
}

impl SaturdayMorningBreakfastComics {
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

    fn manga() -> SManga {
        SManga {
            url: ARCHIVE_URL.to_owned(),
            title: Some(NAME.to_owned()),
            artist: Some(AUTHOR.to_owned()),
            author: Some(AUTHOR.to_owned()),
            description: Some(
                "SMBC is a daily comic strip about life, philosophy, science, mathematics, and dirty jokes."
                    .to_owned(),
            ),
            status: 1,
            thumbnail_url: Some(THUMBNAIL_URL.to_owned()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    async fn get_page(&self, url: String) -> Result<Response, SourceError> {
        let response = self.net.send(Request::get(url)).await?;
        if !(200..300).contains(&response.code) && response.code != 500 {
            return Err(SourceError::Http {
                code: response.code,
            });
        }
        Ok(response)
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

fn split_date_and_title(text: &str) -> Result<(&str, &str), SourceError> {
    let mut parts = text.split(" - ");
    match (parts.next(), parts.next()) {
        (Some(date), Some(title)) => Ok((date, title)),
        _ => Err(SourceError::Other(format!(
            "unexpected chapter option {text}"
        ))),
    }
}

fn parse_chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters = Vec::new();
    for (index, option) in doc
        .select(&parse_selector("option[value*=\"comic/\"]")?)
        .enumerate()
    {
        let text = jsoup_text(option);
        let (date, title) = split_date_and_title(&text)?;
        #[expect(
            clippy::as_conversions,
            clippy::cast_precision_loss,
            reason = "SChapter.chapter_number is f32 (ADR-010)"
        )]
        let chapter_number = (index + 1) as f32;
        chapters.push(SChapter {
            url: format!("/{}", option.attr("value").unwrap_or_default()),
            name: title.to_owned(),
            chapter_number,
            date_upload: parse_start_of_day(date, DATE_FORMAT),
            scanlator: None,
            memo: serde_json::Map::new(),
            ..Default::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

#[async_trait]
impl Source for SaturdayMorningBreakfastComics {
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
            mangas: vec![Self::manga()],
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
        Ok(MangasPage::default())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut details = Self::manga();
        details.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: details,
                chapters,
                related: None,
            });
        }
        let response = self.get_page(Self::manga_url(&manga)).await?;
        let doc = Html::parse_document(&response.text());
        Ok(MangaUpdate {
            manga: details,
            chapters: parse_chapters(&doc)?,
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
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self.get_page(format!("{BASE_URL}{}", chapter.url)).await?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        let image = doc.select(&parse_selector("img#cc-comic")?).next();
        let mut pages = vec![Page {
            index: 0,
            url: String::new(),
            image_url: Some(image.map_or_else(String::new, |image| abs_url(&base, image, "src"))),
            music_key: None,
        }];
        if let Some(title) = image.and_then(|image| image.attr("title")) {
            pages.push(Page {
                index: 1,
                url: String::new(),
                image_url: Some(text::create_url("", title)),
                music_key: None,
            });
        }
        let after = doc
            .select(&parse_selector("#aftercomic > img")?)
            .next()
            .map_or_else(String::new, |image| abs_url(&base, image, "src"));
        pages.push(Page {
            index: 2,
            url: String::new(),
            image_url: Some(after),
            music_key: None,
        });
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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
        if Url::parse(url).is_ok_and(|parsed| parsed.host_str() == Some(THUMBNAIL_HOST)) {
            return Ok(Fetched {
                content_type: "image/png".to_owned(),
                body: THUMBNAIL.to_vec(),
            });
        }
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_the_chapter_option_text() {
        assert_eq!(
            split_date_and_title("September 5, 2002 - 2002-09-05"),
            Ok(("September 5, 2002", "2002-09-05"))
        );
        assert_eq!(
            split_date_and_title("July 28, 2025 - A City on Mars - Now in Paperback!"),
            Ok(("July 28, 2025", "A City on Mars"))
        );
        assert!(split_date_and_title("September 5, 2002").is_err());
    }

    #[test]
    fn parses_the_option_date() {
        assert_ne!(parse_start_of_day("September 5, 2002", DATE_FORMAT), 0);
        assert_eq!(parse_start_of_day("2002-09-05", DATE_FORMAT), 0);
    }

    #[test]
    fn info_matches_the_extension() {
        let source =
            SaturdayMorningBreakfastComics::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.info().id, SOURCE_ID);
        assert!(!source.info().supports_latest);
    }
}
