#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://bendezomnihero.blogspot.com";
const SOURCE_ID: i64 = 4_869_303_402_178_317_312;
const MAX_RESULTS: usize = 500;
const MIN_INLINE_IMAGES: usize = 20;

static INLINE_IMAGE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"<img[^>]+?src="https://blogger\.googleusercontent\.com[^"]*""#).ok()
});
static FIRST_IMAGE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"<img[^>]+?src="(https://blogger\.googleusercontent\.com[^"]*)""#).ok()
});
static BLOGGER_SIZE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/[sw]\d[\w-]*/([^/]+)$").ok());

#[derive(Deserialize)]
struct BloggerFeedResponse {
    feed: BloggerFeed,
}

#[derive(Deserialize)]
struct BloggerFeed {
    #[serde(default)]
    entry: Vec<BloggerEntry>,
}

#[derive(Deserialize)]
struct BloggerText {
    #[serde(rename = "$t")]
    text: String,
}

#[derive(Deserialize)]
struct BloggerLink {
    rel: String,
    href: String,
}

#[derive(Deserialize)]
struct BloggerEntry {
    title: BloggerText,
    #[serde(default)]
    content: Option<BloggerText>,
    #[serde(default)]
    published: Option<BloggerText>,
    link: Vec<BloggerLink>,
}

pub struct BenDezOmniHero {
    info: SourceInfo,
    net: Net,
}

impl BenDezOmniHero {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "BenDezOmniHero".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("BenDezOmniHero ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn fetch_entries(&self) -> Result<Vec<BloggerEntry>, SourceError> {
        let mut entries = Vec::new();
        let mut start_index = 1_usize;
        loop {
            let mut url = Url::parse(&format!("{BASE_URL}/feeds/posts/default"))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            {
                let mut query = url.query_pairs_mut();
                query.append_pair("alt", "json");
                query.append_pair("max-results", &MAX_RESULTS.to_string());
                query.append_pair("start-index", &start_index.to_string());
            }
            let response = self.net.send(Request::get(url.as_str())).await?.success()?;
            let feed: BloggerFeedResponse = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            if feed.feed.entry.is_empty() {
                break;
            }
            let short_page = feed.feed.entry.len() < MAX_RESULTS;
            entries.extend(feed.feed.entry);
            if short_page {
                break;
            }
            start_index += MAX_RESULTS;
        }
        let mut seen = HashSet::new();
        let mut readable = Vec::new();
        for entry in entries {
            if !entry.is_readable_comic() {
                continue;
            }
            if seen.insert(entry.post_path()?) {
                readable.push(entry);
            }
        }
        Ok(readable)
    }

    async fn post_mangas(&self) -> Result<Vec<SManga>, SourceError> {
        self.fetch_entries()
            .await?
            .iter()
            .map(BloggerEntry::to_post_manga)
            .collect()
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

impl BloggerEntry {
    fn post_path(&self) -> Result<String, SourceError> {
        let link = self
            .link
            .iter()
            .find(|link| link.rel == "alternate")
            .ok_or_else(|| {
                SourceError::Other(
                    "java.util.NoSuchElementException: Collection contains no element matching the predicate."
                        .to_owned(),
                )
            })?;
        Url::parse(&link.href)
            .map(|url| url.path().to_owned())
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    fn published_epoch(&self) -> i64 {
        self.published
            .as_ref()
            .and_then(|published| DateTime::parse_from_rfc3339(&published.text).ok())
            .map_or(0, |date| date.timestamp_millis())
    }

    fn content_text(&self) -> Option<&str> {
        self.content.as_ref().map(|content| content.text.as_str())
    }

    fn is_readable_comic(&self) -> bool {
        let Some(text) = self.content_text() else {
            return false;
        };
        INLINE_IMAGE_RE
            .as_ref()
            .is_some_and(|regex| regex.find_iter(text).count() >= MIN_INLINE_IMAGES)
    }

    fn first_image_url(&self) -> Option<String> {
        let text = self.content_text()?;
        let regex = FIRST_IMAGE_RE.as_ref()?;
        regex
            .captures(text)
            .and_then(|captures| captures.get(1))
            .map(|found| found.as_str().to_owned())
    }

    fn to_post_manga(&self) -> Result<SManga, SourceError> {
        let path = self.post_path()?;
        if self.title.text.trim().is_empty() {
            return Err(SourceError::Other(format!(
                "java.lang.IllegalStateException: Post at {path} has no title"
            )));
        }
        Ok(SManga {
            url: path,
            title: Some(self.title.text.clone()),
            thumbnail_url: self.first_image_url(),
            status: 2,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            ..SManga::default()
        })
    }
}

#[async_trait]
impl Source for BenDezOmniHero {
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
            mangas: self.post_mangas().await?,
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
        let mangas = if query.trim().is_empty() {
            self.post_mangas().await?
        } else {
            let needle = query.to_lowercase();
            self.post_mangas()
                .await?
                .into_iter()
                .filter(|manga| {
                    manga
                        .title
                        .as_deref()
                        .is_some_and(|title| title.to_lowercase().contains(&needle))
                })
                .collect()
        };
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let entry = self
            .fetch_entries()
            .await?
            .into_iter()
            .find(|entry| entry.post_path().is_ok_and(|path| path == manga.url))
            .ok_or_else(|| {
                SourceError::Other(format!(
                    "java.lang.IllegalStateException: Post not found: {}",
                    manga.url
                ))
            })?;
        let path = entry.post_path()?;
        let chapter = SChapter {
            url: path,
            name: "Oneshot".to_owned(),
            chapter_number: 1.0,
            date_upload: entry.published_epoch(),
            ..SChapter::default()
        };
        let mut updated = entry.to_post_manga()?;
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters: vec![chapter],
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
        let mut seen = HashSet::new();
        let mut images = Vec::new();
        for image in doc.select(&selector(".post-body img[src^=http]")?) {
            let raw = image.attr("data-src").map_or("", str::trim);
            let candidate = if raw.is_empty() {
                abs_url(&base, image, "src")
            } else {
                raw.to_owned()
            };
            if !candidate.starts_with("http")
                || !(candidate.contains("blogger.googleusercontent.com")
                    || candidate.contains("bp.blogspot.com"))
            {
                continue;
            }
            let full = blogger_full_size(&candidate);
            if seen.insert(full.clone()) {
                images.push(full);
            }
        }
        Ok(images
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

fn blogger_full_size(url: &str) -> String {
    BLOGGER_SIZE_RE.as_ref().map_or_else(
        || url.to_owned(),
        |regex| regex.replace(url, "/s0/$1").into_owned(),
    )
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
    fn blogger_size_segments_become_s0() {
        assert_eq!(
            blogger_full_size("https://blogger.googleusercontent.com/img/a/x/s320/Cap%202.png"),
            "https://blogger.googleusercontent.com/img/a/x/s0/Cap%202.png"
        );
        assert_eq!(
            blogger_full_size("https://blogger.googleusercontent.com/img/a/x/w400-h300/tag.png"),
            "https://blogger.googleusercontent.com/img/a/x/s0/tag.png"
        );
        assert_eq!(
            blogger_full_size("https://blogger.googleusercontent.com/img/a/x/tag.png"),
            "https://blogger.googleusercontent.com/img/a/x/tag.png"
        );
    }

    #[test]
    fn inline_image_counts_gate_readability() {
        let image = r#"<img src="https://blogger.googleusercontent.com/x.png">"#;
        let content = BloggerText {
            text: image.repeat(20),
        };
        let entry = BloggerEntry {
            title: BloggerText {
                text: "Title".to_owned(),
            },
            content: Some(content),
            published: None,
            link: Vec::new(),
        };
        assert!(entry.is_readable_comic());
        assert_eq!(
            entry.first_image_url().as_deref(),
            Some("https://blogger.googleusercontent.com/x.png")
        );
    }

    #[test]
    fn entries_need_an_alternate_link() {
        let entry = BloggerEntry {
            title: BloggerText {
                text: "Title".to_owned(),
            },
            content: None,
            published: None,
            link: vec![BloggerLink {
                rel: "replies".to_owned(),
                href: "https://x/y".to_owned(),
            }],
        };
        assert!(entry.post_path().is_err());
    }

    #[test]
    fn published_dates_are_rfc3339_instants() {
        let entry = BloggerEntry {
            title: BloggerText {
                text: "Title".to_owned(),
            },
            content: None,
            published: Some(BloggerText {
                text: "2024-01-15T00:00:00Z".to_owned(),
            }),
            link: Vec::new(),
        };
        assert_eq!(entry.published_epoch(), 1_705_276_800_000);
    }
}
