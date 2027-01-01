use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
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

const BASE_URL: &str = "https://dresdencodak.com";
const MANGA_URL: &str = "/category/darkscience/";
const THUMBNAIL_URL: &str =
    "https://dresdencodak.com/wp-content/uploads/2019/03/DC_CastIcon_Kimiko.png";
const AUTHOR: &str = "Sen (A. Senna Diaz)";
const GENRE: &str = "Science Fiction, Mystery, LGBT+";
const DESCRIPTION: &str = r"Scientist Kimiko Ross has a problem:
 her money’s gone and a bank exploded her house. With no place
 else to go, she travels to Nephilopolis, the city of giants –
 built from the ruins of an ancient war and a fading memory of
 tomorrow.\n Follow our cyborg hero as she attempts to survive the
 bureaucratic behemoth with a little “help” from her “friends.”
 And what exactly is Dark Science anyway?\nSupport the comic on
 Patreon: https://www.patreon.com/dresdencodak";

static CHAPTER_NUMBER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"Dark Science #([0-9]+)").ok());
static CHAPTER_DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/([0-9]{4}/[0-9]{2}/[0-9]{2})/").ok());

pub struct DarkScience {
    info: SourceInfo,
    net: Net,
}

impl DarkScience {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 2_059_482_759_352_416_637,
                name: "Dark Science".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Dark Science ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn init_manga(&self, manga: &mut SManga) {
        MANGA_URL.clone_into(&mut manga.url);
        manga.thumbnail_url = Some(THUMBNAIL_URL.to_owned());
        manga.title = Some(self.info.name.clone());
        manga.author = Some(AUTHOR.to_owned());
        manga.artist = Some(AUTHOR.to_owned());
        manga.description = Some(DESCRIPTION.to_owned());
        manga.genre = Some(GENRE.to_owned());
        manga.status = 1;
        manga.initialized = true;
    }

    fn manga(&self) -> SManga {
        let mut manga = SManga::default();
        self.init_manga(&mut manga);
        manga
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((document, base))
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

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_base(url: &str) -> String {
    url.strip_prefix(BASE_URL).unwrap_or(url).to_owned()
}

fn parse_date(text: Option<&str>) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    NaiveDate::parse_from_str(text.trim(), "%Y/%m/%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

fn next_archive_page(document: &Html) -> Result<Option<String>, SourceError> {
    let selector = parse_selector("#nav-below .nav-previous > a")?;
    Ok(document
        .select(&selector)
        .next()
        .and_then(|link| link.attr("href"))
        .filter(|href| !href.is_empty())
        .map(str::to_owned))
}

fn parse_chapters(document: &Html, ch_last: &mut f32) -> Result<Vec<SChapter>, SourceError> {
    let selector = parse_selector("#content article header > h2 > a")?;
    let mut chapters = Vec::new();
    for link in document.select(&selector) {
        let title = text(link);
        let href = link.attr("href").unwrap_or_default();
        let number = CHAPTER_NUMBER_RE
            .as_ref()
            .and_then(|regex| regex.captures(&title))
            .and_then(|captures| captures.get(1))
            .and_then(|group| group.as_str().parse::<f32>().ok())
            .unwrap_or(*ch_last + 0.01_f32);
        let uploaded = CHAPTER_DATE_RE
            .as_ref()
            .and_then(|regex| regex.captures(href))
            .and_then(|captures| captures.get(1))
            .map(|group| group.as_str().to_owned());
        chapters.push(SChapter {
            name: title,
            chapter_number: number,
            date_upload: parse_date(uploaded.as_deref()),
            url: strip_base(href),
            ..SChapter::default()
        });
        *ch_last = number;
    }
    Ok(chapters)
}

#[async_trait]
impl Source for DarkScience {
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
            mangas: vec![self.manga()],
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
        Err(SourceError::Unsupported)
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.init_manga(&mut manga);
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let mut ch_last = 0.0_f32;
        let (mut chapter_list, mut next) = {
            let (document, _) = self
                .get_document(format!("{BASE_URL}{}", manga.url))
                .await?;
            (
                parse_chapters(&document, &mut ch_last)?,
                next_archive_page(&document)?,
            )
        };
        while let Some(url) = next {
            let (document, _) = self.get_document(url).await?;
            chapter_list.extend(parse_chapters(&document, &mut ch_last)?);
            next = next_archive_page(&document)?;
        }
        Ok(MangaUpdate {
            manga,
            chapters: chapter_list,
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
        let (document, _) = self
            .get_document(format!("{BASE_URL}{}", chapter.url))
            .await?;
        let selector = parse_selector("article.post img.aligncenter")?;
        let image_url = document
            .select(&selector)
            .next()
            .and_then(|image| image.attr("src"))
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException".to_owned()))?;
        Ok(vec![Page {
            index: 0,
            url: String::new(),
            image_url: Some(image_url.to_owned()),
            music_key: None,
        }])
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

#[cfg(target_arch = "wasm32")]
mod wasm;

#[cfg(test)]
mod tests {
    use super::*;

    fn chapters(html: &str) -> Vec<SChapter> {
        let document = Html::parse_document(html);
        let mut ch_last = 0.0_f32;
        parse_chapters(&document, &mut ch_last).unwrap()
    }

    #[test]
    fn numbered_chapters_keep_their_number_and_date() {
        let html = r#"
            <div id="content"><article><header><h2>
              <a href="https://dresdencodak.com/2026/11/23/dark-science-194-soundscape/">Dark Science #194 – Soundscape</a>
            </h2></header></article></div>
        "#;
        let chapters = chapters(html);
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().chapter_number, 194.0);
        assert_eq!(
            chapters.first().unwrap().url,
            "/2026/11/23/dark-science-194-soundscape/"
        );
        assert_ne!(chapters.first().unwrap().date_upload, 0);
    }

    #[test]
    fn titles_without_a_number_step_by_one_hundredth() {
        let html = r#"
            <div id="content">
              <article><header><h2><a href="/act-one/">Dark Science Act One</a></h2></header></article>
              <article><header><h2><a href="/act-two/">Dark Science Act Two</a></h2></header></article>
            </div>
        "#;
        let chapters = chapters(html);
        assert_eq!(chapters.first().unwrap().chapter_number, 0.01);
        assert_eq!(chapters.get(1).unwrap().chapter_number, 0.02);
        assert_eq!(chapters.get(1).unwrap().date_upload, 0);
    }

    #[test]
    fn parses_the_archive_date_from_the_link() {
        assert_ne!(parse_date(Some("2026/11/23")), 0);
        assert_eq!(parse_date(Some("23/11/2026")), 0);
        assert_eq!(parse_date(None), 0);
    }
}
