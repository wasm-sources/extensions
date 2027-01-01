#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hachiraw.win";
const SOURCE_ID: i64 = 2_990_178_902_658_283_254;
const NAME: &str = "Manga1000";
const CATEGORY_POSITION: i32 = 2;

const CATEGORIES: &[(&str, &str)] = &[
    ("All", ""),
    ("Action", "6"),
    ("Adult", "7"),
    ("Adventure", "8"),
    ("Ecchi", "11"),
    ("Fantasy", "12"),
    ("Harem", "14"),
];

const URL_COMPONENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'\'')
    .add(b'<')
    .add(b'>')
    .add(b'#')
    .add(b'&')
    .add(b'=')
    .add(b'(')
    .add(b')')
    .add(b'%')
    .add(b'+');

pub struct Manga1000 {
    info: SourceInfo,
    net: Net,
}

impl Manga1000 {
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

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((document, base))
    }

    async fn get_manga_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_doc(url).await?;
        let article_selector = selector("article.post.manga")?;
        let link_selector = selector(".entry-title a")?;
        let image_selector = selector(".featured-thumb img")?;
        let next_selector = selector("nav.pagination a.next")?;
        let mut mangas = Vec::new();
        for article in document.select(&article_selector) {
            let Some(link) = article.select(&link_selector).next() else {
                continue;
            };
            let thumbnail_url = article
                .select(&image_selector)
                .next()
                .map(|image| lazy_url(&base, image));
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, link, "href")),
                title: Some(jsoup_text(link)),
                thumbnail_url,
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: document.select(&next_selector).next().is_some(),
        })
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

fn npe() -> SourceError {
    SourceError::Other("java.lang.NullPointerException: null".to_owned())
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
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

fn lazy_url(base: &Url, element: ElementRef<'_>) -> String {
    let data_src = abs_url(base, element, "data-src");
    if data_src.is_empty() {
        abs_url(base, element, "src")
    } else {
        data_src
    }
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

fn contains(text: &str, needle: &str) -> bool {
    text.to_lowercase().contains(&needle.to_lowercase())
}

fn parse_details(document: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = document
        .select(&selector("h1.entry-title")?)
        .next()
        .ok_or_else(npe)?;
    let title = jsoup_text(title);
    let title = title.split(" - ").next().unwrap_or_default().to_owned();
    let thumbnail_url = document
        .select(&selector(".entry-content img")?)
        .next()
        .map(|image| lazy_url(base, image));
    let paragraphs: Vec<ElementRef<'_>> =
        document.select(&selector(".entry-content > p")?).collect();
    let author = paragraphs
        .iter()
        .find(|paragraph| contains(&jsoup_text(**paragraph), "Author:"))
        .map(|paragraph| {
            jsoup_text(*paragraph)
                .replace("Author:", "")
                .trim()
                .to_owned()
        });
    let mut genres = Vec::new();
    for paragraph in &paragraphs {
        if !contains(&jsoup_text(*paragraph), "Category:") {
            continue;
        }
        for link in paragraph.select(&selector("a")?) {
            genres.push(jsoup_text(link));
        }
    }
    let genre = Some(genres.join(", ")).filter(|joined| !joined.is_empty());
    let description: Vec<String> = paragraphs
        .iter()
        .filter(|paragraph| {
            let text = jsoup_text(**paragraph);
            !contains(&text, "Author:") && !contains(&text, "Category:")
        })
        .map(|paragraph| jsoup_text(*paragraph))
        .collect();
    Ok(SManga {
        title: Some(title),
        thumbnail_url,
        author,
        genre,
        description: Some(description.join("\n")),
        ..SManga::default()
    })
}

fn parse_chapters(document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let link_selector = selector(".chaplist table tbody tr td a")?;
    Ok(document
        .select(&link_selector)
        .map(|link| {
            let name = jsoup_text(link);
            SChapter {
                url: strip_domain(&abs_url(base, link, "href")),
                name: if name.is_empty() {
                    "Chapter".to_owned()
                } else {
                    name
                },
                ..SChapter::default()
            }
        })
        .collect())
}

fn encode(value: &str) -> String {
    utf8_percent_encode(value, URL_COMPONENT).to_string()
}

fn category_id(filters: &[FilterChange]) -> &'static str {
    filters
        .iter()
        .find(|change| change.position == CATEGORY_POSITION)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|state| CATEGORIES.get(state))
        .map_or("", |(_, id)| *id)
}

fn search_url(page: i32, query: &str, category: &str) -> String {
    let mut url = String::from(BASE_URL);
    if !query.trim().is_empty() {
        url.push_str("/search");
        if page > 1 {
            url.push_str("/page/");
            url.push_str(&page.to_string());
        }
        url.push_str("?query=");
        url.push_str(&encode(query));
        return url;
    }
    if !category.is_empty() {
        url.push_str("/category/");
        url.push_str(category);
        url.push('/');
    }
    if page > 1 {
        url.push_str("/page/");
        url.push_str(&page.to_string());
        url.push('/');
    }
    if category.is_empty() && page <= 1 {
        url.push('/');
    }
    url
}

#[async_trait]
impl Source for Manga1000 {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Note: Text search ignores categories".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Category".to_owned(),
                values: CATEGORIES
                    .iter()
                    .map(|(name, _)| (*name).to_owned())
                    .collect(),
                default: 0,
            },
        ])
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
        let url = if page > 1 {
            format!("{BASE_URL}/page/{page}/")
        } else {
            format!("{BASE_URL}/")
        };
        self.get_manga_list(&url).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let category = if query.trim().is_empty() {
            category_id(filters)
        } else {
            ""
        };
        self.get_manga_list(&search_url(page, query, category))
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        let mut details = parse_details(&document, &base)?;
        details.url = manga.url;
        details.initialized = true;
        let chapters = parse_chapters(&document, &base)?;
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let image_selector = selector(".entry-content img")?;
        let mut pages = Vec::new();
        for (index, image) in document.select(&image_selector).enumerate() {
            let url = lazy_url(&base, image);
            if url.is_empty() || url.contains("lazy.png") {
                continue;
            }
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            });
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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

    #[test]
    fn searches_and_categories_build_their_paths() {
        assert_eq!(
            search_url(1, "love", ""),
            "https://hachiraw.win/search?query=love"
        );
        assert_eq!(
            search_url(2, "love", ""),
            "https://hachiraw.win/search/page/2?query=love"
        );
        assert_eq!(search_url(1, "", "6"), "https://hachiraw.win/category/6/");
        assert_eq!(
            search_url(2, "", "6"),
            "https://hachiraw.win/category/6//page/2/"
        );
    }

    #[test]
    fn the_category_comes_from_the_select_position() {
        let change = FilterChange {
            position: CATEGORY_POSITION,
            select_state: Some(5),
            ..FilterChange::default()
        };
        assert_eq!(category_id(&[change]), "12");
    }

    #[test]
    fn all_is_an_empty_category() {
        let change = FilterChange {
            position: CATEGORY_POSITION,
            select_state: Some(0),
            ..FilterChange::default()
        };
        assert_eq!(category_id(&[change]), "");
    }
}
