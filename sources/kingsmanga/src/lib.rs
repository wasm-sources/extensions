mod html;
mod markdown;

use std::collections::HashSet;
use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::Html;
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{
    abs_url, doc_base_url, jsoup_text, parse_selector, strip_domain, unescape_html_entities,
};
use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.kingsmanga.net";
const PAGE_SIZE: i32 = 24;

static BACKGROUND_URL_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"url\((.+)\)").ok());

#[derive(Deserialize)]
struct CategoryDto {
    name: String,
    link: String,
}

impl CategoryDto {
    fn into_manga(self) -> SManga {
        SManga {
            url: Url::parse(&self.link)
                .map_or_else(|_| self.link.clone(), |parsed| parsed.path().to_owned()),
            title: Some(unescape_html_entities(&self.name)),
            ..SManga::default()
        }
    }
}

pub struct KingsManga {
    info: SourceInfo,
    net: Net,
}

impl KingsManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 1_587_589_192_279_166_197,
                name: "KingsManga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("KingsManga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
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

    async fn get_updates(&self, path: &str, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = format!("{BASE_URL}/");
        if !path.is_empty() {
            url.push_str(path);
        }
        if page > 1 {
            let _formatted = write!(url, "page/{page}/");
        }
        self.parse_updates(&url).await
    }

    async fn parse_updates(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let posts = parse_selector(".post-body-alignment")?;
        let series_selector = parse_selector("a.post-footer-category")?;
        let background_selector = parse_selector(".home-box[data-bg]")?;
        let next_selector = parse_selector(".wp-pagenavi a.nextpostslink")?;
        let mut seen = HashSet::new();
        let mut mangas = Vec::new();
        for post in doc.select(&posts) {
            let Some(series) = post.select(&series_selector).next() else {
                continue;
            };
            let url = strip_domain(&abs_url(&base, series, "href"));
            if !seen.insert(url.clone()) {
                continue;
            }
            let thumbnail_url = post
                .select(&background_selector)
                .next()
                .and_then(|element| element.attr("data-bg"))
                .and_then(|value| {
                    BACKGROUND_URL_REGEX
                        .as_ref()
                        .and_then(|regex| regex.captures(value))
                        .and_then(|captures| captures.get(1))
                        .map(|capture| capture.as_str().to_owned())
                });
            mangas.push(SManga {
                url,
                title: Some(jsoup_text(series)),
                thumbnail_url,
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_selector).next().is_some(),
        })
    }

    fn parse_details(manga: &SManga, doc: &Html, base: &Url) -> Result<SManga, SourceError> {
        let title = doc
            .select(&parse_selector("h1.title-heading-left")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let heading_selector = parse_selector(".panel-heading")?;
        let body_selector = parse_selector(".panel-body")?;
        let summary = doc
            .select(&parse_selector(".panel-danger .panel-danger")?)
            .find(|panel| {
                panel
                    .select(&heading_selector)
                    .next()
                    .is_some_and(|heading| jsoup_text(heading).starts_with("เรื่องย่อ"))
            })
            .and_then(|panel| panel.select(&body_selector).next())
            .filter(|body| !jsoup_text(*body).starts_with("ไม่มีเรื่องย่อ"));
        let mut description = MarkdownDescription::default();
        description.description_html(summary, base);
        Ok(SManga {
            url: manga.url.clone(),
            title: Some(jsoup_text(title)),
            description: description.build(),
            thumbnail_url: manga.thumbnail_url.clone(),
            initialized: true,
            ..SManga::default()
        })
    }

    fn page_images(doc: &Html, base: &Url) -> Result<Vec<String>, SourceError> {
        Ok(doc
            .select(&parse_selector(".reader-content .post-content img[src]")?)
            .map(|image| abs_url(base, image, "src"))
            .collect())
    }
}

fn chapter_name(text: &str) -> String {
    text.strip_prefix("อ่าน")
        .map_or_else(|| text.trim().to_owned(), |rest| rest.trim().to_owned())
}

fn request_url(path: &str) -> Result<String, SourceError> {
    Url::parse(&format!("{BASE_URL}{path}"))
        .map(Into::into)
        .map_err(|error| SourceError::Other(format!("invalid url {path}: {error}")))
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}{}", manga.url)
}

fn chapter_url(chapter: &SChapter) -> String {
    format!("{BASE_URL}{}", chapter.url)
}

fn header<'a>(response: &'a Response, name: &str) -> Option<&'a str> {
    response
        .headers
        .iter()
        .find(|(header, _)| header.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn encode_query(value: &str) -> String {
    let mut out = String::new();
    for byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(*byte));
        } else {
            out.push('%');
            let _formatted = write!(out, "{byte:02X}");
        }
    }
    out
}

fn search_url(query: &str, page: i32) -> String {
    let encoded = encode_query(query.trim());
    format!(
        "{BASE_URL}/wp-json/wp/v2/categories?search={encoded}&per_page={PAGE_SIZE}&page={page}&_fields=name%2Clink"
    )
}

#[async_trait]
impl Source for KingsManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "ตัวกรองไม่ทำงานเมื่อค้นหา".to_owned(),
            },
            Filter::Select {
                name: "อัพเดท".to_owned(),
                values: vec!["การ์ตูนล่าสุด".to_owned(), "การ์ตูน 18+".to_owned()],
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/hot-manga/")).await?;
        let links = parse_selector("#manga .list-group a[href*=\"/manga/\"]")?;
        let mut seen = HashSet::new();
        let mut mangas = Vec::new();
        for link in doc.select(&links) {
            let url = strip_domain(&abs_url(&base, link, "href"));
            if !seen.insert(url.clone()) {
                continue;
            }
            mangas.push(SManga {
                url,
                title: Some(jsoup_text(link)),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_updates("", page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            let state = filters
                .iter()
                .find(|change| change.position == 1)
                .and_then(|change| change.select_state)
                .unwrap_or(0);
            let path = if state == 1 { "h-manga-update/" } else { "" };
            return self.get_updates(path, page).await;
        }
        let response = self.net.send(Request::get(search_url(query, page))).await?;
        let total_pages = header(&response, "x-wp-totalpages")
            .and_then(|value| value.parse::<i32>().ok())
            .unwrap_or(0);
        let categories: Vec<CategoryDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: categories
                .into_iter()
                .map(CategoryDto::into_manga)
                .collect(),
            has_next_page: page < total_pages,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (chapters, mut details, newest_url) = {
            let (doc, base) = self.get_doc(&request_url(&manga.url)?).await?;
            let chapters: Vec<SChapter> = doc
                .select(&parse_selector("table.table tbody tr td a[href]")?)
                .map(|link| SChapter {
                    url: strip_domain(&abs_url(&base, link, "href")),
                    name: chapter_name(&jsoup_text(link)),
                    ..SChapter::default()
                })
                .collect();
            let details = Self::parse_details(&manga, &doc, &base)?;
            let newest = chapters.first().map(|newest| newest.url.clone());
            (chapters, details, newest)
        };
        if fetch_details && let Some(newest) = newest_url {
            let (page, page_base) = self.get_doc(&request_url(&newest)?).await?;
            details.thumbnail_url = Self::page_images(&page, &page_base)?.first().cloned();
        }
        details.initialized = true;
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
        Ok((
            manga.map(manga_url),
            chapters
                .iter()
                .map(|chapter| Some(chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&request_url(&chapter.url)?).await?;
        Ok(Self::page_images(&doc, &base)?
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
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
    fn search_urls_use_the_wordpress_categories_api() {
        assert_eq!(
            search_url("love", 2),
            "https://www.kingsmanga.net/wp-json/wp/v2/categories?search=love&per_page=24&page=2&_fields=name%2Clink"
        );
        assert_eq!(
            search_url(" a b ", 1),
            "https://www.kingsmanga.net/wp-json/wp/v2/categories?search=a%20b&per_page=24&page=1&_fields=name%2Clink"
        );
    }

    #[test]
    fn background_urls_take_the_first_css_url() {
        let value = "url(https://i0.wp.com/image9.kingsmanga.net/x-(1).jpg?resize=178,200)";
        let url = BACKGROUND_URL_REGEX
            .as_ref()
            .and_then(|regex| regex.captures(value))
            .and_then(|captures| captures.get(1))
            .map(|capture| capture.as_str().to_owned());
        assert_eq!(
            url.as_deref(),
            Some("https://i0.wp.com/image9.kingsmanga.net/x-(1).jpg?resize=178,200")
        );
    }

    #[test]
    fn category_titles_unescape_entities() {
        let category = CategoryDto {
            name: "Don&#039;t &amp; Go".to_owned(),
            link: "https://www.kingsmanga.net/manga/dont-go/".to_owned(),
        };
        let manga = category.into_manga();
        assert_eq!(manga.title.as_deref(), Some("Don't & Go"));
        assert_eq!(manga.url, "/manga/dont-go/");
    }

    #[test]
    fn chapter_names_lose_the_read_prefix() {
        assert_eq!(chapter_name("อ่าน One Piece 1200"), "One Piece 1200");
        assert_eq!(chapter_name(" One Piece 1200 "), "One Piece 1200");
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
