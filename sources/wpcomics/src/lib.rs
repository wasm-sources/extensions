mod date;
mod filters;
mod html;
mod i18n;
mod markdown;
mod parse;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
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

use crate::filters::{build_filters, resolve_filters};
use crate::html::doc_base_url;
use crate::parse::{
    ChapterListDto, chapters_from_api, parse_chapters, parse_details, parse_genres,
    parse_manga_page, parse_pages,
};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL_PREF: &str = "overrideBaseUrl";
const AUTO_CHANGE_DOMAIN_PREF: &str = "autoChangeDomain";

type GenreList = Vec<(Option<String>, String)>;

pub struct WpComics {
    config: Site,
    info: SourceInfo,
    net: Net,
    now: Clock,
    genres: Mutex<Option<GenreList>>,
    base_url_override: Mutex<Option<String>>,
    auto_change_domain: Mutex<bool>,
}

impl WpComics {
    #[must_use]
    pub fn new(config: Site, net: Net, now: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: config.is_configurable(),
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self {
            config,
            info,
            net,
            now,
            genres: Mutex::new(None),
            base_url_override: Mutex::new(None),
            auto_change_domain: Mutex::new(false),
        }
    }

    fn effective_base_url(&self) -> String {
        self.base_url_override
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.config.base_url.clone())
    }

    fn base(&self) -> Result<Url, SourceError> {
        let raw = self.effective_base_url();
        Url::parse(&raw)
            .map_err(|error| SourceError::Other(format!("invalid base url {raw}: {error}")))
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.effective_base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.effective_base_url(), chapter.url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    fn cached_genres(&self) -> Option<Vec<(Option<String>, String)>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn ensure_genres(&self) {
        if self.cached_genres().is_some() || self.config.has_quirk(Quirk::TopTruyenStaticGenres) {
            return;
        }
        let url = format!("{}/{}", self.effective_base_url(), self.config.search_path);
        if let Ok((doc, _)) = self.get_doc(url).await
            && let Ok(parsed) = parse_genres(&doc, &self.config)
            && !parsed.is_empty()
            && let Ok(mut guard) = self.genres.lock()
        {
            *guard = Some(parsed);
        }
    }

    fn search_url(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<Url, SourceError> {
        let selected = resolve_filters(&self.config, self.cached_genres().as_deref(), filters);
        if self.config.has_quirk(Quirk::NetTruyenViet) {
            let mut url = if !query.trim().is_empty() {
                let mut u = Url::parse(&format!(
                    "{}/{}",
                    self.effective_base_url(),
                    self.config.search_path
                ))
                .map_err(|error| SourceError::Other(format!("invalid search url: {error}")))?;
                u.query_pairs_mut()
                    .append_pair(&self.config.query_param, query);
                u
            } else if let Some(website_path) = selected.website {
                Url::parse(&format!("{}{website_path}", self.effective_base_url()))
                    .map_err(|error| SourceError::Other(format!("invalid website url: {error}")))?
            } else {
                let mut u = Url::parse(&format!(
                    "{}/{}",
                    self.effective_base_url(),
                    self.config.search_path
                ))
                .map_err(|error| SourceError::Other(format!("invalid search url: {error}")))?;
                if let Some(genre) = selected.genre {
                    u.path_segments_mut()
                        .map_err(|()| SourceError::Other("cannot modify search path".to_owned()))?
                        .push(&genre);
                }
                if let Some(sort) = selected.sort {
                    u.query_pairs_mut().append_pair("sort", &sort);
                }
                if let Some(status) = selected.status {
                    u.query_pairs_mut().append_pair("status", &status);
                }
                u
            };
            url.query_pairs_mut().append_pair("page", &page.to_string());
            return Ok(url);
        }
        let mut url = Url::parse(&format!(
            "{}/{}",
            self.effective_base_url(),
            self.config.search_path
        ))
        .map_err(|error| SourceError::Other(format!("invalid search url: {error}")))?;

        if let Some(genre) = selected.genre {
            if self.config.has_quirk(Quirk::QueryParamGenre) {
                url.query_pairs_mut().append_pair("genre", &genre);
            } else {
                url.path_segments_mut()
                    .map_err(|()| SourceError::Other("cannot modify search path".to_owned()))?
                    .push(&genre);
            }
        }
        if let Some(status) = selected.status {
            url.query_pairs_mut().append_pair("status", &status);
        }
        if let Some(sort) = selected.sort {
            url.query_pairs_mut().append_pair("sort", &sort);
        }
        if self.config.has_quirk(Quirk::DocTruyen3QStyle) {
            if query.trim().is_empty() {
                url.query_pairs_mut().append_pair("page", &page.to_string());
            } else {
                url.query_pairs_mut()
                    .append_pair(&self.config.query_param, query);
            }
        } else {
            url.query_pairs_mut()
                .append_pair(&self.config.query_param, query)
                .append_pair("page", &page.to_string());
        }
        Ok(url)
    }

    async fn fetch_chapter_list_api(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let mut url = Url::parse(&format!(
            "{}/Comic/Services/ComicService.asmx/ChapterList",
            self.effective_base_url()
        ))
        .map_err(|error| SourceError::Other(format!("invalid chapter api url: {error}")))?;
        let last_segment = manga.url.rsplit('/').next().unwrap_or_default();
        if self.config.has_quirk(Quirk::NetTruyenCoApi) {
            let (slug, comic_id) = last_segment.rsplit_once('-').unwrap_or((last_segment, ""));
            url.query_pairs_mut()
                .append_pair("slug", slug)
                .append_pair("comicId", comic_id);
        } else {
            url.query_pairs_mut().append_pair("slug", last_segment);
        }
        let req = Request::get(url.to_string())
            .header("X-Requested-With", "XMLHttpRequest")
            .header("Referer", self.manga_url(manga));
        let response = self.net.send(req).await?.success()?;
        let dto: ChapterListDto = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid chapter api json: {error}")))?;
        Ok(chapters_from_api(dto, &manga.url, &self.config))
    }

    fn is_site_host(&self, host: &str) -> bool {
        let Ok(base) = self.base() else {
            return false;
        };
        let Some(base_host) = base.host_str() else {
            return false;
        };
        host == base_host || host.ends_with(&format!(".{base_host}"))
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let Some(directory) = &self.config.manga_url_directory else {
            return Ok(None);
        };
        let Some(host) = url.host_str() else {
            return Ok(None);
        };
        let segments: Vec<&str> = url
            .path_segments()
            .map_or_default(|iter| iter.filter(|s| !s.is_empty()).collect());
        if !self.is_site_host(host)
            || !(2..=3).contains(&segments.len())
            || segments.first().copied() != Some(directory.as_str())
        {
            return Ok(None);
        }
        let Some(slug) = segments.get(1) else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/{directory}/{slug}"),
            ..SManga::default()
        };
        let update = self.manga_update(manga, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let mut prefs = Vec::new();
        if self.config.custom_base_url {
            let current = self.effective_base_url();
            let (title, dialog_message) = if self.config.lang == "vi" {
                ("Tên miền tự chọn", "Bỏ trống để sử dụng giá trị mặc định")
            } else {
                ("Custom domain", "Leave blank to use default")
            };
            prefs.push(Preference::EditTextPreference {
                key: Some(BASE_URL_PREF.to_owned()),
                title: Some(title.to_owned()),
                summary: Some(current.clone()),
                visible: true,
                enabled: true,
                current_value: Some(current),
                default: Some(self.config.base_url.clone()),
                dialog_title: Some(title.to_owned()),
                dialog_message: Some(dialog_message.to_owned()),
                text: None,
            });
        }
        if self.config.auto_change_domain {
            let current = self.auto_change_domain.lock().is_ok_and(|g| *g);
            prefs.push(Preference::SwitchPreference {
                key: Some(AUTO_CHANGE_DOMAIN_PREF.to_owned()),
                title: Some("Tự động cập nhật domain".to_owned()),
                summary: Some(
                    "Khi mở ứng dụng, ứng dụng sẽ tự động cập nhật domain mới nếu website chuyển hướng."
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(current),
                default: false,
            });
        }
        prefs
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
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for WpComics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = if self.config.has_quirk(Quirk::NetTruyenViet) {
            format!(
                "{}/{}?sort=10&page={page}",
                self.effective_base_url(),
                self.config.search_path
            )
        } else {
            let mut u = format!("{}/{}", self.effective_base_url(), self.config.popular_path);
            if page > 1 {
                let _formatted = write!(u, "?page={page}");
            }
            u
        };
        let (doc, base) = self.get_doc(url).await?;
        parse_manga_page(&doc, &base, &self.config, false)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = if self.config.has_quirk(Quirk::NetTruyenViet) {
            format!("{}/truyen-tranh-moi?page={page}", self.effective_base_url())
        } else if page > 1 {
            format!("{}/?page={page}", self.effective_base_url())
        } else {
            format!("{}/", self.effective_base_url())
        };
        let (doc, base) = self.get_doc(url).await?;
        parse_manga_page(&doc, &base, &self.config, false)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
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
        if !filters.is_empty() {
            self.ensure_genres().await;
        }
        let url = self.search_url(page, query, filters)?;
        let (doc, base) = self.get_doc(url.to_string()).await?;
        parse_manga_page(&doc, &base, &self.config, true)
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters(&self.config, self.cached_genres().as_deref()))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && self.config.use_chapter_list_api {
            let chapters = self.fetch_chapter_list_api(&manga).await?;
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let (updated_manga, html_chapters) = {
            let (doc, base) = self.get_doc(self.manga_url(&manga)).await?;
            let mut updated_manga = parse_details(&doc, &base, &manga.url, &self.config)?;
            updated_manga.initialized = true;
            let html_chapters = if !fetch_chapters || self.config.use_chapter_list_api {
                None
            } else {
                Some(parse_chapters(&doc, &self.config, (self.now)())?)
            };
            (updated_manga, html_chapters)
        };
        let chapters = if !fetch_chapters {
            Vec::new()
        } else if let Some(list) = html_chapters {
            list
        } else {
            self.fetch_chapter_list_api(&manga).await?
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|m| self.manga_url(m));
        let chapter_urls = chapters.iter().map(|c| Some(self.chapter_url(c))).collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(self.chapter_url(chapter)).await?;
        parse_pages(&doc, &base, &self.config)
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
        let prefs = self.build_preferences();
        if let Some(pref) = prefs.get(position) {
            match pref {
                Preference::EditTextPreference { key, .. }
                    if key.as_deref() == Some(BASE_URL_PREF) =>
                {
                    if let PrefValue::Text(val) = value
                        && let Ok(mut guard) = self.base_url_override.lock()
                    {
                        *guard = (!val.trim().is_empty()).then_some(val);
                    }
                }
                Preference::SwitchPreference { key, .. }
                    if key.as_deref() == Some(AUTO_CHANGE_DOMAIN_PREF) =>
                {
                    if let PrefValue::Bool(val) = value
                        && let Ok(mut guard) = self.auto_change_domain.lock()
                    {
                        *guard = val;
                    }
                }
                Preference::SwitchPreference { .. }
                | Preference::CheckBoxPreference { .. }
                | Preference::EditTextPreference { .. }
                | Preference::ListPreference { .. }
                | Preference::MultiSelectListPreference { .. } => {}
            }
        }
        Ok(self.build_preferences())
    }
}
