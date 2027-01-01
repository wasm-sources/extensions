mod html;
mod markdown;
mod parse;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::base_url_of;
use crate::parse::{Work, award_works, comic_works, dreamers_work, parse_page_list};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://digimon.net";
const SITE_HOST: &str = "digimon.net";
const SOURCE_NAME: &str = "Digimon Web";

const COMIC_PATH: &str = "/digimoncomic/";
const DREAMERS_PATH: &str = "/digimondreamers/";
const AWARD_PATH: &str = "/digimon_comicaward2023/";

const COMIC_EN: &[&str] = &["/digimoncomic/en/", "/digimondreamers/en/"];
const COMIC_JA: &[&str] = &[
    "/digimoncomic/",
    "/digimondreamers/",
    "/digimon_comicaward2023/",
];
const COMIC_ZH: &[&str] = &["/digimondreamers/cn/"];

const LANGS: &[(&str, i64); 3] = &[
    ("en", 8_468_605_053_315_567_898),
    ("ja", 8_660_471_815_685_206_424),
    ("zh", 3_133_590_428_988_410_706),
];

static COMIC_URL: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/digimoncomic/(?:en/)?comic/[^/]+/").ok());
static DREAMERS_URL: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/digimondreamers/(?:(?:en|cn)/)?").ok());
static AWARD_URL: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/digimon_comicaward2023/comic_\d+/").ok());

pub struct DigimonWeb {
    info: SourceInfo,
    lang: String,
    net: Net,
}

impl DigimonWeb {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = LANGS
            .iter()
            .find(|(code, _)| *code == lang)
            .map_or(LANGS[0].1, |(_, id)| *id);
        Self {
            info: SourceInfo {
                id,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            lang: lang.to_owned(),
            net,
        }
    }

    fn catalog_pages(&self) -> &'static [&'static str] {
        match self.lang.as_str() {
            "ja" => COMIC_JA,
            "en" => COMIC_EN,
            _ => COMIC_ZH,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = base_url_of(&response.url)?;
        Ok((doc, base))
    }

    async fn get_works(&self, path: &str) -> Result<Vec<Work>, SourceError> {
        let (doc, base) = self.get_doc(&resolve(path)).await?;
        if path.starts_with(COMIC_PATH) {
            comic_works(&doc, &base, path)
        } else if path.starts_with(DREAMERS_PATH) {
            Ok(vec![dreamers_work(&doc, &base, path)?])
        } else {
            award_works(&doc, &base)
        }
    }

    async fn fetch_work(&self, manga: &SManga) -> Result<Work, SourceError> {
        let listing = if manga.url.starts_with(COMIC_PATH) {
            comic_listing(&manga.url)
        } else if manga.url.starts_with(AWARD_PATH) {
            AWARD_PATH.to_owned()
        } else {
            manga.url.clone()
        };
        self.get_works(&listing)
            .await?
            .into_iter()
            .find(|work| work.manga.url == manga.url)
            .ok_or_else(|| {
                SourceError::Other(
                    "java.util.NoSuchElementException: Collection contains no element matching the predicate."
                        .to_owned(),
                )
            })
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url
            .host_str()
            .map(|host| host.strip_prefix("www.").unwrap_or(host))
            != Some(SITE_HOST)
        {
            return Ok(None);
        }
        let path = url.path();
        let manga_url = [&COMIC_URL, &DREAMERS_URL, &AWARD_URL]
            .into_iter()
            .find_map(|regex| {
                regex
                    .as_ref()
                    .and_then(|regex| regex.find(path))
                    .map(|found| found.as_str().to_owned())
            });
        let Some(manga_url) = manga_url else {
            return Ok(None);
        };
        if language(&manga_url) != self.lang {
            return Ok(None);
        }
        let manga = self
            .fetch_work(&SManga {
                url: manga_url,
                ..SManga::default()
            })
            .await?;
        Ok(Some(manga.manga))
    }

    async fn get_mangas_by_url(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let path = format!("{}/", url.path().trim_end_matches('/'));
        if url
            .host_str()
            .map(|host| host.strip_prefix("www.").unwrap_or(host))
            == Some(SITE_HOST)
            && self.catalog_pages().contains(&path.as_str())
            && !path.starts_with(DREAMERS_PATH)
        {
            let mangas = self
                .get_works(&path)
                .await?
                .into_iter()
                .map(|work| work.manga)
                .collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let mangas = self.get_manga_by_url(url).await?.into_iter().collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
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

fn resolve(path: &str) -> String {
    Url::parse(BASE_URL)
        .and_then(|base| base.join(path))
        .map_or_else(|_| path.to_owned(), Into::into)
}

fn comic_listing(url: &str) -> String {
    match url.split_once("/comic/") {
        Some((before, _)) => format!("{before}/"),
        None => format!("{url}/"),
    }
}

fn language(url: &str) -> &'static str {
    if url.contains("/en/") {
        "en"
    } else if url.contains("/cn/") {
        "zh"
    } else {
        "ja"
    }
}

#[must_use]
pub fn manga_url(manga: &SManga) -> String {
    let path = if manga.url.starts_with(COMIC_PATH) {
        comic_listing(&manga.url)
    } else {
        manga.url.clone()
    };
    resolve(&path)
}

#[async_trait]
impl Source for DigimonWeb {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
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
        let mut mangas = Vec::new();
        for path in self.catalog_pages() {
            mangas.extend(
                self.get_works(path)
                    .await?
                    .into_iter()
                    .map(|work| work.manga),
            );
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Other(
            "kotlin.UnsupportedOperationException".to_owned(),
        ))
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return self.get_mangas_by_url(&url).await;
        }
        let needle = query.trim().to_lowercase();
        let mangas = self
            .popular(1)
            .await?
            .mangas
            .into_iter()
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
        let work = self.fetch_work(&manga).await?;
        let mut details = work.manga;
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: work.chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        parse_page_list(&doc, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comic_listings_keep_the_language_segment() {
        assert_eq!(
            comic_listing("/digimoncomic/comic/paradox/"),
            "/digimoncomic/"
        );
        assert_eq!(
            comic_listing("/digimoncomic/en/comic/paradox/"),
            "/digimoncomic/en/"
        );
        assert_eq!(comic_listing("/digimoncomic/"), "/digimoncomic//");
    }

    #[test]
    fn manga_urls_resolve_the_listing() {
        let manga = SManga {
            url: "/digimoncomic/en/comic/paradox/".to_owned(),
            ..SManga::default()
        };
        assert_eq!(manga_url(&manga), "https://digimon.net/digimoncomic/en/");
        let dreamers = SManga {
            url: "/digimondreamers/".to_owned(),
            ..SManga::default()
        };
        assert_eq!(manga_url(&dreamers), "https://digimon.net/digimondreamers/");
    }

    #[test]
    fn languages_come_from_the_path() {
        assert_eq!(language("/digimoncomic/en/comic/paradox/"), "en");
        assert_eq!(language("/digimondreamers/cn/"), "zh");
        assert_eq!(language("/digimoncomic/comic/paradox/"), "ja");
        assert_eq!(language("/digimon_comicaward2023/comic_01/"), "ja");
    }

    #[test]
    fn urls_are_matched_by_the_first_pattern() {
        let path = "/digimoncomic/en/comic/paradox/ep_004/";
        let found = [&COMIC_URL, &DREAMERS_URL, &AWARD_URL]
            .into_iter()
            .find_map(|regex| {
                regex
                    .as_ref()
                    .and_then(|regex| regex.find(path))
                    .map(|found| found.as_str().to_owned())
            });
        assert_eq!(found.as_deref(), Some("/digimoncomic/en/comic/paradox/"));
        assert_eq!(
            resolve("/digimoncomic/"),
            "https://digimon.net/digimoncomic/"
        );
    }
}
