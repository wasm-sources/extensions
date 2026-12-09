mod html;

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, doc_base_url, encoded_path, jsoup_text, parse_selector};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentaithai.net";
const HOME_URL: &str = "https://hentaithai.net/";

static THUMBNAIL_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\.(post_\d+)\s*\{\s*background-image:\s*url\('([^']+)'\)").ok());
static PAGE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"page-(\d+)").ok());

pub struct HentaiThaiNet {
    info: SourceInfo,
    net: Net,
    max_page: Mutex<Option<i32>>,
}

impl HentaiThaiNet {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 4_193_399_775_119_194_496,
                name: "HentaiThai.net".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("HentaiThai.net ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            max_page: Mutex::new(None),
        }
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
    }

    async fn get_html(&self, url: String) -> Result<String, SourceError> {
        let (document, _) = self.get_document(url).await?;
        Ok(document.html())
    }

    async fn get_max_page(&self) -> Result<i32, SourceError> {
        if let Some(cached) = self.max_page.lock().ok().and_then(|guard| *guard) {
            return Ok(cached);
        }
        let home = self.get_html(HOME_URL.to_owned()).await?;
        let first_max = max_page_in(&home).unwrap_or(1);
        let page = self
            .get_html(format!("{BASE_URL}/page-{first_max}"))
            .await?;
        let true_max = max_page_in(&page).unwrap_or(first_max);
        if let Ok(mut guard) = self.max_page.lock() {
            *guard = Some(true_max);
        }
        Ok(true_max)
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

fn parse_listing(document: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let thumbnails = parse_thumbnails(document)?;
    let selector = parse_selector("a.col-6[href*=\"/t\"]")?;
    document
        .select(&selector)
        .map(|element| listing_parse(element, base, &thumbnails))
        .collect()
}

fn max_page_in(html: &str) -> Option<i32> {
    let regex = PAGE_RE.as_ref()?;
    regex
        .captures_iter(html)
        .filter_map(|captures| captures.get(1))
        .filter_map(|group| group.as_str().parse::<i32>().ok())
        .max()
}

fn parse_thumbnails(document: &Html) -> Result<HashMap<String, String>, SourceError> {
    let selector = parse_selector("style")?;
    let mut thumbnails = HashMap::new();
    for style in document.select(&selector) {
        let data: String = style.text().collect();
        if let Some(regex) = THUMBNAIL_RE.as_ref() {
            for captures in regex.captures_iter(&data) {
                if let (Some(class), Some(url)) = (captures.get(1), captures.get(2)) {
                    thumbnails.insert(class.as_str().to_owned(), url.as_str().to_owned());
                }
            }
        }
    }
    Ok(thumbnails)
}

fn post_class(element: ElementRef<'_>) -> Option<String> {
    let first = element
        .attr("class")
        .unwrap_or_default()
        .split_whitespace()
        .find(|name| name.starts_with("post_"));
    if let Some(name) = first {
        return Some(name.to_owned());
    }
    let selector = parse_selector("[class*=\"post_\"]").ok()?;
    element.select(&selector).find_map(|child| {
        child
            .attr("class")
            .unwrap_or_default()
            .split_whitespace()
            .find(|name| name.starts_with("post_"))
            .map(str::to_owned)
    })
}

fn listing_parse(
    element: ElementRef<'_>,
    base: &Url,
    thumbnails: &HashMap<String, String>,
) -> Result<SManga, SourceError> {
    let href = abs_url(base, element, "href");
    let path = encoded_path(&href)
        .ok_or_else(|| SourceError::Other(format!("invalid entry url: {href}")))?;
    let url = path.strip_prefix('/').unwrap_or(&path).to_owned();
    let title_attr = element.attr("title").unwrap_or_default();
    let raw_title = if title_attr.trim().is_empty() {
        let selector = parse_selector("h3.font_name")?;
        element
            .select(&selector)
            .next()
            .map_or_else(String::new, jsoup_text)
    } else {
        title_attr.to_owned()
    };
    let title = raw_title.trim();
    if title.is_empty() {
        return Err(SourceError::Other(format!("Empty title for entry: {url}")));
    }
    let thumbnail = post_class(element)
        .and_then(|name| thumbnails.get(&name))
        .filter(|url| !url.is_empty())
        .cloned();
    Ok(SManga {
        url,
        title: Some(title.to_owned()),
        thumbnail_url: thumbnail,
        ..SManga::default()
    })
}

#[async_trait]
impl Source for HentaiThaiNet {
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
        let url = if page == 1 {
            HOME_URL.to_owned()
        } else {
            format!("{BASE_URL}/page-{page}")
        };
        let (document, base) = self.get_document(url).await?;
        let mangas = parse_listing(&document, &base)?;
        let next_selector =
            parse_selector(&format!("a[href*=\"page-{}\"]", page.saturating_add(1)))?;
        Ok(MangasPage {
            mangas,
            has_next_page: document.select(&next_selector).next().is_some(),
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let max_page = self.get_max_page().await?;
        let site_page = max_page - page + 1;
        if site_page < 1 {
            return Ok(MangasPage::default());
        }
        let url = if site_page == 1 {
            HOME_URL.to_owned()
        } else {
            format!("{BASE_URL}/page-{site_page}")
        };
        let (document, base) = self.get_document(url).await?;
        Ok(MangasPage {
            mangas: parse_listing(&document, &base)?,
            has_next_page: site_page > 1,
        })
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
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, _) = self
            .get_document(format!("{BASE_URL}/{}", manga.url))
            .await?;
        let title_selector = parse_selector("title")?;
        let raw_title = document
            .select(&title_selector)
            .next()
            .map_or_else(String::new, jsoup_text);
        if raw_title.is_empty() {
            return Err(SourceError::Other(format!("Empty title for {}", manga.url)));
        }
        manga.title = Some(raw_title);
        let thumbnail_selector = parse_selector("img[src*=\"/thai/\"]")?;
        manga.thumbnail_url = document
            .select(&thumbnail_selector)
            .next()
            .and_then(|image| image.attr("src"))
            .filter(|url| !url.is_empty())
            .map(str::to_owned);
        manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
        manga.initialized = true;
        let chapters = vec![SChapter {
            url: manga.url.clone(),
            name: "Oneshot".to_owned(),
            ..SChapter::default()
        }];
        Ok(MangaUpdate { manga, chapters })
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
        let (document, _) = self
            .get_document(format!("{BASE_URL}/{}", chapter.url))
            .await?;
        let selector = parse_selector("img[src*=\"/thai/\"]")?;
        Ok(document
            .select(&selector)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.attr("src").unwrap_or_default().to_owned()),
            })
            .collect())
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
            let _ = tx.send(100).await;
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

    #[test]
    fn max_page_is_the_largest_page_link() {
        let html = r#"<a href="/page-3">3</a><a href="/page-17">17</a><a href="/page-2">2</a>"#;
        assert_eq!(max_page_in(html), Some(17));
        assert_eq!(max_page_in("no links here"), None);
    }

    #[test]
    fn thumbnails_map_each_post_class_to_its_first_image() {
        let document = Html::parse_document(
            r#"
            <style type="text/css">
            .post_0 {
                background-image:url('https://cdn/one.webp'), url('https://cdn/one-clean.webp');
            }
            .post_0:hover {
                background-image:url('https://cdn/hover.webp');
            }
            .post_1 { background-image:url('https://cdn/two.webp'); }
            </style>
            "#,
        );
        let thumbnails = parse_thumbnails(&document).unwrap();
        assert_eq!(
            thumbnails.get("post_0").map(String::as_str),
            Some("https://cdn/one.webp")
        );
        assert_eq!(
            thumbnails.get("post_1").map(String::as_str),
            Some("https://cdn/two.webp")
        );
    }

    #[test]
    fn listings_fall_back_to_the_heading_when_the_title_is_blank() {
        let document = Html::parse_document(
            r#"<a class="col-6" href="/t7" title="  "><h3 class="font_name">The Heading</h3></a>"#,
        );
        let selector = parse_selector("a.col-6").unwrap();
        let link = document.select(&selector).next().unwrap();
        let base = Url::parse(BASE_URL).unwrap();
        let manga = listing_parse(link, &base, &HashMap::new()).unwrap();
        assert_eq!(manga.url, "t7");
        assert_eq!(manga.title.as_deref(), Some("The Heading"));
    }
}
