#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://patchfriday.com";
const SOURCE_ID: i64 = 5_782_663_927_698_937_256;
const THUMBNAIL_URL: &str = "https://patchfriday.com/patches/68.png";
const FIRST_SEARCH_URL: &str = "https://patchfriday.com/search/?search=";

pub struct PatchFriday {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl PatchFriday {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Patch Friday".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Patch Friday ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    fn create_manga() -> SManga {
        SManga {
            url: String::new(),
            title: Some("Patch Friday".to_owned()),
            thumbnail_url: Some(THUMBNAIL_URL.to_owned()),
            artist: Some("Patch Friday".to_owned()),
            author: Some("Patch Friday".to_owned()),
            description: Some("The IT security webcomic".to_owned()),
            genre: None,
            status: 1,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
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

    async fn fetch_chapter_list(&self) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters: Vec<SChapter> = Vec::new();
        let mut url = FIRST_SEARCH_URL.to_owned();
        let mut page: Option<i32> = None;
        loop {
            let (number, fetched) = {
                let (doc, base) = self.get_doc(&url).await?;
                let number = match page {
                    Some(number) => number,
                    None => first_page(&doc, &base)?,
                };
                (number, page_chapters(&doc, &base, (self.now)())?)
            };
            chapters.extend(fetched);
            let following = number - 10;
            if following <= 0 {
                break;
            }
            page = Some(following);
            url = format!("{BASE_URL}/search/?search=&id={following}");
        }
        chapters.push(SChapter {
            url: "/1/".to_owned(),
            name: "#1 - The One".to_owned(),
            chapter_number: 1.0,
            scanlator: None,
            date_upload: (self.now)(),
            memo: Map::new(),
            ..Default::default()
        });
        Ok(chapters)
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
impl Source for PatchFriday {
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
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if manga.url.is_empty() {
            return Err(SourceError::Other(
                "lateinit property url has not been initialized".to_owned(),
            ));
        }
        let mut updated = if fetch_details {
            Self::create_manga()
        } else {
            manga
        };
        updated.initialized = true;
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
        let manga_url = manga
            .map(|manga| manga.url.as_str())
            .filter(|url| !url.is_empty())
            .map(absolute);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(absolute(&chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        Ok(vec![Page {
            index: 0,
            url: absolute(&chapter.url),
            image_url: None,
            music_key: None,
        }])
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        let (doc, base) = self.get_doc(&page.url).await?;
        let images = selector("div#strip_image img")?;
        Ok(doc
            .select(&images)
            .find_map(|image| {
                let src = abs_url(&base, image, "src");
                (!src.is_empty()).then_some(src)
            })
            .unwrap_or_default())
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

fn first_page(doc: &Html, base: &Url) -> Result<i32, SourceError> {
    let link = selector("div > div:first-of-type > div:first-of-type > a")?;
    let element = doc
        .select(&link)
        .next()
        .ok_or_else(|| SourceError::Other("no chapter page link".to_owned()))?;
    parse_page_number(&abs_url(base, element, "href"))
}

fn parse_page_number(href: &str) -> Result<i32, SourceError> {
    let digits = href.replace(BASE_URL, "").replace('/', "");
    digits
        .trim()
        .parse::<i32>()
        .map_err(|error| SourceError::Other(format!("chapter page: {error}")))
}

fn page_chapters(doc: &Html, base: &Url, now: i64) -> Result<Vec<SChapter>, SourceError> {
    let links = selector("div > div > div:first-of-type > a")?;
    doc.select(&links)
        .map(|element| {
            let href = abs_url(base, element, "href");
            let url = href.replace(BASE_URL, "").trim().to_owned();
            let number = url
                .replace('/', "")
                .trim()
                .parse::<f32>()
                .map_err(|error| SourceError::Other(format!("chapter number: {error}")))?;
            Ok(SChapter {
                name: format!("#{} - {}", number.trunc(), jsoup_text(element)),
                url,
                chapter_number: number,
                scanlator: None,
                date_upload: now,
                memo: Map::new(),
                ..Default::default()
            })
        })
        .collect()
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn absolute(path: &str) -> String {
    format!("{BASE_URL}{path}")
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_numbers_come_from_the_absolute_href() {
        assert_eq!(
            parse_page_number("https://patchfriday.com/42/").unwrap(),
            42
        );
        assert_eq!(parse_page_number("/42/").unwrap(), 42);
        assert!(parse_page_number("https://patchfriday.com/search/").is_err());
    }

    #[test]
    fn chapter_names_use_the_truncated_number() {
        let fragment = Html::parse_fragment(
            r#"<div><div><div><a href="https://patchfriday.com/42/">Sample</a></div></div></div>"#,
        );
        let chapters = page_chapters(
            &fragment,
            &Url::parse("https://patchfriday.com/search/").unwrap(),
            7,
        )
        .unwrap();
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().url, "/42/");
        assert_eq!(chapters.first().unwrap().name, "#42 - Sample");
        assert_eq!(chapters.first().unwrap().chapter_number, 42.0);
        assert_eq!(chapters.first().unwrap().date_upload, 7);
    }
}
