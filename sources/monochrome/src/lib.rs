mod api;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::api::{Chapter, Manga, Results};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const DEMO_API_URL: &str = "https://api-3qnqyl7llq-lz.a.run.app";
const PREF_OVERRIDE_BASE_URL: &str = "overrideBaseUrl";
const CUSTOM_URL_TITLE: &str = "Custom Base URL";
const CUSTOM_URL_DIALOG_MESSAGE: &str = "Leave blank to use the default URL.";
const PREF_API_URL: &str = "apiUrl";
const API_URL_TITLE: &str = "API URL";
const API_URL_SUMMARY: &str = "The API URL of your Monochrome installation";

pub struct MonochromeCms {
    config: Site,
    info: SourceInfo,
    net: Net,
    base_url_override: Mutex<Option<String>>,
    api_url_override: Mutex<Option<String>>,
}

impl MonochromeCms {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let is_configurable = config.custom_base_url || config.has_quirk(Quirk::CustomApiUrl);
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: false,
            is_configurable,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self {
            config,
            info,
            net,
            base_url_override: Mutex::new(None),
            api_url_override: Mutex::new(None),
        }
    }

    fn current_base_url(&self) -> String {
        if self.config.custom_base_url
            && let Ok(guard) = self.base_url_override.lock()
            && let Some(url) = guard.as_ref()
        {
            return url.clone();
        }
        self.config.base_url.clone()
    }

    fn current_api_url(&self) -> String {
        if self.config.has_quirk(Quirk::CustomApiUrl) {
            if let Ok(guard) = self.api_url_override.lock()
                && let Some(url) = guard.as_ref()
            {
                return url.clone();
            }
            return DEMO_API_URL.to_owned();
        }
        self.current_base_url().replacen("://", "://api.", 1)
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid JSON: {error}")))
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(&self.current_base_url())
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if url.host_str() != base.host_str() || segments.len() < 2 {
            return Ok(None);
        }
        let api_url = self.current_api_url();
        let manga: Manga = self
            .get_json(format!(
                "{api_url}/manga/{}",
                *segments.get(1).ok_or(SourceError::NotFound)?
            ))
            .await?;
        Ok(Some(manga.into_smanga(&api_url)))
    }

    async fn search_manga_list(&self, page: i32, query: &str) -> Result<MangasPage, SourceError> {
        let api_url = self.current_api_url();
        let offset = 10_i64 * (i64::from(page) - 1);
        let raw_url = format!("{api_url}/manga?limit=10&offset={offset}&title={query}");
        let url = Url::parse(&raw_url).map_or(raw_url, String::from);
        let results: Results = self.get_json(url).await?;
        let has_next_page = results.has_next();
        let mangas = results
            .items
            .into_iter()
            .map(|manga| manga.into_smanga(&api_url))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let mut prefs = Vec::new();
        if self.config.custom_base_url {
            let current = self.current_base_url();
            prefs.push(Preference::EditTextPreference {
                key: Some(PREF_OVERRIDE_BASE_URL.to_owned()),
                title: Some(CUSTOM_URL_TITLE.to_owned()),
                summary: Some(current.clone()),
                visible: true,
                enabled: true,
                current_value: Some(current),
                default: Some(self.config.base_url.clone()),
                dialog_title: Some(CUSTOM_URL_TITLE.to_owned()),
                dialog_message: Some(CUSTOM_URL_DIALOG_MESSAGE.to_owned()),
                text: None,
            });
        }
        if self.config.has_quirk(Quirk::CustomApiUrl) {
            let current = self.current_api_url();
            prefs.push(Preference::EditTextPreference {
                key: Some(PREF_API_URL.to_owned()),
                title: Some(API_URL_TITLE.to_owned()),
                summary: Some(API_URL_SUMMARY.to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(current),
                default: Some(DEMO_API_URL.to_owned()),
                dialog_title: None,
                dialog_message: None,
                text: None,
            });
        }
        prefs
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}/manga/{}", self.current_base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> Result<String, SourceError> {
        let chapter_id: String = chapter.url.chars().skip(37).take(36).collect();
        if chapter_id.chars().count() < 36 {
            return Err(SourceError::Other(format!(
                "invalid chapter url: {}",
                chapter.url
            )));
        }
        Ok(format!("{}/chapters/{chapter_id}", self.current_base_url()))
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

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn sanitize_base_url(input: &str) -> Option<String> {
    let url = Url::parse(input.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?;
    let port_str = url
        .port()
        .map_or_else(String::new, |port| format!(":{port}"));
    Some(format!("{}://{host}{port_str}", url.scheme()))
}

#[async_trait]
impl Source for MonochromeCms {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_manga_list(page, "").await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Other(
            "latest updates not supported".to_owned(),
        ))
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        self.search_manga_list(page, query).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        manga.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let api_url = self.current_api_url();
        let raw_chapters: Vec<Chapter> = self
            .get_json(format!("{api_url}/manga/{}/chapters", manga.url))
            .await?;
        let chapter_list = raw_chapters
            .into_iter()
            .map(|ch| ch.into_schapter(&manga.url))
            .collect();
        Ok(MangaUpdate {
            manga,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| self.manga_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| self.chapter_url(chapter).map(Some))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let mut parts = chapter.url.split('|');
        let (Some(uuid), Some(version), Some(length_str)) =
            (parts.next(), parts.next(), parts.next())
        else {
            return Err(SourceError::Other(format!(
                "invalid chapter url: {}",
                chapter.url
            )));
        };
        let length: i32 = length_str
            .parse()
            .map_err(|error| SourceError::Other(format!("invalid chapter length: {error}")))?;
        let api_url = self.current_api_url();
        Ok((1..=length)
            .map(|index| Page {
                index,
                url: String::new(),
                image_url: Some(format!(
                    "{api_url}/media/{uuid}/{index}.jpg?version={version}"
                )),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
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
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        let mut idx = 0;
        if self.config.custom_base_url {
            if position == idx
                && let PrefValue::Text(ref text) = value
                && let Ok(mut guard) = self.base_url_override.lock()
            {
                if text.trim().is_empty() {
                    *guard = None;
                } else if let Some(sanitized) = sanitize_base_url(text) {
                    *guard = Some(sanitized);
                }
            }
            idx += 1;
        }
        if self.config.has_quirk(Quirk::CustomApiUrl)
            && position == idx
            && let PrefValue::Text(text) = value
            && let Ok(mut guard) = self.api_url_override.lock()
        {
            *guard = Some(text);
        }
        Ok(self.build_preferences())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_custom_base_urls() {
        assert_eq!(
            sanitize_base_url("https://example.com:443/some/path"),
            Some("https://example.com".to_owned())
        );
        assert_eq!(
            sanitize_base_url("http://localhost:8080/test"),
            Some("http://localhost:8080".to_owned())
        );
        assert_eq!(sanitize_base_url("ftp://example.com"), None);
        assert_eq!(sanitize_base_url("not a url"), None);
    }

    #[test]
    fn api_url_derives_from_base_or_custom_preference() {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let scans = MonochromeCms::new(
            sites::site("monochromescans").unwrap(),
            net.clone(),
            Arc::clone(&clock),
        );
        assert_eq!(scans.current_api_url(), "https://api.manga.d34d.one");

        let custom = MonochromeCms::new(sites::site("monochromecustom").unwrap(), net, clock);
        assert_eq!(custom.current_api_url(), DEMO_API_URL);
    }

    #[tokio::test]
    async fn custom_preferences_update_base_and_api_urls() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let custom = MonochromeCms::new(sites::site("monochromecustom").unwrap(), net, clock);

        custom
            .set_preference(0, PrefValue::Text("https://custom.example/foo".to_owned()))
            .await?;
        assert_eq!(custom.current_base_url(), "https://custom.example");

        custom
            .set_preference(1, PrefValue::Text("https://api.custom.example".to_owned()))
            .await?;
        assert_eq!(custom.current_api_url(), "https://api.custom.example");

        custom
            .set_preference(0, PrefValue::Text(String::new()))
            .await?;
        assert_eq!(
            custom.current_base_url(),
            "https://monochromecms.netlify.app"
        );
        Ok(())
    }
}
