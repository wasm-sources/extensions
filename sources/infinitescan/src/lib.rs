use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.infinite-scan.com";
const SOURCE_ID: i64 = 8_292_631_754_651_560_785;
const NPE: &str = "java.lang.NullPointerException: null";
const SMALL_WORDS: &[&str] = &[
    "a", "an", "and", "as", "at", "by", "for", "in", "of", "on", "or", "the", "to",
];

static GALLERY: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/gallery/([a-z0-9]+(?:-[a-z0-9]+)*)\.webp").ok());
static IMAGE_HOST: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"https://pub-[0-9a-f]+\.r2\.dev").ok());

#[derive(Clone)]
struct Site {
    series: Vec<String>,
    image_host: String,
}

pub struct InfiniteScan {
    info: SourceInfo,
    net: Net,
    site: Mutex<Option<Site>>,
}

impl InfiniteScan {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Infinite-Scan".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Infinite-Scan ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            site: Mutex::new(None),
        }
    }

    async fn text(&self, url: String) -> Result<String, SourceError> {
        Ok(self.net.send(Request::get(url)).await?.success()?.text())
    }

    async fn site(&self, refresh: bool) -> Result<Site, SourceError> {
        if !refresh
            && let Ok(cache) = self.site.lock()
            && let Some(site) = cache.as_ref()
        {
            return Ok(site.clone());
        }
        let home = self.text(format!("{BASE_URL}/")).await?;
        let source = {
            let document = Html::parse_document(&home);
            let script_selector = selector("script[type=module][src]")?;
            document
                .select(&script_selector)
                .next()
                .ok_or_else(|| SourceError::Other(NPE.to_owned()))?
                .attr("src")
                .unwrap_or_default()
                .to_owned()
        };
        let script_url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(error.to_string()))?
            .join(&source)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let script = self.text(script_url.to_string()).await?;
        let mut slugs: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        if let Some(regex) = GALLERY.as_ref() {
            for captures in regex.captures_iter(&script) {
                if let Some(slug) = captures.get(1) {
                    let slug = slug.as_str().to_owned();
                    if !slug.ends_with("-thumb-small") && seen.insert(slug.clone()) {
                        slugs.push(slug);
                    }
                }
            }
        }
        let image_host = IMAGE_HOST
            .as_ref()
            .and_then(|regex| regex.find(&script))
            .map(|found| found.as_str().to_owned())
            .ok_or_else(|| SourceError::Other(NPE.to_owned()))?;
        let mut series = Vec::new();
        for slug in slugs {
            if self.chapter_counts(&slug).await?.is_some() {
                series.push(slug);
            }
        }
        let site = Site { series, image_host };
        if let Ok(mut cache) = self.site.lock() {
            *cache = Some(site.clone());
        }
        Ok(site)
    }

    async fn chapter_counts(
        &self,
        slug: &str,
    ) -> Result<Option<HashMap<String, i32>>, SourceError> {
        let response = self
            .net
            .send(
                Request::get(format!("{BASE_URL}/json/{slug}.json"))
                    .header("X-Requested-With", "XMLHttpRequest"),
            )
            .await?;
        if !response.is_success() {
            if response.code == 404 {
                return Ok(None);
            }
            return Err(SourceError::Http {
                code: response.code,
            });
        }
        let body: HashMap<String, HashMap<String, i32>> = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(body.get(slug).cloned())
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|error| SourceError::Other(error.to_string()))
}

fn series_manga(slug: &str) -> SManga {
    SManga {
        url: format!("/{slug}"),
        title: Some(series_title(slug)),
        thumbnail_url: Some(format!("{BASE_URL}/gallery/{slug}.webp")),
        initialized: true,
        ..SManga::default()
    }
}

fn series_title(slug: &str) -> String {
    slug.split('-')
        .enumerate()
        .map(|(index, word)| {
            if index > 0 && SMALL_WORDS.contains(&word) {
                word.to_owned()
            } else {
                capitalize(word)
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn chapter_key(number: &str) -> String {
    format!("chapter_{number:0>3}")
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "SChapter.chapter_number is f32 (ADR-010)"
)]
fn chapter(number: i32, slug: &str) -> SChapter {
    SChapter {
        url: format!("/{slug}/{number}"),
        name: format!("Chapter {number}"),
        chapter_number: number as f32,
        number: Some(ext_common::metadata::chapter_number_string(f64::from(
            number,
        ))),
        ..SChapter::default()
    }
}

fn split_chapter_url(url: &str) -> Result<(&str, &str), SourceError> {
    let path = url.strip_prefix('/').unwrap_or(url);
    let mut parts = path.split('/');
    match (parts.next(), parts.next()) {
        (Some(slug), Some(number)) if !slug.is_empty() && !number.is_empty() => Ok((slug, number)),
        _ => Err(SourceError::Other(
            "java.lang.IndexOutOfBoundsException: Index 1 out of bounds".to_owned(),
        )),
    }
}

#[async_trait]
impl Source for InfiniteScan {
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
        let site = self.site(true).await?;
        Ok(MangasPage {
            mangas: site.series.iter().map(|slug| series_manga(slug)).collect(),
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
        let site = self.site(false).await?;
        let mangas = site
            .series
            .iter()
            .map(|slug| series_manga(slug))
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .is_some_and(|title| title.to_lowercase().contains(&needle))
            })
            .collect();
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
        let slug = manga.url.strip_prefix('/').unwrap_or(&manga.url).to_owned();
        let counts = self.chapter_counts(&slug).await?.ok_or_else(|| {
            SourceError::Other(
                "java.lang.Exception: This series isn't on the site anymore".to_owned(),
            )
        })?;
        let mut numbers: Vec<i32> = counts
            .keys()
            .filter_map(|key| key.strip_prefix("chapter_").and_then(|n| n.parse().ok()))
            .collect();
        numbers.sort_unstable_by(|left, right| right.cmp(left));
        let chapters = numbers
            .iter()
            .map(|number| chapter(*number, &slug))
            .collect();
        let mut updated = series_manga(&slug);
        updated.initialized = true;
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
        Ok((
            manga.map(|manga| format!("{BASE_URL}/#{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/#/{}", chapter_slug(chapter))))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (slug, number) = split_chapter_url(&chapter.url)?;
        let key = chapter_key(number);
        let counts = self.chapter_counts(slug).await?.ok_or_else(|| {
            SourceError::Other(
                "java.lang.Exception: This chapter isn't on the site anymore".to_owned(),
            )
        })?;
        let count = counts.get(&key).copied().ok_or_else(|| {
            SourceError::Other(
                "java.lang.Exception: This chapter isn't on the site anymore".to_owned(),
            )
        })?;
        let folder = format!(
            "{}/book/{slug}/{}",
            self.site(false).await?.image_host,
            capitalize(&key)
        );
        Ok((1..=count)
            .map(|page| Page {
                index: page - 1,
                url: String::new(),
                image_url: Some(format!("{folder}/{page:02}.webp")),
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn chapter_slug(chapter: &SChapter) -> &str {
    let path = chapter.url.strip_prefix('/').unwrap_or(&chapter.url);
    path.split('/').next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_capitalize_all_but_small_words() {
        assert_eq!(
            series_title("omniscient-readers-viewpoint"),
            "Omniscient Readers Viewpoint"
        );
        assert_eq!(
            series_title("revenge-of-the-iron-blooded-sword-hound"),
            "Revenge of the Iron Blooded Sword Hound"
        );
        assert_eq!(series_title("infinite-mage"), "Infinite Mage");
    }

    #[test]
    fn chapter_keys_are_padded_to_three_digits() {
        assert_eq!(chapter_key("1"), "chapter_001");
        assert_eq!(chapter_key("303"), "chapter_303");
        assert_eq!(chapter_key("1234"), "chapter_1234");
    }

    #[test]
    fn chapter_urls_split_into_slug_and_number() {
        assert_eq!(
            split_chapter_url("/omniscient-readers-viewpoint/303"),
            Ok(("omniscient-readers-viewpoint", "303"))
        );
        assert!(split_chapter_url("/omniscient-readers-viewpoint").is_err());
    }

    #[test]
    fn chapter_links_drop_the_number() {
        let chapter = SChapter {
            url: "/omniscient-readers-viewpoint/303".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(chapter_slug(&chapter), "omniscient-readers-viewpoint");
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
