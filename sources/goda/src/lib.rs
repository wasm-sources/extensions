mod html;
mod mgsearcher;
mod parse;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::mgsearcher::{parse_chapters_api, parse_pages_api};
use crate::parse::{
    parse_chapters_html, parse_details, parse_genres, parse_manga_list, parse_pages_html,
};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const PREF_MIRROR: &str = "preferred_mirror";
const MIGRATE_404_ERROR: &str = "请将此漫画重新迁移到本图源";
const MGSEARCHER_API: &str = "https://api-get-v3.mgsearcher.com/api";

pub struct GoDa {
    config: Site,
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<(String, String)>>>,
    mirror_index: Mutex<usize>,
}

impl GoDa {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let base_url = config
            .mirrors
            .first()
            .cloned()
            .unwrap_or_else(|| config.base_url.clone());
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: config.mirrors.len() >= 2,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(base_url.clone()),
            home_url: Some(base_url),
        };
        Self {
            config,
            info,
            net,
            genres: Mutex::new(None),
            mirror_index: Mutex::new(0),
        }
    }

    fn base_url(&self) -> String {
        if self.config.mirrors.is_empty() {
            return self.config.base_url.clone();
        }
        let idx = self
            .mirror_index
            .lock()
            .map_or(0, |guard| *guard)
            .min(self.config.mirrors.len().saturating_sub(1));
        self.config.mirrors.get(idx).cloned().unwrap_or_default()
    }

    fn popular_url(&self, page: i32) -> String {
        format!("{}/hots/page/{page}", self.base_url())
    }

    fn latest_url(&self, page: i32) -> String {
        format!("{}/newss/page/{page}", self.base_url())
    }

    fn search_url(&self, query: &str, page: i32) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{}/s", self.base_url()))
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("cannot build search path".to_owned()))?
            .push(query);
        url.query_pairs_mut().append_pair("page", &page.to_string());
        Ok(url.into())
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}/manga/{}", self.base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        let path = chapter
            .url
            .rsplit_once('#')
            .map_or(chapter.url.as_str(), |(before, _)| before);
        format!("{}/manga/{path}", self.base_url())
    }

    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        let response = self.net.send(request).await?;
        if response.code == 404 && self.config.has_quirk(Quirk::MigrateOn404) {
            return Err(SourceError::Other(MIGRATE_404_ERROR.to_owned()));
        }
        response.success()
    }

    async fn get_doc(&self, url: String) -> Result<Html, SourceError> {
        let response = self.send(Request::get(url)).await?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn fetch_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let doc = self.get_doc(url).await?;
        parse_manga_list(&doc, &self.config.lang)
    }

    async fn get_manga_details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let doc = self.get_doc(self.manga_url(manga)).await?;
        let mut details = parse_details(&doc, self.config.has_quirk(Quirk::RemovedMangaError))?;
        details.url.clone_from(&manga.url);
        Ok(details)
    }

    async fn fetch_chapter_list(&self, manga_id: &str) -> Result<Vec<SChapter>, SourceError> {
        if self.config.has_quirk(Quirk::MgsearcherApi) {
            let url = format!("{MGSEARCHER_API}/manga/get?mid={manga_id}&mode=all");
            let response = self.send(Request::get(url)).await?;
            return parse_chapters_api(&response.text());
        }
        let url = format!("{}/manga/get?mid={manga_id}&mode=all", self.base_url());
        let doc = self.get_doc(url).await?;
        parse_chapters_html(&doc, manga_id)
    }

    async fn load_genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        if let Ok(guard) = self.genres.lock()
            && let Some(genres) = guard.as_ref()
        {
            return Ok(genres.clone());
        }
        let doc = self.get_doc(self.popular_url(1)).await?;
        let genres = parse_genres(&doc)?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Ok(genres)
    }

    fn cached_genres(&self) -> Option<Vec<(String, String)>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn genre_uri_part(
        &self,
        filters: &[FilterChange],
    ) -> Result<Option<String>, SourceError> {
        if !self.config.enable_genres {
            return Ok(None);
        }
        let Some(state) = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
        else {
            return Ok(None);
        };
        let index = usize::try_from(state).unwrap_or(0);
        let genres = self.load_genres().await?;
        Ok(genres.get(index).map(|(_, uri)| uri.clone()))
    }

    async fn build_filters(&self) -> Vec<Filter> {
        if !self.config.enable_genres {
            return Vec::new();
        }
        let Some(genres) = self.cached_genres() else {
            let _preload = self.load_genres().await;
            return vec![Filter::Header {
                name: FILTER_HINT.to_owned(),
            }];
        };
        if genres.is_empty() {
            return Vec::new();
        }
        let is_zh = self.config.lang == "zh";
        vec![
            Filter::Header {
                name: if is_zh {
                    "分类（搜索文本时无效）"
                } else {
                    "Filters are ignored when using text search."
                }
                .to_owned(),
            },
            Filter::Select {
                name: if is_zh { "分类" } else { "Genre" }.to_owned(),
                values: genres.into_iter().map(|(name, _)| name).collect(),
                default: 0,
            },
        ]
    }

    fn build_preferences(&self) -> Vec<Preference> {
        if self.config.mirrors.len() < 2 {
            return Vec::new();
        }
        let current = self
            .mirror_index
            .lock()
            .map_or(0, |guard| *guard)
            .min(self.config.mirrors.len().saturating_sub(1));
        let entries = self
            .config
            .mirrors
            .iter()
            .map(|raw| {
                Url::parse(raw)
                    .ok()
                    .and_then(|url| url.host_str().map(str::to_owned))
                    .unwrap_or_else(|| raw.clone())
            })
            .collect();
        let entry_values = (0..self.config.mirrors.len())
            .map(|i| i.to_string())
            .collect();
        vec![Preference::ListPreference {
            key: Some(PREF_MIRROR.to_owned()),
            title: Some("Preferred Mirror".to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(current.to_string()),
            default: Some("0".to_owned()),
            entries,
            entry_values,
        }]
    }

    fn chapter_ids(&self, chapter: &SChapter) -> Result<(String, String), SourceError> {
        let fragment = chapter.url.rsplit_once('#').map_or("", |(_, after)| after);
        let (manga_id, chapter_id) = fragment.split_once('/').unwrap_or(("", ""));
        if manga_id.is_empty() || chapter_id.is_empty() {
            let message = if self.config.lang == "zh" {
                "请刷新漫画"
            } else {
                "Refresh manga"
            };
            return Err(SourceError::Other(message.to_owned()));
        }
        Ok((manga_id.to_owned(), chapter_id.to_owned()))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.send(Request::get(url)).await?.into_fetched())
    }
}

#[async_trait]
impl Source for GoDa {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list(self.popular_url(page)).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list(self.latest_url(page)).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = if query.is_empty() {
            match self.genre_uri_part(filters).await? {
                Some(uri_part) => format!("{}{uri_part}/page/{page}", self.base_url()),
                None => self.popular_url(page),
            }
        } else {
            self.search_url(query, page)?
        };
        self.fetch_list(url).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(self.build_filters().await)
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
            && self.config.mirrors.len() >= 2
            && let PrefValue::Text(raw) = value
            && let Ok(mut guard) = self.mirror_index.lock()
        {
            let parsed = raw.parse::<usize>().unwrap_or(0);
            *guard = parsed.min(self.config.mirrors.len().saturating_sub(1));
        }
        Ok(self.build_preferences())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_id = manga
            .memo
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if fetch_chapters && let Some(id) = manga_id {
            let (updated_manga, updated_chapters) = tokio::try_join!(
                async {
                    if fetch_details {
                        self.get_manga_details(&manga).await
                    } else {
                        Ok(manga)
                    }
                },
                self.fetch_chapter_list(&id),
            )?;
            return Ok(MangaUpdate {
                manga: updated_manga,
                chapters: updated_chapters,
                related: None,
            });
        }

        let updated_manga = if manga_id.is_none() || fetch_details {
            self.get_manga_details(&manga).await?
        } else {
            manga
        };
        let updated_chapters = if fetch_chapters {
            let id = updated_manga
                .memo
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| SourceError::Other("missing manga id in memo".to_owned()))?;
            self.fetch_chapter_list(id).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|item| self.manga_url(item));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (manga_id, chapter_id) = self.chapter_ids(chapter)?;
        if self.config.has_quirk(Quirk::MgsearcherApi) {
            let url = format!("{MGSEARCHER_API}/v2/chapter/getinfo?m={manga_id}&c={chapter_id}");
            let response = self.send(Request::get(url)).await?;
            return parse_pages_api(&response.text());
        }
        let url = format!(
            "{}/chapter/getcontent?m={manga_id}&c={chapter_id}",
            self.base_url()
        );
        let doc = self.get_doc(url).await?;
        parse_pages_html(&doc)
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make(stem: &str) -> GoDa {
        GoDa::new(
            sites::site(stem).unwrap(),
            Net::Tape("unused".into()),
            Arc::new(|| 0),
        )
    }

    #[test]
    fn urls_match_the_theme() -> Result<(), SourceError> {
        let source = make("goda");
        assert_eq!(source.popular_url(2), "https://manhuascans.org/hots/page/2");
        assert_eq!(source.latest_url(1), "https://manhuascans.org/newss/page/1");
        assert_eq!(
            source.search_url("my query", 3)?,
            "https://manhuascans.org/s/my%20query?page=3"
        );
        let chapter = SChapter {
            url: "series/ch-1#10/20".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            source.chapter_url(&chapter),
            "https://manhuascans.org/manga/series/ch-1"
        );
        assert_eq!(
            source.chapter_ids(&chapter)?,
            ("10".to_owned(), "20".to_owned())
        );
        Ok(())
    }

    #[test]
    fn chapter_ids_errors_localize_by_language() {
        let bad = SChapter {
            url: "series/ch-1".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            make("goda").chapter_ids(&bad).unwrap_err().to_string(),
            "Refresh manga"
        );
        assert_eq!(
            make("baozimhorg")
                .chapter_ids(&bad)
                .unwrap_err()
                .to_string(),
            "请刷新漫画"
        );
    }

    #[tokio::test]
    async fn mirror_preference_switches_base_url() -> Result<(), SourceError> {
        let source = make("baozimhorg");
        assert!(source.info().is_configurable);
        let prefs = source.preferences().await?;
        assert_eq!(prefs.len(), 1);
        assert_eq!(source.base_url(), "https://baozimh.org");

        let updated = source
            .set_preference(0, PrefValue::Text("1".to_owned()))
            .await?;
        assert_eq!(updated.len(), 1);
        assert_eq!(source.base_url(), "https://godamh.com");

        let _ = source
            .set_preference(0, PrefValue::Text("99".to_owned()))
            .await?;
        assert_eq!(source.base_url(), "https://m.g-mh.org");
        Ok(())
    }
}
