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

const BASE_URL: &str = "https://elan.school";
const SOURCE_ID: i64 = 6_159_323_532_820_101_296;
const THUMBNAIL_URL: &str =
    "https://elan.school/wp-content/uploads/2018/11/The-Elan-School-Comic-1cNEW-1-768x1491.jpg";
const DESCRIPTION: &str = "A 16 year old boy named Joe gets indoctrinated into a sick cult that is run by imprisoned teenagers. Based on the true story of the Elan School.";

pub struct ElanSchool {
    info: SourceInfo,
    net: Net,
}

impl ElanSchool {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Elan School".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Elan School ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn create_manga(page: i32) -> SManga {
        SManga {
            url: format!("/chapters/?dps_paged={page}"),
            title: Some("Elan School".to_owned()),
            thumbnail_url: Some(THUMBNAIL_URL.to_owned()),
            artist: Some("Joe Nobody".to_owned()),
            author: Some("Joe Nobody".to_owned()),
            description: Some(DESCRIPTION.to_owned()),
            genre: None,
            status: 1,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }

    async fn get_doc(&self, url: &str) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn fetch_chapter_list(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let listing = selector("div.listing-item > a.title")?;
        let next = selector("a.next")?;
        let mut chapters: Vec<SChapter> = Vec::new();
        let mut url = absolute(&manga.url);
        loop {
            let doc = self.get_doc(&url).await?;
            let page: Vec<SChapter> = doc
                .select(&listing)
                .map(|element| SChapter {
                    url: strip_domain(element.attr("href").unwrap_or_default()),
                    name: jsoup_text(element),
                    chapter_number: -1.0,
                    scanlator: None,
                    date_upload: 0,
                    memo: Map::new(),
                    ..Default::default()
                })
                .collect();
            if page.is_empty() {
                break;
            }
            chapters.extend(page);
            let Some(next_url) = doc
                .select(&next)
                .next()
                .and_then(|element| element.attr("href"))
            else {
                break;
            };
            if next_url.is_empty() {
                break;
            }
            url = next_url.to_owned();
        }
        chapters.reverse();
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
impl Source for ElanSchool {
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
        Ok(MangasPage {
            mangas: vec![Self::create_manga(page)],
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        _query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.popular(page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut updated = if fetch_details {
            Self::create_manga(1)
        } else {
            manga.clone()
        };
        updated.initialized = true;
        let chapters = if fetch_chapters {
            self.fetch_chapter_list(&manga).await?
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
        let manga_url = manga.map(|manga| absolute(&manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(absolute(&chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let doc = self.get_doc(&absolute(&chapter.url)).await?;
        let images = selector("img[data-orig-file]")?;
        let links = selector("a")?;
        Ok(doc
            .select(&images)
            .filter(|image| !in_link(*image, &links))
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.attr("src").unwrap_or_default().to_owned()),
                music_key: None,
            })
            .collect())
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

fn in_link(image: ElementRef<'_>, links: &Selector) -> bool {
    image
        .ancestors()
        .filter_map(ElementRef::wrap)
        .any(|ancestor| links.matches(&ancestor))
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

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_prefixes_the_base_url() {
        assert_eq!(
            absolute("/chapters/?dps_paged=1"),
            "https://elan.school/chapters/?dps_paged=1"
        );
    }

    #[test]
    fn strip_domain_keeps_the_path() {
        assert_eq!(
            strip_domain("https://elan.school/lc2-the-race/"),
            "/lc2-the-race/"
        );
        assert_eq!(strip_domain("/lc2-the-race/"), "/lc2-the-race/");
    }

    #[test]
    fn jsoup_text_collapses_whitespace() {
        let fragment = Html::parse_fragment("<a class=\"title\"> LC2:  The\n Race </a>");
        let element = fragment
            .select(&selector("a.title").unwrap())
            .next()
            .unwrap();
        assert_eq!(jsoup_text(element), "LC2: The Race");
    }
}
