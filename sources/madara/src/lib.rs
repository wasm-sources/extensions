pub mod sites;

mod browse;
mod date;
mod drive;
mod filter_labels;
mod html;
mod image_tiles;
mod markdown;
mod parse;
mod protector;
mod reader_checks;
mod settings;
mod site_browse;
mod site_chapters;
mod site_parse;
mod token_search;
mod toonfr_date;
#[cfg(target_arch = "wasm32")]
mod wasm;
mod wp_com;

use std::collections::VecDeque;
use std::fmt::Write;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::browse::Browse;
use crate::html::Document;
use crate::parse::GenreRoute;
use crate::settings::Settings;
use crate::sites::{ChapterMode, Quirk, RateScope, Site};

type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

struct FirstSearchPage {
    query: String,
    first_path: Option<String>,
}

pub struct Madara {
    site: Site,
    info: SourceInfo,
    net: Net,
    now: Clock,
    genres: Mutex<Option<Vec<GenreRoute>>>,
    settings: Mutex<Settings>,
    dispatches: ext_common::RateLimit,
    drive_sessions: tokio::sync::Mutex<VecDeque<(String, String)>>,
    discovered_base: tokio::sync::OnceCell<()>,
    first_search_path: Mutex<Option<FirstSearchPage>>,
    home_archive_path: Mutex<Option<String>>,
    search_token: Mutex<Option<String>>,
}

impl Madara {
    #[must_use]
    pub fn new(site: Site, net: Net, now: Clock) -> Self {
        let home = if let Some(path) = &site.home_path {
            format!("{}{path}", site.base_url)
        } else if site.quirks.contains(&Quirk::HtmlArchive) {
            site.base_url.clone()
        } else {
            format!(
                "{}/{}/?m_orderby=views",
                site.base_url, site.manga_sub_string
            )
        };
        let info = SourceInfo {
            id: site.id,
            name: site.name.clone(),
            lang: site.lang.clone(),
            display_name: format!("{} ({})", site.name, site.lang.to_uppercase()),
            base_url: Some(site.base_url.clone()),
            home_url: Some(home),
            supports_latest: site.supports_latest,
            is_configurable: site.custom_base_url
                || site.mirrors.len() > 1
                || settings::has_site_settings(&site),
        };
        Self {
            settings: Mutex::new(Settings::new(&site)),
            dispatches: ext_common::RateLimit::default(),
            drive_sessions: tokio::sync::Mutex::default(),
            discovered_base: tokio::sync::OnceCell::new(),
            first_search_path: Mutex::new(None),
            home_archive_path: Mutex::new(None),
            search_token: Mutex::new(None),
            site,
            info,
            net,
            now,
            genres: Mutex::new(None),
        }
    }

    fn base_url(&self) -> String {
        self.settings.lock().map_or_else(
            |_| self.site.base_url.clone(),
            |settings| settings.base_url.clone(),
        )
    }

    fn hide_premium(&self) -> bool {
        self.settings.lock().is_ok_and(|settings| {
            (self.site.has(Quirk::PremiumChapterPreference) && settings.hide_premium)
                || (self.site.has(Quirk::VipEarlyAccess) && !settings.show_locked)
        })
    }

    async fn send(&self, mut request: Request) -> Result<Response, SourceError> {
        if self.site.has(Quirk::WpComImageRetries) {
            request = wp_com::without_fit(request);
        }
        let original = (self.site.has(Quirk::WpComImageRetries)
            || self.site.has(Quirk::AnswerReaderChecks))
        .then(|| request.clone());
        if self.site.quirks.contains(&Quirk::RateLimited) && !matches!(self.net, Net::Tape(_)) {
            self.wait_for_slot(&request.url);
        }
        if self.site.has(Quirk::MatureCookie)
            && url(&request.url)
                .ok()
                .zip(self.base().ok())
                .is_some_and(|(url, base)| url.host_str() == base.host_str())
        {
            let show = self
                .settings
                .lock()
                .is_ok_and(|settings| settings.show_mature);
            request = request.header(
                "Cookie",
                if show {
                    "toonily-mature=1"
                } else {
                    "toonily-mature=0"
                },
            );
        }
        if self.site.has(Quirk::ClassicViewCookie)
            && url(&request.url)
                .ok()
                .zip(self.base().ok())
                .is_some_and(|(url, base)| url.host_str() == base.host_str())
        {
            request = request.header("Cookie", "mtp_view=classic");
        }
        if self.site.has(Quirk::SmallerProxyImage) {
            request = request.header("Accept", "image/webp,*/*");
        }
        let response = self.net.send(request).await?;
        let response = match original {
            Some(original) => self.after_send(&original, response).await?,
            None => response,
        };
        if self.site.has(Quirk::NoticeForLoginRequired)
            && let Ok(url) = url(&response.url)
        {
            if url.path() == "/giris-uyari/" {
                return Err(error("WebView'de oturum a\u{e7}arak eri\u{15f}in"));
            }
            if url.path().ends_with("/wp-login.php")
                || url
                    .query_pairs()
                    .any(|(key, _)| key == "password-protected")
            {
                return Err(error(
                    "Autentique-se atrav\u{e9}s da WebView e tente novamente.",
                ));
            }
        }
        Ok(response)
    }

    async fn after_send(
        &self,
        request: &Request,
        response: Response,
    ) -> Result<Response, SourceError> {
        let response = if self.site.has(Quirk::WpComImageRetries) {
            self.retry_wp_com(request, response).await?
        } else {
            response
        };
        if self.site.has(Quirk::AnswerReaderChecks) {
            return self.answer_reader_checks(request, response).await;
        }
        Ok(response)
    }

    async fn fetch_chapter_response(&self, chapter_url: &str) -> Result<Response, SourceError> {
        let response = if self.site.quirks.contains(&Quirk::PostVerifiedChapter) {
            let mut form = Form::new();
            form.add("verified", "1");
            self.send(
                Request::post(chapter_url, form.0.into_bytes())
                    .header("Content-Type", "application/x-www-form-urlencoded"),
            )
            .await?
            .success()?
        } else if self.site.has(Quirk::MhclMathUnlock) {
            self.fetch_mhcl_unlocked(chapter_url).await?
        } else {
            self.send(Request::get(chapter_url)).await?.success()?
        };
        if self.site.has(Quirk::ProgressiveReaderFallback) {
            return self
                .resolve_progressive_fallback(chapter_url, response)
                .await;
        }
        Ok(response)
    }

    async fn fetch_mhcl_unlocked(&self, chapter_url: &str) -> Result<Response, SourceError> {
        let response = self.send(Request::get(chapter_url)).await?;
        let unlock_form = {
            let doc = self.document(&response)?;
            extract_mhcl_form(&doc)
        };
        let Some(form) = unlock_form else {
            return response.success();
        };
        self.send(
            Request::post(chapter_url, form.0.into_bytes())
                .header("Content-Type", "application/x-www-form-urlencoded")
                .header("Referer", chapter_url),
        )
        .await?
        .success()
    }

    async fn resolve_progressive_fallback(
        &self,
        chapter_url: &str,
        response: Response,
    ) -> Result<Response, SourceError> {
        let fallback_req = {
            let doc = self.document(&response)?;
            extract_progressive_fallback(&doc)?
        };
        let Some((endpoint, body)) = fallback_req else {
            return Ok(response);
        };
        let target_endpoint = self.on_site_url(&endpoint)?;
        let fallback_resp = self
            .send(
                Request::post(target_endpoint.to_string(), body)
                    .header("Content-Type", "application/json; charset=utf-8")
                    .header("Referer", chapter_url)
                    .header("X-Requested-With", "XMLHttpRequest"),
            )
            .await?
            .success()?;
        let parsed: serde_json::Value = serde_json::from_str(&fallback_resp.text())
            .map_err(|err| error(format!("invalid fallback json: {err}")))?;
        let next_url = parsed
            .get("url")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| error("missing fallback url"))?;
        let target = self.on_site_url(next_url)?;
        self.send(Request::get(target.to_string()).header("Referer", chapter_url))
            .await?
            .success()
    }

    fn on_site_url(&self, raw: &str) -> Result<Url, SourceError> {
        let site = self.base()?;
        let target = site
            .join(raw)
            .map_err(|err| error(format!("invalid fallback url {raw}: {err}")))?;
        let mut out = site;
        out.set_path(target.path());
        out.set_query(target.query());
        Ok(out)
    }

    fn wait_for_slot(&self, request_url: &str) {
        let Some(rate) = self
            .site
            .rate_limit
            .filter(|rate| rate.permits > 0 && rate.seconds > 0)
        else {
            return;
        };
        let Ok(url) = url(request_url) else {
            return;
        };
        let applies = match rate.scope {
            RateScope::All => true,
            RateScope::ExcludeUploads => !url.path().starts_with("/wp-content/uploads/"),
            RateScope::SameHost => self
                .base()
                .is_ok_and(|base| base.host_str() == url.host_str()),
        };
        if !applies {
            return;
        }
        self.dispatches.wait(rate.permits, rate.seconds);
    }

    fn base(&self) -> Result<Url, SourceError> {
        url(&self.base_url())
    }

    fn resolve(&self, path: &str) -> Result<Url, SourceError> {
        self.base()?
            .join(path)
            .map_err(|err| error(err.to_string()))
    }

    async fn archive_root(&self) -> Result<String, SourceError> {
        Ok(format!("{}{}", self.base_url(), self.archive_path().await?))
    }

    async fn archive_path(&self) -> Result<String, SourceError> {
        if !self.site.archive_path_from_home {
            return Ok(format!("/{}/", self.site.manga_sub_string));
        }
        if let Some(path) = self
            .home_archive_path
            .lock()
            .ok()
            .and_then(|cached| cached.clone())
        {
            return Ok(path);
        }
        let home = self.get_doc(self.base()?.to_string()).await?;
        let link = home
            .all(&self.site.archive_selector)
            .into_iter()
            .find_map(|item| {
                home.inside(item, &self.site.archive_url_selector)
                    .and_then(|link| home.url(link, "href"))
            });
        let segment = link
            .as_ref()
            .and_then(Url::path_segments)
            .and_then(|mut segments| segments.next())
            .ok_or_else(|| error("Couldn't find the series list on the site's home page"))?;
        let path = format!("/{segment}/");
        if let Ok(mut cached) = self.home_archive_path.lock() {
            *cached = Some(path.clone());
        }
        Ok(path)
    }

    fn admin_ajax(&self) -> String {
        format!("{}/wp-admin/admin-ajax.php", self.base_url())
    }

    async fn get_doc(&self, url: String) -> Result<Document, SourceError> {
        self.document(&self.send(Request::get(url)).await?.success()?)
    }

    async fn post_doc(
        &self,
        url: String,
        form: Form,
        referer: Option<&str>,
    ) -> Result<Document, SourceError> {
        self.document(&self.post(url, form, referer).await?.success()?)
    }

    async fn post(
        &self,
        url: String,
        form: Form,
        referer: Option<&str>,
    ) -> Result<Response, SourceError> {
        let mut request = Request::post(url, form.0.into_bytes())
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("X-Requested-With", "XMLHttpRequest");
        if let Some(referer) = referer {
            request = request.header("Referer", self.resolve(referer)?.as_str());
        }
        self.send(request).await
    }

    fn document(&self, response: &Response) -> Result<Document, SourceError> {
        Ok(parse::document(
            &response.text(),
            url(&response.url)?,
            &self.site,
        ))
    }

    fn post_url(&self, id: &str) -> Result<Url, SourceError> {
        let mut url = url(&format!("{}/", self.base_url()))?;
        let mut query = Form::new();
        query.add("post_type", "wp-manga");
        query.add("p", id);
        url.set_query(Some(query.as_str()));
        Ok(url)
    }

    fn under_home_archive_path(&self, path: &str) -> String {
        let Some(archive_path) = self
            .home_archive_path
            .lock()
            .ok()
            .and_then(|cached| cached.clone())
        else {
            return path.to_owned();
        };
        let segment = archive_path.trim_matches('/');
        if segment.is_empty() {
            return path.to_owned();
        }
        first_segment_replaced(path, segment)
    }

    fn normalize_comic_path(&self, value: &str) -> String {
        if !self.site.has(Quirk::ComicToMangaPath) {
            return value.to_owned();
        }
        if let Some(rest) = value.strip_prefix("/comic/") {
            return format!("/manga/{rest}");
        }
        if let Some(rest) = value.strip_prefix("https://")
            && let Some(slash) = rest.find('/')
            && let Some(after) = rest[slash..].strip_prefix("/comic/")
        {
            return format!("https://{}/manga/{after}", &rest[..slash]);
        }
        value.to_owned()
    }

    fn stored_path(&self, manga: &SManga) -> Option<String> {
        let raw =
            manga_path(manga).or_else(|| (!numeric(&manga.url)).then_some(manga.url.as_str()))?;
        let adjusted = self.under_home_archive_path(raw);
        Some(self.normalize_comic_path(&adjusted))
    }

    fn manga_url(&self, manga: &SManga) -> Result<Url, SourceError> {
        if let Some(path) = self.stored_path(manga)
            && let Ok(url) = self.resolve(&path)
        {
            return Ok(url);
        }
        self.post_url(manga_id(manga).unwrap_or(&manga.url))
    }

    fn chapter_url(&self, chapter: &SChapter) -> Result<String, SourceError> {
        if chapter.url.starts_with('/') && self.site.quirks.contains(&Quirk::FullChapterPath) {
            return Ok(format!("{}{}", self.base_url(), chapter.url));
        }
        if chapter.url.contains('/') {
            return Err(error("Refresh the chapter list."));
        }
        if self.site.has(Quirk::StandaloneChapterSlugs) {
            return Ok(format!(
                "{}/{}/{}/",
                self.base_url(),
                self.site.manga_sub_string,
                chapter.url
            ));
        }
        let path = chapter
            .memo
            .get("mangaPath")
            .and_then(Value::as_str)
            .ok_or_else(|| error("Refresh the chapter list."))?;
        let path = self.under_home_archive_path(path);
        let path = self.normalize_comic_path(&path);
        let base = if self.site.has(Quirk::LocalizedArchivePath) {
            self.base()?.origin().ascii_serialization()
        } else {
            self.base_url()
        };
        let prefix = if self.site.has(Quirk::PrependChapterDirectory) {
            "/manga"
        } else {
            ""
        };
        Ok(format!(
            "{base}{prefix}{}/{}/",
            path.trim_end_matches('/'),
            chapter.url
        ))
    }

    async fn details_response(&self, manga: &SManga) -> Result<Response, SourceError> {
        let mut id = manga_id(manga).map(str::to_owned);
        if let Some(path) = self.stored_path(manga) {
            let requested = self.resolve(&path)?.to_string();
            let response = self.send(Request::get(&requested)).await?;
            if (200..300).contains(&response.code)
                && (response.url == requested || !self.site.supports_post_id)
            {
                return Ok(response);
            }
            if let Ok(mut cached) = self.home_archive_path.lock() {
                *cached = None;
            }
            if id.is_none() {
                id = parse::manga_id(&self.document(&response)?, &self.site);
            }
        }
        let id = id.ok_or_else(|| error("Missing Madara post ID from redirection"))?;
        self.send(Request::get(self.post_url(&id)?.to_string()))
            .await?
            .success()
    }

    async fn details_document(&self, manga: &SManga) -> Result<Document, SourceError> {
        let response = self.details_response(manga).await?;
        self.track_view(&response).await;
        self.document(&response)
    }

    async fn manga_at(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let Some(url) = self.series_deeplink(url)? else {
            return Ok(None);
        };
        if url.host_str() != self.base()?.host_str() {
            return Ok(None);
        }
        let (details, series) = {
            let doc = self.get_doc(url.to_string()).await?;
            if doc.first("body.reading-manga").is_none() {
                (self.manga_from_document(&doc)?, None)
            } else {
                (None, parse::manga_id(&doc, &self.site))
            }
        };
        if details.is_some() {
            return self.enrich_deeplink(details).await;
        }
        let Some(series) = series else {
            return Ok(None);
        };
        let request =
            Request::get(self.post_url(&series)?.to_string()).header("Referer", url.as_str());
        let response = self.send(request).await?.success()?;
        self.manga_from_document(&self.document(&response)?)
    }

    async fn enrich_deeplink(
        &self,
        mut details: Option<SManga>,
    ) -> Result<Option<SManga>, SourceError> {
        if self.site.has(Quirk::VipEarlyAccess)
            && let Some(manga) = details.as_mut()
        {
            let original = manga.clone();
            self.fill_card_metadata(manga, &original).await?;
        }
        Ok(details)
    }

    fn series_deeplink(&self, original: &Url) -> Result<Option<Url>, SourceError> {
        let mut url = original.clone();
        if !self.site.has(Quirk::NormalizeChapterDeeplink) {
            return Ok(Some(url));
        }
        let base = self.base()?;
        let normalize_host = |host: &str| host.strip_prefix("www.").unwrap_or(host).to_owned();
        let share_alias = self.site.has(Quirk::LocalizedArchivePath)
            || self.site.has(Quirk::LanguageArchiveFilters);
        if url.host_str() != base.host_str() {
            if !share_alias
                || url.host_str().map(normalize_host) != base.host_str().map(normalize_host)
            {
                return Ok(None);
            }
            url.set_host(base.host_str())
                .map_err(|err| error(err.to_string()))?;
        }
        let segments = original
            .path_segments()
            .map_or_default(|parts| parts.filter(|part| !part.is_empty()).collect::<Vec<_>>());
        let start = usize::from(self.site.has(Quirk::LocalizedArchivePath));
        if start == 1 && segments.first().copied() != Some(self.site.lang.as_str()) {
            return Ok(None);
        }
        let series_dir = if self.site.has(Quirk::WorkCatalogueFilters) {
            "manga"
        } else {
            self.site.manga_sub_string.as_str()
        };
        let series =
            segments.get(start).copied() == Some(series_dir) && segments.get(start + 1).is_some();
        if !series {
            return Ok((!share_alias && !self.site.has(Quirk::VipEarlyAccess)).then_some(url));
        }
        if segments.len() > start + 2 {
            let path = format!(
                "/{}{}",
                segments
                    .get(..start + 2)
                    .ok_or(SourceError::NotFound)?
                    .join("/"),
                if self.site.has(Quirk::HighlightSynopsis) {
                    ""
                } else {
                    "/"
                }
            );
            url.set_path(&path);
            url.set_query(None);
        }
        Ok(Some(url))
    }

    async fn refresh_base(&self) {
        if !self.site.has(Quirk::DiscoverRedirectedBase) {
            return;
        }
        self.discovered_base
            .get_or_init(|| async {
                let previous = self.base_url();
                if let Ok(response) = self
                    .net
                    .send(Request::get(format!("{previous}/")))
                    .await
                    .and_then(Response::success)
                    && let Ok(url) = url(&response.url)
                    && let Ok(mut settings) = self.settings.lock()
                    && settings.base_url == previous
                {
                    settings.base_url = url.origin().ascii_serialization();
                }
            })
            .await;
    }

    fn manga_from_document(&self, doc: &Document) -> Result<Option<SManga>, SourceError> {
        if doc
            .first(&self.site.manga_details_selector_title)
            .map(html::own_text)
            .is_none_or(|title| title.trim().is_empty())
        {
            return Ok(None);
        }
        let id = if self.site.supports_post_id {
            let Some(id) = parse::manga_id(doc, &self.site) else {
                return Ok(None);
            };
            id
        } else {
            String::new()
        };
        parse::details(doc, &self.site, &id, None).map(Some)
    }

    async fn fetch_chapters(&self, path: &str, id: &str) -> Result<Vec<SChapter>, SourceError> {
        let mut form = Form::new();
        let endpoint = match self.site.chapter_mode {
            ChapterMode::MangaPage => {
                return Err(error("Manga page is required for this chapter mode"));
            }
            ChapterMode::AdminAjax => {
                form.add("action", "manga_get_chapters");
                form.add("manga", id);
                self.admin_ajax()
            }
            ChapterMode::MangaAjax => self.chapter_ajax(path),
            ChapterMode::MangaAjaxPaginated => return self.paginated_chapters(path).await,
            ChapterMode::MangaAjaxQuery => {
                let slug = path
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or_default();
                form.add("manga-core", slug);
                form.add("manga_ajax", "1");
                form.add("maction", "get_chapters");
                format!("{}/index.php", self.base_url())
            }
        };
        let doc = self.post_doc(endpoint, form, Some(path)).await?;
        Ok(parse::chapters(
            &doc,
            &self.site,
            path,
            (self.now)(),
            self.hide_premium(),
        ))
    }

    fn chapter_ajax(&self, path: &str) -> String {
        format!(
            "{}{}/ajax/chapters/",
            self.base_url(),
            path.trim_end_matches('/')
        )
    }

    async fn paginated_chapters(&self, path: &str) -> Result<Vec<SChapter>, SourceError> {
        let mut result: Vec<SChapter> = Vec::new();
        let mut page = 1;
        loop {
            let endpoint = format!(
                "{}?{}={page}",
                self.chapter_ajax(path),
                self.site.chapter_ajax_paginated_param
            );
            let response = self.post(endpoint, Form::new(), Some(path)).await?;
            if response.code == 404 {
                break;
            }
            let doc = self.document(&response.success()?)?;
            let chapters =
                parse::chapters(&doc, &self.site, path, (self.now)(), self.hide_premium());
            if chapters.is_empty()
                || chapters.last().map(|chapter| &chapter.url)
                    == result.last().map(|chapter| &chapter.url)
            {
                break;
            }
            result.extend(chapters);
            page += 1;
        }
        Ok(result)
    }

    async fn update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if self.site.has(Quirk::MatureCookie) && manga.url.contains("/webtoon/") {
            manga.url = manga
                .url
                .replace("/webtoon/", &format!("/{}/", self.site.manga_sub_string));
        }
        if !fetch_details && !fetch_chapters {
            return Err(error("Nothing to fetch"));
        }
        if self.site.has(Quirk::ReadMoreChapters) || self.site.has(Quirk::NonceChapterRows) {
            return self
                .special_update(manga, chapters, fetch_details, fetch_chapters)
                .await;
        }
        let id = if self.site.supports_post_id {
            manga_id(&manga)
        } else {
            Some("")
        };
        if fetch_chapters
            && self.site.chapter_mode != ChapterMode::MangaPage
            && let (Some(path), Some(id)) = (manga_path(&manga), id)
        {
            if !fetch_details {
                let chapters = self.fetch_chapters(path, id).await?;
                return Ok(MangaUpdate {
                    manga,
                    chapters,
                    related: None,
                });
            }
            let details = async {
                let doc = self.details_document(&manga).await?;
                parse::details(&doc, &self.site, id, Some(&manga.url))
            };
            let (manga, chapters) = tokio::join!(details, self.fetch_chapters(path, id));
            return Ok(MangaUpdate {
                manga: manga?,
                chapters: chapters?,
                related: None,
            });
        }
        let (mut resolved, path, id, chapters) = {
            let doc = self.details_document(&manga).await?;
            let id = id
                .map(str::to_owned)
                .or_else(|| parse::manga_id(&doc, &self.site))
                .ok_or_else(|| error("Missing Madara post ID"))?;
            let path = doc.location.path().to_owned();
            let manga = parse::details(&doc, &self.site, &id, Some(&manga.url))?;
            let chapters = if fetch_chapters && self.site.chapter_mode == ChapterMode::MangaPage {
                parse::chapters(&doc, &self.site, &path, (self.now)(), self.hide_premium())
            } else {
                chapters
            };
            (manga, path, id, chapters)
        };
        let chapters = if fetch_chapters && self.site.chapter_mode != ChapterMode::MangaPage {
            self.fetch_chapters(&path, &id).await?
        } else {
            chapters
        };
        if !fetch_details {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        if self.site.has(Quirk::VipEarlyAccess) {
            self.fill_card_metadata(&mut resolved, &manga).await?;
        }
        Ok(MangaUpdate {
            manga: resolved,
            chapters,
            related: None,
        })
    }

    async fn track_view(&self, response: &Response) {
        if !self.site.send_view_count {
            return;
        }
        let Some(data) = self.document(response).ok().and_then(|doc| {
            let script = doc
                .first("script#wp-manga-js-extra")?
                .text()
                .collect::<String>();
            let (_, data) = script.split_once("var manga = ")?;
            serde_json::from_str::<ViewData>(data.rsplit_once(';').map_or(data, |(json, _)| json))
                .ok()
        }) else {
            return;
        };
        if data.enable_manga_view.as_deref() != Some("1") {
            return;
        }
        let Some(id) = data.manga_id.filter(|id| !id.trim().is_empty()) else {
            return;
        };
        let mut form = Form::new();
        form.add("action", "manga_views");
        form.add("manga", id);
        if let Some(chapter) = data.chapter_slug {
            form.add("chapter", chapter);
        }
        if let Some(nonce) = data.nonce.filter(|nonce| !nonce.trim().is_empty()) {
            form.add("nonce", nonce);
        }
        let _preload = self
            .post(self.admin_ajax(), form, Some(&response.url))
            .await;
    }
}

#[derive(Deserialize)]
struct ViewData {
    enable_manga_view: Option<String>,
    manga_id: Option<String>,
    chapter_slug: Option<String>,
    nonce: Option<String>,
}

#[async_trait]
impl Source for Madara {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        self.refresh_base().await;
        Ok(self.build_filters().await)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        self.settings
            .lock()
            .map(|settings| settings.preferences(&self.site))
            .map_err(|_error| error("Preferences unavailable"))
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        let mut settings = self
            .settings
            .lock()
            .map_err(|_error| error("Preferences unavailable"))?;
        let previous_url = settings.base_url.clone();
        settings.set(&self.site, position, value);
        if settings.base_url != previous_url
            && let Ok(mut genres) = self.genres.lock()
        {
            *genres = None;
        }
        Ok(settings.preferences(&self.site))
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.refresh_base().await;
        let mut result = self.browse(page, Browse::Popular, "", &[]).await?;
        self.clean_list_titles(&mut result);
        Ok(result)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.refresh_base().await;
        let mut result = self.browse(page, Browse::Latest, "", &[]).await?;
        self.clean_list_titles(&mut result);
        Ok(result)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.refresh_base().await;
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "https" | "http")
        {
            if let Some(page) = self.taxonomy_deeplink(&url, page).await? {
                return Ok(page);
            }
            return Ok(MangasPage {
                mangas: self.manga_at(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        if self.site.has(Quirk::TokenSearch) && !query.trim().is_empty() {
            return self.token_search(page, query).await;
        }
        let mut result = self.browse(page, Browse::Search, query, filters).await?;
        self.clean_list_titles(&mut result);
        Ok(result)
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.refresh_base().await;
        if self.site.archive_path_from_home {
            let _preload = self.archive_path().await;
        }
        if self.site.has(Quirk::ComicToMangaPath)
            && let Some(path) = manga_path(&manga)
                .or_else(|| (!numeric(&manga.url)).then_some(manga.url.as_str()))
                .map(|p| self.normalize_comic_path(p))
        {
            manga.memo.insert("path".to_owned(), Value::String(path));
        }
        let mut update = self
            .update(manga, chapters, fetch_details, fetch_chapters)
            .await?;
        if let Ok(settings) = self.settings.lock() {
            settings.clean_title(&mut update.manga, &self.site, false);
            settings.filter_chapters(&mut update.chapters, &self.site);
        }
        Ok(update)
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga = manga
            .and_then(|manga| self.manga_url(manga).ok())
            .map(Into::into);
        let chapters = chapters
            .iter()
            .map(|chapter| self.chapter_url(chapter).ok())
            .collect();
        Ok((manga, chapters))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.refresh_base().await;
        if self.site.archive_path_from_home {
            let _preload = self.archive_path().await;
        }
        let chapter_url = self.chapter_url(chapter)?;
        let response = self.fetch_chapter_response(&chapter_url).await?;
        if self.site.has(Quirk::DriveReader) {
            let files = {
                let doc = self.document(&response)?;
                let pages = parse::pages(&doc, &self.site)?;
                if !pages.is_empty() {
                    return Ok(pages);
                }
                let files = drive::find_files(&doc);
                if files.is_empty() {
                    return drive::protected_pages(&doc);
                }
                files
            };
            return self.drive_pages(files, &chapter_url).await;
        }
        let single = self.document(&response)?.first("#single-pager").is_some();
        let response = if single {
            let mut url = url(&chapter_url)?;
            url.query_pairs_mut().append_pair("style", "list");
            self.send(Request::get(url.to_string())).await?.success()?
        } else {
            response
        };
        self.track_view(&response).await;
        parse::pages(&self.document(&response)?, &self.site)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let image = self.image_url(page).await?;
        let tiles = if self.site.has(Quirk::PackedImageTiles) {
            image_tiles::tiles_from_url(&image)?
        } else if self.site.has(Quirk::SovleImageTiles) {
            image_tiles::sovle_tiles(&image)?.map(|tiles| (image.as_str(), tiles))
        } else {
            None
        };
        let image = tiles.as_ref().map_or(image.as_str(), |(url, _)| *url);
        let mut request = Request::get(image).header("Referer", &page.url);
        if self.site.quirks.contains(&Quirk::WordPressImageUserAgent)
            && url(image).is_ok_and(|url| {
                url.host_str()
                    .is_some_and(|host| host.ends_with(".wordpress.com"))
            })
        {
            request = request.header("User-Agent", "Mozilla/5.0");
        }
        let response = self.fetch_reader_image(request).await?.success()?;
        let response = match tiles {
            Some((_, tiles)) => image_tiles::descramble(response, &tiles)?,
            None => response,
        };
        if let Some(progress) = progress {
            let _progress_sent = progress.send(100).await;
        }
        Ok(response.into_fetched())
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .fetch_reader_image(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn first_segment_replaced(path: &str, segment: &str) -> String {
    let rest = path.trim_start_matches('/');
    match rest.split_once('/') {
        Some((_, tail)) if !tail.is_empty() => format!("/{segment}/{tail}"),
        _ => format!("/{segment}"),
    }
}

fn url(value: &str) -> Result<Url, SourceError> {
    Url::parse(value).map_err(|err| error(err.to_string()))
}

fn error(message: impl Into<String>) -> SourceError {
    SourceError::Other(message.into())
}

fn numeric(value: &str) -> bool {
    value.chars().all(char::is_numeric)
}

fn manga_id(manga: &SManga) -> Option<&str> {
    if numeric(&manga.url) {
        Some(&manga.url)
    } else {
        manga.memo.get("id").and_then(Value::as_str)
    }
}

fn manga_path(manga: &SManga) -> Option<&str> {
    manga
        .memo
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| *path != "/")
}

struct Form(String);

impl Form {
    fn new() -> Self {
        Self(String::new())
    }
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    fn as_str(&self) -> &str {
        &self.0
    }

    fn add(&mut self, name: &str, value: impl AsRef<str>) {
        if !self.0.is_empty() {
            self.0.push('&');
        }
        form_escape(&mut self.0, name);
        self.0.push('=');
        form_escape(&mut self.0, value.as_ref());
    }
}

fn form_escape(out: &mut String, input: &str) {
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._*".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
}

fn extract_mhcl_form(doc: &Document) -> Option<Form> {
    let form_el = doc.first(".mhcl-lock-box form")?;
    let desc = doc
        .first(".mhcl-lock-description")?
        .text()
        .collect::<String>();
    let re = regex::Regex::new(r"(\d+)\s*\+\s*(\d+)").ok()?;
    let caps = re.captures(&desc)?;
    let a: i64 = caps.get(1)?.as_str().parse().ok()?;
    let b: i64 = caps.get(2)?.as_str().parse().ok()?;
    let mut form = Form::new();
    if let Ok(sel) = scraper::Selector::parse("input[type=hidden]") {
        for input in form_el.select(&sel) {
            if let Some(name) = input.attr("name") {
                form.add(name, input.attr("value").unwrap_or_default());
            }
        }
    }
    form.add("mhcl_password", (a + b).to_string());
    Some(form)
}

fn extract_progressive_fallback(doc: &Document) -> Result<Option<(String, Vec<u8>)>, SourceError> {
    let Some(reader) = doc.first("[data-reader-progressive]") else {
        return Ok(None);
    };
    let chapter_id: i64 = reader
        .attr("data-fallback-chapter-id")
        .unwrap_or_default()
        .parse()
        .map_err(|err| error(format!("invalid data-fallback-chapter-id: {err}")))?;
    let generation = reader.attr("data-generation").unwrap_or_default();
    let grant = reader.attr("data-fallback-grant").unwrap_or_default();
    let endpoint = reader
        .attr("data-fallback-endpoint")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| error("missing data-fallback-endpoint"))?
        .to_owned();
    let payload = serde_json::json!({
        "schema": "manga-reader-fallback/v1",
        "chapterId": chapter_id,
        "generation": generation,
        "grant": grant,
        "reason": "reader_fallback",
    });
    let body = serde_json::to_vec(&payload)
        .map_err(|err| error(format!("failed to encode fallback payload: {err}")))?;
    Ok(Some((endpoint, body)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn okhttp_form_preserves_order_and_escapes_values() {
        let mut form = Form::new();
        form.add("vars[s]", "a b+c~*");
        form.add("page", "0");
        assert_eq!(form.as_str(), "vars%5Bs%5D=a%20b%2Bc%7E*&page=0");
    }
}
