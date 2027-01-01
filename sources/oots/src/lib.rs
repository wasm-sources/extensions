#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.giantitp.com";
const SOURCE_ID: i64 = 6_973_362_428_290_892_964;
const TITLE: &str = "The Order Of The Stick (OOTS)";
const MANGA_TITLE: &str = "The Order Of The Stick";
const MANGA_URL: &str = "/comics/oots.html";
const THUMBNAIL: &str = "https://i.giantitp.com/redesign/Icon_Comics_OOTS.gif";
const DESCRIPTION: &str = "Having fun with games.";

static NUMBER_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"oots(\d+)\.html").ok());
static COMIC_LINKS: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("p.ComicList a").ok());
static PAGE_IMAGES: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("td[align='center'] > img").ok());

pub struct OOTS {
    info: SourceInfo,
    net: Net,
    now: Clock,
    dates: Mutex<HashMap<String, i64>>,
}

impl OOTS {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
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
            now,
            dates: Mutex::new(HashMap::new()),
        }
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn date_for(&self, key: &str, now: i64) -> i64 {
        self.dates
            .lock()
            .map_or(now, |mut map| *map.entry(key.to_owned()).or_insert(now))
    }

    fn chapters(&self, doc: &Html, now: i64) -> Result<Vec<SChapter>, SourceError> {
        let selector = COMIC_LINKS
            .as_ref()
            .ok_or_else(|| SourceError::Other("invalid selector p.ComicList a".to_owned()))?;
        let mut chapters = Vec::new();
        let mut seen = HashSet::new();
        for link in doc.select(selector) {
            let url = link.attr("href").unwrap_or_default().to_owned();
            if !seen.insert(url.clone()) {
                continue;
            }
            let number = NUMBER_RE
                .as_ref()
                .and_then(|re| re.captures(&url))
                .and_then(|captures| captures.get(1))
                .map_or("", |matched| matched.as_str())
                .to_owned();
            let chapter_number = number.parse::<f32>().unwrap_or(-1.0);
            let date_upload = if number.is_empty() {
                now
            } else {
                self.date_for(&number, now)
            };
            chapters.push(SChapter {
                url,
                name: jsoup_text(link),
                chapter_number,
                scanlator: None,
                date_upload,
                memo: serde_json::Map::new(),
                ..Default::default()
            });
        }
        chapters.reverse();
        Ok(chapters)
    }
}

fn fixed_manga() -> SManga {
    SManga {
        url: MANGA_URL.to_owned(),
        title: Some(MANGA_TITLE.to_owned()),
        author: Some("Rich Burlew".to_owned()),
        artist: Some("Rich Burlew".to_owned()),
        description: Some(DESCRIPTION.to_owned()),
        status: 1,
        thumbnail_url: Some(THUMBNAIL.to_owned()),
        initialized: true,
        ..SManga::default()
    }
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

#[async_trait]
impl Source for OOTS {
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
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let (doc, _) = self
            .get_document(format!("{BASE_URL}{}", manga.url))
            .await?;
        let chapters = self.chapters(&doc, (self.now)())?;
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
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self
            .get_document(format!("{BASE_URL}{}", chapter.url))
            .await?;
        let selector = PAGE_IMAGES.as_ref().ok_or_else(|| {
            SourceError::Other("invalid selector td[align='center'] > img".to_owned())
        })?;
        let image_url = doc
            .select(selector)
            .find_map(|image| {
                let url = abs_url(&base, image, "src");
                if url.is_empty() { None } else { Some(url) }
            })
            .unwrap_or_default();
        Ok(vec![Page {
            index: 0,
            url: String::new(),
            image_url: Some(image_url),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn chapter_number(url: &str) -> (String, f32) {
        let number = NUMBER_RE
            .as_ref()
            .and_then(|re| re.captures(url))
            .and_then(|captures| captures.get(1))
            .map_or("", |matched| matched.as_str())
            .to_owned();
        let value = number.parse::<f32>().unwrap_or(-1.0);
        (number, value)
    }

    #[test]
    fn chapter_numbers_come_from_the_permalink() {
        assert_eq!(
            chapter_number("/comics/oots0001.html"),
            ("0001".to_owned(), 1.0)
        );
        assert_eq!(
            chapter_number("https://www.giantitp.com/comics/oots1353.html"),
            ("1353".to_owned(), 1353.0)
        );
    }

    #[test]
    fn unnumbered_pages_fall_back_to_minus_one() {
        assert_eq!(chapter_number("/comics/oots.html"), (String::new(), -1.0));
        assert_eq!(
            chapter_number("/comics/zzzz-missing"),
            (String::new(), -1.0)
        );
    }

    #[test]
    fn jsoup_text_collapses_whitespace() {
        let fragment = Html::parse_fragment("<a href=\"/x\">  New\n\tEdition </a>");
        let link = fragment
            .root_element()
            .first_child()
            .and_then(ElementRef::wrap)
            .expect("link");
        assert_eq!(jsoup_text(link), "New Edition");
    }
}
