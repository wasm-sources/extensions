mod date;
mod html;
mod markdown;
mod parse;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::parse::{
    canonical_url, page, parse_chapters, parse_listing, parse_page_list, parse_series,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://qtoon.org";
const BASE_HOST: &str = "qtoon.org";
const SOURCE_NAME: &str = "Qtoon (unoriginal)";

const SORTS: &[(&str, &str); 4] = &[
    ("Latest", "latest"),
    ("Most popular", "popular"),
    ("Top rated", "rating"),
    ("A-Z", "az"),
];

const SERIES_PATHS: &[&str] = &["manga", "manhwa", "manhua", "novel", "comic", "one_shot"];

const FLAGS: &[(&str, &str)] = &[("en", "us"), ("es", "es"), ("fr", "fr"), ("pt-BR", "br")];

const LANGS: &[(&str, i64); 4] = &[
    ("en", 7_737_368_858_056_367_259),
    ("es", 2_899_806_380_745_042_388),
    ("fr", 632_251_902_725_479_642),
    ("pt-BR", 4_901_123_399_146_575_201),
];

pub struct QtoonUnoriginal {
    info: SourceInfo,
    lang: String,
    net: Net,
    listing_pages: Mutex<HashMap<String, i32>>,
}

impl QtoonUnoriginal {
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
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            lang: lang.to_owned(),
            net,
            listing_pages: Mutex::new(HashMap::new()),
        }
    }

    fn flag(&self) -> Result<&'static str, SourceError> {
        FLAGS
            .iter()
            .find(|(code, _)| *code == self.lang)
            .map(|(_, flag)| *flag)
            .ok_or_else(|| {
                SourceError::Other(format!(
                    "java.util.NoSuchElementException: Key {} is missing in the map.",
                    self.lang
                ))
            })
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = html::base_url_of(&response.url)?;
        Ok((doc, base))
    }

    async fn series_page(&self, url: &Url) -> Result<(Html, Url), SourceError> {
        let mut url = url.clone();
        let kept: Vec<(String, String)> = url
            .query_pairs()
            .filter(|(key, _)| key != "lang")
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect();
        url.query_pairs_mut()
            .clear()
            .extend_pairs(kept)
            .append_pair("lang", &self.lang);
        self.get_doc(url.as_str()).await
    }

    async fn listing(&self, url: &str, page_number: i32) -> Result<MangasPage, SourceError> {
        let flag = self.flag()?;
        if page_number == 1
            && let Ok(mut guard) = self.listing_pages.lock()
        {
            guard.clear();
        }
        let key = format!("{url} {page_number}");
        let mut site_page = self
            .listing_pages
            .lock()
            .ok()
            .and_then(|guard| guard.get(&key).copied())
            .unwrap_or(page_number);
        loop {
            let request = with_page(url, site_page);
            let (doc, base) = self.get_doc(&request).await?;
            let (mangas, has_next_page) = parse_listing(&doc, &base, flag)?;
            site_page += 1;
            if !mangas.is_empty() || !has_next_page {
                if let Ok(mut guard) = self.listing_pages.lock() {
                    guard.insert(format!("{url} {}", page_number + 1), site_page);
                }
                return Ok(page(mangas, has_next_page));
            }
        }
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some(BASE_HOST) {
            return Ok(None);
        }
        let first = url
            .path_segments()
            .and_then(|mut segments| segments.next())
            .unwrap_or_default()
            .to_owned();
        let series_url = if first == "read" {
            let (doc, base) = self.get_doc(url.as_str()).await?;
            let back = doc
                .select(&html::parse_selector("a.rdr-back")?)
                .next()
                .ok_or_else(|| {
                    SourceError::Other("java.lang.NullPointerException: null".to_owned())
                })?;
            Url::parse(&html::abs_url(&base, back, "href"))
                .map_err(|error| SourceError::Other(error.to_string()))?
        } else if SERIES_PATHS.contains(&first.as_str()) {
            url.clone()
        } else {
            return Ok(None);
        };
        let (doc, base) = self.series_page(&series_url).await?;
        let rows_selector = html::parse_selector("#episode-list li[data-langs]")?;
        let mut has_lang = false;
        for row in doc.select(&rows_selector) {
            if let Some(langs) = row.attr("data-langs")
                && langs.split(',').any(|code| code == self.lang)
            {
                has_lang = true;
            }
        }
        if !has_lang {
            return Ok(None);
        }
        let mut manga = parse_series(&doc, &base)?;
        manga.url = parse::without_domain(canonical_url(&doc, &base)?.as_ref());
        Ok(Some(manga))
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

fn browse_url(sort: &str) -> String {
    format!("{BASE_URL}/browse?sort={}", html::encode_component(sort))
}

fn with_page(url: &str, page: i32) -> String {
    if url.contains('?') {
        format!("{url}&page={page}")
    } else {
        format!("{url}?page={page}")
    }
}

fn search_url(sort: &str, query: &str) -> String {
    let mut url = browse_url(sort);
    let trimmed = query.trim();
    if !trimmed.is_empty() {
        url.push_str("&q=");
        url.push_str(&html::encode_component(trimmed));
    }
    url
}

fn filter_hint(lang: &str) -> &'static str {
    match lang {
        "es" => "Pulse 'Restablecer' para cargar los filtros",
        "ja" => "「リセット」をタップしてフィルターを読み込む",
        "pt-BR" => "Toque em 'Redefinir' para carregar os filtros",
        _ => "Tap 'Reset' to load filters",
    }
}

#[async_trait]
impl Source for QtoonUnoriginal {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sort by".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: filter_hint(&self.lang).to_owned(),
            },
        ])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page_number: i32) -> Result<MangasPage, SourceError> {
        self.listing(&browse_url("popular"), page_number).await
    }

    async fn latest(&self, page_number: i32) -> Result<MangasPage, SourceError> {
        self.listing(&browse_url("latest"), page_number).await
    }

    async fn search(
        &self,
        page_number: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = self.get_manga_by_url(&url).await?.into_iter().collect();
            return Ok(page(mangas, false));
        }
        let sort_index = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .unwrap_or(0);
        let sort = SORTS
            .get(sort_index)
            .map_or(SORTS[0].1, |(_, value)| *value);
        self.listing(&search_url(sort, query), page_number).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let url = Url::parse(&format!("{BASE_URL}{}", manga.url))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let (doc, base) = self.series_page(&url).await?;
        let details = if fetch_details {
            let mut details = parse_series(&doc, &base)?;
            details.url.clone_from(&manga.url);
            details.initialized = true;
            details
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            parse_chapters(&doc, &self.lang)?
        } else {
            chapters
        };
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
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
    fn browse_and_search_urls_keep_the_recorded_parameter_order() {
        assert_eq!(
            browse_url("popular"),
            "https://qtoon.org/browse?sort=popular"
        );
        assert_eq!(
            search_url("latest", " love "),
            "https://qtoon.org/browse?sort=latest&q=love"
        );
        assert_eq!(
            search_url("az", "a b"),
            "https://qtoon.org/browse?sort=az&q=a%20b"
        );
        assert_eq!(
            with_page(&browse_url("popular"), 2),
            "https://qtoon.org/browse?sort=popular&page=2"
        );
    }

    #[test]
    fn filter_hints_follow_the_sources_language() {
        assert_eq!(filter_hint("en"), "Tap 'Reset' to load filters");
        assert_eq!(filter_hint("fr"), "Tap 'Reset' to load filters");
        assert_eq!(
            filter_hint("es"),
            "Pulse 'Restablecer' para cargar los filtros"
        );
        assert_eq!(
            filter_hint("pt-BR"),
            "Toque em 'Redefinir' para carregar os filtros"
        );
    }
}
