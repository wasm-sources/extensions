#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{NaiveDateTime, TimeZone as _, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://tioscomic.com";
const SOURCE_ID: i64 = 1_468_131_582_266_740_666;
const AUTHOR: &str = "nyoomian";
const PER_PAGE: usize = 100;
const DESCRIPTION: &str = "Everyone has a shadow. These strange creatures carry the unspoken thoughts and darkest secrets of the mind, yet they are invisible to the naked eye. Daphnis, however, can see and hear these shadows. With this ability, he becomes a self-proclaimed private investigator, offering his services for a cheap price.";
const COVER: &str =
    "https://tioscomic.com/wp-content/uploads/2023/10/cropped-TIOS_Cover_Thumbnail-1.jpg";

#[derive(Deserialize)]
struct ComicDto {
    date_gmt: String,
    link: String,
    title: RenderedDto,
}

#[derive(Deserialize)]
struct RenderedDto {
    rendered: String,
}

pub struct TheInterpretationOfShadows {
    info: SourceInfo,
    net: Net,
}

impl TheInterpretationOfShadows {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "The Interpretation of Shadows".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("The Interpretation of Shadows ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn fetch_chapter_list(&self) -> Result<Vec<SChapter>, SourceError> {
        let mut comics = Vec::new();
        let mut page = 1_usize;
        loop {
            let mut url = Url::parse(&format!("{BASE_URL}/wp-json/wp/v2/comic"))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            {
                let mut query = url.query_pairs_mut();
                query.append_pair("per_page", &PER_PAGE.to_string());
                query.append_pair("page", &page.to_string());
                query.append_pair("_fields", "date_gmt,link,title");
            }
            page += 1;
            let response = self.net.send(Request::get(url.as_str())).await?.success()?;
            let batch: Vec<ComicDto> = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let done = batch.len() != PER_PAGE;
            comics.extend(batch);
            if done {
                break;
            }
        }
        Ok(comics
            .iter()
            .enumerate()
            .map(|(index, comic)| comic.to_chapter(comics.len() - index))
            .collect())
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

impl ComicDto {
    fn to_chapter(&self, number: usize) -> SChapter {
        let path =
            Url::parse(&self.link).map_or_else(|_| self.link.clone(), |url| url.path().to_owned());
        SChapter {
            url: path,
            name: unescape_entities(&self.title.rendered),
            number: Some(number.to_string()),
            chapter_number: f32_from(number),
            date_upload: parse_utc_date(&self.date_gmt),
            ..SChapter::default()
        }
    }
}

#[async_trait]
impl Source for TheInterpretationOfShadows {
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
            mangas: vec![create_manga()],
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
        let needle = query.trim().to_lowercase();
        let title = self.info.name.to_lowercase();
        let mangas = if title.contains(&needle) {
            vec![create_manga()]
        } else {
            Vec::new()
        };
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
        let mut updated = if fetch_details { create_manga() } else { manga };
        if fetch_details {
            updated.initialized = true;
        }
        let chapters = if fetch_chapters {
            self.fetch_chapter_list().await?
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
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", chapter.url)))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let base = base_url_of(&response.url)?;
        let images = doc
            .select(&selector("#comic .default-lang img")?)
            .map(|image| abs_url(&base, image, "src"))
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            })
            .collect();
        Ok(images)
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

fn create_manga() -> SManga {
    SManga {
        url: "/".to_owned(),
        title: Some("The Interpretation of Shadows".to_owned()),
        author: Some(AUTHOR.to_owned()),
        artist: Some(AUTHOR.to_owned()),
        description: Some(DESCRIPTION.to_owned()),
        status: 1,
        thumbnail_url: Some(COVER.to_owned()),
        ..SManga::default()
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "chapter numbers are small integers, as in the original's Int.toFloat()"
)]
fn f32_from(number: usize) -> f32 {
    number as f32
}

fn parse_utc_date(raw: &str) -> i64 {
    NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%.f")
        .ok()
        .and_then(|date| Utc.from_local_datetime(&date).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

fn unescape_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let sentinel = '\u{E000}';
    let escaped = text.replace('<', &sentinel.to_string());
    let fragment = Html::parse_fragment(&escaped);
    let decoded: String = fragment.root_element().text().collect();
    decoded.replace(sentinel, "<")
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn base_url_of(response_url: &str) -> Result<Url, SourceError> {
    Url::parse(response_url).map_err(|error| SourceError::Other(error.to_string()))
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_read_as_utc() {
        assert_eq!(parse_utc_date("2024-01-15T12:00:00"), 1_705_320_000_000);
        assert_eq!(parse_utc_date("2024-01-15T12:00:00Z"), 0);
        assert_eq!(parse_utc_date("nope"), 0);
    }

    #[test]
    fn chapter_paths_keep_the_encoded_link() {
        let comic = ComicDto {
            date_gmt: "2024-01-15T12:00:00".to_owned(),
            link: "https://tioscomic.com/archives/comic/%e2%9c%85-chapter-1".to_owned(),
            title: RenderedDto {
                rendered: "&quot;A&quot; &amp; B".to_owned(),
            },
        };
        let chapter = comic.to_chapter(7);
        assert_eq!(chapter.url, "/archives/comic/%e2%9c%85-chapter-1");
        assert_eq!(chapter.name, "\"A\" & B");
        assert_eq!(chapter.chapter_number.to_bits(), 7.0_f32.to_bits());
    }

    #[test]
    fn unescape_leaves_plain_text_alone() {
        assert_eq!(unescape_entities("plain"), "plain");
        assert_eq!(unescape_entities("&lt;tag&gt;"), "<tag>");
    }
}
