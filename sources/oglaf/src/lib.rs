#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.oglaf.com";
const SOURCE_ID: i64 = 1_725_608_127_916_018_822;
const MANGA_URL: &str = "/archive/";
const THUMBNAIL_URL: &str = "https://i.ibb.co/tzY0VQ9/oglaf.png";
const AUTHORS: &str = "Trudy Cooper & Doug Bayne";

static NAME_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"/(.*)/").ok());
static NEXT_URL_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^/.*/[0-9]*/$").ok());

pub struct Oglaf {
    info: SourceInfo,
    net: Net,
}

impl Oglaf {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Oglaf".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Oglaf ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn create_manga() -> SManga {
        SManga {
            url: MANGA_URL.to_owned(),
            title: Some("Oglaf".to_owned()),
            thumbnail_url: Some(THUMBNAIL_URL.to_owned()),
            artist: Some(AUTHORS.to_owned()),
            author: Some(AUTHORS.to_owned()),
            description: Some(
                "Filth and other Fantastical Things in handy webcomic form.".to_owned(),
            ),
            genre: None,
            status: 1,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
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
}

#[async_trait]
impl Source for Oglaf {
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
            mangas: vec![Self::create_manga()],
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
        mut manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        manga.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let (doc, _) = self.get_doc(&absolute(&manga.url)).await?;
        let chapters = parse_chapters(&doc)?;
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
        let manga_url = manga.map(|manga| absolute(&manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(absolute(&chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let strip = selector("img#strip")?;
        let next_link = selector("a[rel=next]")?;
        let mut pages: Vec<Page> = Vec::new();
        let mut url = absolute(&chapter.url);
        loop {
            let (image_url, next) = {
                let (doc, base) = self.get_doc(&url).await?;
                let image = doc
                    .select(&strip)
                    .next()
                    .map(|element| abs_url(&base, element, "src"));
                let next = doc
                    .select(&next_link)
                    .next()
                    .and_then(|link| link.attr("href"))
                    .map(str::to_owned);
                (image, next)
            };
            let Some(image_url) = image_url else {
                break;
            };
            pages.push(Page {
                index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            });
            match next {
                Some(href) if is_next_url(&href) => url = absolute(&href),
                _ => break,
            }
        }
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

fn parse_chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let anchors = selector("a")?;
    let thumbs = selector(r#"img[width="400"]"#)?;
    let mut seen = HashSet::new();
    let chapters: Vec<(String, String)> = doc
        .select(&anchors)
        .filter(|link| link.select(&thumbs).next().is_some())
        .filter_map(|link| {
            let href = link.attr("href")?;
            let name = chapter_name(href)?;
            Some((href.to_owned(), name))
        })
        .filter(|(url, name)| seen.insert((url.clone(), name.clone())))
        .collect();
    let total = chapters.len();
    Ok(chapters
        .into_iter()
        .enumerate()
        .map(|(index, (url, name))| SChapter {
            url,
            name,
            chapter_number: f32::from(u16::try_from(total - index).unwrap_or(u16::MAX)),
            scanlator: None,
            date_upload: 0,
            memo: Map::new(),
            ..Default::default()
        })
        .collect())
}

fn chapter_name(href: &str) -> Option<String> {
    let regex = NAME_RE.as_ref()?;
    let captures = regex.captures(href)?;
    captures.get(1).map(|group| group.as_str().to_owned())
}

fn is_next_url(href: &str) -> bool {
    NEXT_URL_RE
        .as_ref()
        .is_some_and(|regex| regex.is_match(href))
}

fn absolute(path: &str) -> String {
    format!("{BASE_URL}{path}")
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn abs_url(base: &Url, element: scraper::ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_name_is_the_first_slashed_segment() {
        assert_eq!(chapter_name("/scour/").as_deref(), Some("scour"));
        assert_eq!(
            chapter_name("/wizards-guild/").as_deref(),
            Some("wizards-guild")
        );
        assert_eq!(chapter_name("no-slashes"), None);
    }

    #[test]
    fn next_urls_are_page_paths() {
        assert!(is_next_url("/comic/name/2/"));
        assert!(!is_next_url("/scour/"));
        assert!(!is_next_url("https://twitter.com/Oglaf"));
        assert!(!is_next_url("/archive"));
    }

    #[test]
    fn absolute_prefixes_the_base_url() {
        assert_eq!(absolute("/archive/"), "https://www.oglaf.com/archive/");
    }
}
