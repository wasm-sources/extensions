#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod filters;
mod html;
mod parse;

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

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const DEFAULT_BASE_URL: &str = "https://loppytoonn.com";
const SOURCE_ID: i64 = 6_580_420_139_533_147_522;
const PREF_BASE_URL: &str = "overrideBaseUrl";
const PREF_TITLE: &str = "Tên miền tự chọn";
const PREF_DIALOG_MESSAGE: &str = "Bỏ trống để sử dụng giá trị mặc định";

pub struct LoppyToon {
    info: SourceInfo,
    net: Net,
    now: Clock,
    base_url: Mutex<String>,
}

impl LoppyToon {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "LoppyToon".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("LoppyToon ({})", lang.to_uppercase()),
                base_url: Some(DEFAULT_BASE_URL.to_owned()),
                home_url: Some(DEFAULT_BASE_URL.to_owned()),
            },
            net,
            now,
            base_url: Mutex::new(DEFAULT_BASE_URL.to_owned()),
        }
    }

    fn base(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| DEFAULT_BASE_URL.to_owned(), |guard| guard.clone())
    }

    fn base_parsed(&self) -> Result<Url, SourceError> {
        Url::parse(&self.base()).map_err(|error| SourceError::Other(error.to_string()))
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.base();
        vec![Preference::EditTextPreference {
            key: Some(PREF_BASE_URL.to_owned()),
            title: Some(PREF_TITLE.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(DEFAULT_BASE_URL.to_owned()),
            dialog_title: Some(PREF_TITLE.to_owned()),
            dialog_message: Some(PREF_DIALOG_MESSAGE.to_owned()),
            text: None,
        }]
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn listing(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        parse::manga_page(&doc, &base)
    }

    async fn load_more(
        &self,
        chapters: &mut Vec<SChapter>,
        has_more_button: bool,
        base: &Url,
        manga: &SManga,
    ) {
        let mut has_more = has_more_button;
        if !has_more {
            return;
        }
        let Ok(parsed) = Url::parse(&format!("{}{}", self.base(), manga.url)) else {
            return;
        };
        let slug = parsed
            .path_segments()
            .into_iter()
            .flatten()
            .nth(1)
            .map(str::to_owned);
        let Some(slug) = slug else {
            return;
        };
        let now = (self.now)();
        let mut offset = chapters.len();
        while has_more {
            let url = format!(
                "{}/load-more-chapters?slug={}&offset={offset}&sortByPosition=desc",
                self.base(),
                html::encode_query(&slug)
            );
            let Ok(response) = self.net.send(Request::get(url)).await else {
                break;
            };
            let Ok(response) = response.success() else {
                break;
            };
            let Ok(data) = parse::parse_json::<parse::ChapterResponse>(&response.text()) else {
                break;
            };
            let new_chapters = parse_fragment_chapters(&data.html, base, now);
            offset += new_chapters.len();
            has_more = data.has_more && !new_chapters.is_empty();
            chapters.extend(new_chapters);
        }
        let mut seen: Vec<String> = Vec::new();
        chapters.retain(|chapter| {
            if seen.contains(&chapter.url) {
                false
            } else {
                seen.push(chapter.url.clone());
                true
            }
        });
    }
}

fn parse_fragment_chapters(html: &str, base: &Url, now: i64) -> Vec<SChapter> {
    if html.trim().is_empty() {
        return Vec::new();
    }
    let fragment = Html::parse_fragment(html);
    parse::chapters(&fragment, base, now)
}

fn sanitize_base_url(text: &str) -> Option<String> {
    let parsed = Url::parse(text).ok()?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return None;
    }
    let host = parsed.host_str()?;
    Some(match parsed.port() {
        Some(port) => format!("{}://{}:{}", parsed.scheme(), host, port),
        None => format!("{}://{}", parsed.scheme(), host),
    })
}

#[async_trait]
impl Source for LoppyToon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filter_list())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(text) = value
        {
            let next = if text.trim().is_empty() {
                Some(DEFAULT_BASE_URL.to_owned())
            } else {
                sanitize_base_url(&text)
            };
            if let Some(next) = next
                && let Ok(mut guard) = self.base_url.lock()
            {
                *guard = next;
            }
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(format!(
            "{}/the-loai?type=1&sort=views&page={page}",
            self.base()
        ))
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(format!("{}/the-loai?page={page}", self.base()))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.is_empty() {
            let response = self
                .net
                .send(Request::get(format!(
                    "{}/api/search-story?keyword={}",
                    self.base(),
                    html::encode_query(query)
                )))
                .await?
                .success()?;
            let results: Vec<parse::SearchResult> = parse::parse_json(&response.text())?;
            let base = self.base_parsed()?;
            return Ok(MangasPage {
                mangas: parse::search_results(results, &self.base(), &base),
                has_next_page: false,
            });
        }
        let mut url = format!(
            "{}/the-loai?type=1&sort={}&page={page}",
            self.base(),
            filters::sort_part(changes)
        );
        if filters::exclude_adult(changes) {
            url.push_str("&exclude_adult=1");
        }
        self.listing(url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        mut chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{}{}", self.base(), manga.url)))
            .await?
            .success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let now = (self.now)();
        let (details, parsed, has_more_button, scanlators) = {
            let doc = Html::parse_document(&response.text());
            let details = parse::details(&doc, &base, &manga)?;
            if fetch_chapters {
                let parsed = parse::chapters(&doc, &base, now);
                let selector = html::parse_selector("button.load-more-btn, .load-more")?;
                let has_more = doc.select(&selector).next().is_some();
                (details, parsed, has_more, parse::scanlators(&doc)?)
            } else {
                (details, Vec::new(), false, Vec::new())
            }
        };
        if fetch_chapters {
            chapters = parsed;
            self.load_more(&mut chapters, has_more_button, &base, &manga)
                .await;
            for chapter in &mut chapters {
                chapter.scanlators.clone_from(&scanlators);
            }
        }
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
        let base = self.base();
        Ok((
            manga.map(|manga| format!("{base}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{base}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self
            .get_doc(format!("{}{}", self.base(), chapter.url))
            .await?;
        parse::pages(&doc, &base)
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
        let fetched = self
            .net
            .send(Request::get(&url))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_the_override_base_url_like_the_preference_screen() {
        assert_eq!(
            sanitize_base_url("https://loppytoonn.com/path?x=1").as_deref(),
            Some("https://loppytoonn.com")
        );
        assert_eq!(
            sanitize_base_url("http://Example.COM:8080").as_deref(),
            Some("http://example.com:8080")
        );
        assert_eq!(
            sanitize_base_url("https://loppytoonn.com:443").as_deref(),
            Some("https://loppytoonn.com")
        );
        assert_eq!(sanitize_base_url("not a url"), None);
        assert_eq!(sanitize_base_url("ftp://example.com"), None);
    }
}
