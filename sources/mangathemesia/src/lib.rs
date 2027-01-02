mod date;
mod filters;
mod goonscans;
mod hijala;
mod html;
mod lagoonscans;
mod lector;
mod mangatv;
mod parse;
mod preferences;
pub mod sites;
mod variants;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::Net;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, Request,
    Response, SChapter, SManga, Source, SourceError, SourceInfo,
};
use scraper::Html;
use tokio::sync::{OnceCell, mpsc::Sender};
use url::Url;

use crate::filters::Genres;
use crate::html::{abs, doc_base, error, first, select};
use crate::parse::{parse_details, parse_list, parse_pages, post_id};
use crate::sites::{Quirk, Site};

type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

struct Document {
    html: Html,
    location: Url,
    base: Url,
}

impl Document {
    fn new(response: &Response) -> Result<Self, SourceError> {
        let html = Html::parse_document(&response.text());
        let location = Url::parse(&response.url).map_err(|err| error(err.to_string()))?;
        let base = doc_base(&html, &location)?;
        Ok(Self {
            html,
            location,
            base,
        })
    }
}

struct ReaderImages {
    chapter: String,
    urls: Vec<Url>,
}

struct Cached<T> {
    data: T,
    loaded_at: i64,
}

#[derive(Default)]
struct Preferences {
    custom_base: Option<String>,
    dynamic_urls: Option<bool>,
    hide_paid: Option<bool>,
    show_script_locked: bool,
}

pub struct MangaThemesia {
    site: Site,
    net: Net,
    now: Clock,
    info: SourceInfo,
    genres: Mutex<Option<Cached<Genres>>>,
    slugs: Mutex<Option<Cached<HashMap<String, String>>>>,
    prefs: Mutex<Preferences>,
    discovered_base: OnceCell<Option<String>>,
    refreshed_images: tokio::sync::Mutex<Option<Cached<ReaderImages>>>,
}

impl MangaThemesia {
    #[must_use]
    pub fn new(site: Site, net: Net, now: Clock) -> Self {
        let is_configurable =
            site.custom_base_url || site.has(Quirk::VariableSlug) || site.has_paid_chapters();
        let info = SourceInfo {
            id: site.id,
            name: site.name.clone(),
            lang: site.lang.clone(),
            supports_latest: site.supports_latest,
            is_configurable,
            display_name: format!("{} ({})", site.name, site.lang.to_uppercase()),
            base_url: Some(site.base_url.clone()),
            home_url: Some(site.base_url.clone()),
        };
        Self {
            site,
            net,
            now,
            info,
            genres: Mutex::new(None),
            slugs: Mutex::new(None),
            prefs: Mutex::default(),
            discovered_base: OnceCell::new(),
            refreshed_images: tokio::sync::Mutex::new(None),
        }
    }

    fn base_url(&self) -> String {
        self.prefs
            .lock()
            .ok()
            .and_then(|prefs| prefs.custom_base.clone())
            .or_else(|| self.discovered_base.get().and_then(Clone::clone))
            .unwrap_or_else(|| self.site.base_url.clone())
    }

    fn dynamic_urls(&self) -> bool {
        self.site.has(Quirk::VariableSlug)
            && self
                .prefs
                .lock()
                .map_or(true, |prefs| prefs.dynamic_urls.unwrap_or(true))
    }

    fn hide_paid(&self) -> bool {
        self.prefs
            .lock()
            .map_or(true, |prefs| prefs.hide_paid.unwrap_or(true))
    }

    fn manga_url(&self, manga: &SManga) -> String {
        let base_url = self.base_url();
        if !self.dynamic_urls() {
            return format!("{base_url}{}", manga.url);
        }
        let slug = permanent_slug(manga.url.split('#').next().unwrap_or_default());
        let random_slug = self
            .slugs
            .lock()
            .ok()
            .and_then(|cache| cache.as_ref()?.data.get(slug).cloned());
        format!(
            "{base_url}{}/{}/",
            self.site.manga_url_directory,
            random_slug.as_deref().unwrap_or(slug)
        )
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.base_url(), chapter.url)
    }

    fn list_url(
        &self,
        page: i32,
        query: &str,
        order: Option<&str>,
        changes: &[FilterChange],
        genres: &Genres,
    ) -> Result<String, SourceError> {
        if self.site.has(Quirk::CatalogQuerySearch) {
            return Ok(mangatv::search_url(
                &self.base_url(),
                &self.site.manga_url_directory,
                page,
                query,
                order,
                changes,
                genres,
            ));
        }
        if self.site.has(Quirk::RootQuerySearch)
            && order.is_none()
            && !query.is_empty()
            && changes.is_empty()
        {
            return Ok(format!(
                "{}/page/{page}/?s={}",
                self.base_url(),
                query_component(query)
            ));
        }
        if let Some(url) = self.special_list_url(page, query, order, changes, genres)? {
            return Ok(url);
        }
        let base = self.base_url();
        let site = &self.site;
        let advanced = site.has(Quirk::AdvancedSearch);
        let sushi = site.has(Quirk::SushiSearch) && order.is_none();
        let mut url = Url::parse(&base).map_err(|err| error(err.to_string()))?;
        let page = page.to_string();
        let project = filters::project(site, changes, genres);
        let directory = if advanced {
            "advanced-search"
        } else {
            site.manga_url_directory.trim_start_matches('/')
        };
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|()| error("cannot extend site URL"))?;
            path.pop_if_empty();
            let root_query = site.has(Quirk::RootTextQuerySearch) && !query.is_empty();
            if sushi {
                path.extend(["page", &page]);
            } else if !root_query {
                path.push(directory);
            }
            if project {
                path.clear()
                    .push(site.project_page_string.trim_start_matches('/'));
            }
            path.push("");
        }
        let mut pairs = Vec::new();
        if advanced || sushi || !query.is_empty() || site.has(Quirk::CatalogQuerySearch) {
            let key = if advanced {
                "name"
            } else if sushi
                || site.has(Quirk::RootTextQuerySearch)
                || site.has(Quirk::CatalogQuerySearch)
            {
                "s"
            } else {
                "title"
            };
            pairs.push((key.to_owned(), query.to_owned()));
        }
        if !sushi {
            pairs.push(("page".to_owned(), page));
        }
        if site.has(Quirk::MiauScan) && site.lang == "pt-BR" {
            pairs.push(("genre[]".to_owned(), "307".to_owned()));
        }
        if let Some(order) = order {
            let (key, value) = if advanced {
                (
                    "sort",
                    if order == "popular" {
                        "rating"
                    } else {
                        "latest"
                    },
                )
            } else {
                ("order", order)
            };
            pairs.push((key.to_owned(), value.to_owned()));
        } else {
            pairs.extend(filters::pairs(site, changes, genres));
        }
        let encoded = pairs
            .iter()
            .map(|(key, value)| format!("{}={}", query_component(key), query_component(value)))
            .collect::<Vec<_>>()
            .join("&");
        url.set_query(Some(&encoded));
        Ok(url.into())
    }

    async fn send(&self, mut request: Request) -> Result<Response, SourceError> {
        if let Some(agent) = &self.site.user_agent {
            request = request.header("User-Agent", agent);
        }
        if !self.site.has(Quirk::NoReferer)
            && !request
                .headers
                .iter()
                .any(|(key, _)| key.eq_ignore_ascii_case("referer"))
        {
            request = request.header("Referer", format!("{}/", self.base_url()));
        }
        let challenge_check = self.site.has(Quirk::SucuriChallengeError)
            && variants::same_host(&request.url, &self.base_url());
        let mut response = self.net.send(request).await?;
        if challenge_check
            && variants::response_header(&response, "x-sucuri-id").is_some()
            && variants::response_header(&response, "x-sucuri-cache").is_none_or(str::is_empty)
        {
            return Err(error(
                "Situs yang dilindungi - Buka di WebView untuk mencoba membuka blokir.",
            ));
        }
        if self.site.has(Quirk::OctetStreamJpeg) && (200..300).contains(&response.code) {
            for (key, value) in &mut response.headers {
                if key.eq_ignore_ascii_case("content-type") && value == "application/octet-stream" {
                    "image/jpeg".clone_into(value);
                }
            }
        }
        response.success()
    }

    async fn get_doc(&self, url: String) -> Result<Document, SourceError> {
        let response = self
            .send(
                Request::get(url)
                    .header("Sec-Fetch-Dest", "document")
                    .header("Sec-Fetch-Mode", "navigate"),
            )
            .await?;
        Document::new(&response)
    }

    async fn fetch_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let doc = self.get_doc(url).await?;
        let mut page = parse_list(&doc.html, &doc.base, &self.site)?;
        if self.dynamic_urls() {
            for manga in &mut page.mangas {
                manga.url = format!(
                    "{}/{}/",
                    self.site.manga_url_directory,
                    permanent_slug(&manga.url)
                );
            }
        }
        Ok(page)
    }

    async fn fetch_browse(&self, page: i32, order: &str) -> Result<MangasPage, SourceError> {
        let url = self.list_url(page, "", Some(order), &[], &Vec::new())?;
        self.fetch_list(url).await
    }

    async fn send_view(&self, post: Option<&str>) {
        if self.site.send_view_count
            && let Some(post) = post.filter(|value| !value.is_empty())
        {
            let request = form_post(
                format!("{}/wp-admin/admin-ajax.php", self.base_url()),
                &[("action", "dynamic_view_ajax"), ("post_id", post)],
            );
            let _response = self.send(request).await;
        }
    }

    async fn by_url(&self, mut url: Url) -> Result<MangasPage, SourceError> {
        if self.site.has(Quirk::LectorHentaiListing) {
            return lector::by_url(self, &url).await;
        }
        if self.site.has(Quirk::LetheScans) {
            let base = Url::parse(&self.base_url()).map_err(|err| error(err.to_string()))?;
            if url.host_str() != base.host_str() {
                return Ok(MangasPage::default());
            }
            if url.path_segments().and_then(|mut s| s.next()) != Some("manga") {
                let target = {
                    let doc = self.get_doc(url.into()).await?;
                    first(
                        doc.html.root_element(),
                        ".ts-breadcrumb a[href*=\"/manga/\"]",
                    )?
                    .and_then(|el| el.attr("href"))
                    .map(|href| abs(&doc.base, href))
                };
                let Some(target) = target else {
                    return Ok(MangasPage::default());
                };
                url = Url::parse(&target).map_err(|err| error(err.to_string()))?;
            }
        }
        if self.site.has(Quirk::CatalogQuerySearch)
            && url.path_segments().and_then(|mut s| s.next()) == Some("leer")
        {
            let target = {
                let doc = self.get_doc(url.into()).await?;
                first(
                    doc.html.root_element(),
                    ".ts-breadcrumb a[href*=\"/manga/\"]",
                )?
                .and_then(|el| el.attr("href"))
                .map(|href| abs(&doc.base, href))
            };
            if let Some(target) = target {
                let doc = self.get_doc(target).await?;
                if let Some(root) = parse::details_root(&doc.html, &self.site)?
                    && first(root, &self.site.series_title_selector)?.is_some()
                {
                    let mut manga = parse_details(&doc.html, &doc.location, &doc.base, &self.site)?;
                    manga.initialized = true;
                    return Ok(MangasPage {
                        mangas: vec![manga],
                        has_next_page: false,
                    });
                }
            }
            return Ok(MangasPage::default());
        }
        let base = Url::parse(&self.base_url()).map_err(|err| error(err.to_string()))?;
        if url.host_str() != base.host_str() {
            if !self.site.has(Quirk::SameDomainDeeplinks)
                || !variants::same_lookup_domain(&url, self.site.base_url_lookup.as_ref())
            {
                return Ok(MangasPage::default());
            }
            url.set_scheme(base.scheme())
                .map_err(|()| error("invalid source scheme"))?;
            url.set_host(base.host_str())
                .map_err(|err| error(err.to_string()))?;
        }
        url.set_query(None);
        url.set_fragment(None);
        let (doc, series_url) = {
            let doc = self.get_doc(url.into()).await?;
            let series_url = first(doc.html.root_element(), ".allc a[href]")?
                .and_then(|el| el.attr("href"))
                .map(|url| abs(&doc.base, url));
            (doc, series_url)
        };
        let doc = if let Some(url) = series_url {
            drop(doc);
            self.get_doc(url).await?
        } else {
            doc
        };
        if let Some(root) = parse::details_root(&doc.html, &self.site)?
            && first(root, &self.site.series_title_selector)?.is_some()
        {
            let mut manga = parse_details(&doc.html, &doc.location, &doc.base, &self.site)?;
            manga.initialized = true;
            return Ok(MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            });
        }
        Ok(MangasPage::default())
    }

    async fn fetch_genres(&self) -> Result<Genres, SourceError> {
        if self.site.has(Quirk::LectorHentaiListing) {
            let doc = self
                .get_doc(format!("{}/tipo/all", self.base_url()))
                .await?;
            return lector::genres(&doc.html);
        }
        if self.site.has(Quirk::CatalogQuerySearch) {
            return mangatv::fetch_genres(self).await;
        }
        if self.site.has(Quirk::LagoonCatalogue) {
            return lagoonscans::fetch_genres(self).await;
        }
        if self.site.has(Quirk::SearchPathAndGenreLinks) {
            let doc = self.get_doc(format!("{}/", self.base_url())).await?;
            return variants::widget_genres(&doc.html);
        }
        let doc = self
            .get_doc(format!(
                "{}/{}",
                self.base_url(),
                self.site.manga_url_directory
            ))
            .await?;
        let root = doc.html.root_element();
        let mut genres = if self.site.has(Quirk::AdvancedSearch) {
            select(
                root,
                ".filter-dropdown-container label:has(input[name*=genres])",
            )?
            .into_iter()
            .map(|el| {
                Ok((
                    first(el, "span")?.map_or_default(html::text),
                    first(el, "input[type=checkbox]")?
                        .and_then(|el| el.attr("value"))
                        .unwrap_or_default()
                        .to_owned(),
                ))
            })
            .collect::<Result<_, SourceError>>()?
        } else {
            parse::genres(root)?
        };
        if self.site.has(Quirk::MiauScan) {
            genres.retain(|(_, value)| value != "307");
        }
        Ok(genres)
    }

    async fn refresh_slugs(&self) -> Result<(), SourceError> {
        if !self.dynamic_urls() {
            return Ok(());
        }
        let now = (self.now)();
        if self
            .slugs
            .lock()
            .ok()
            .and_then(|slot| slot.as_ref().map(|value| value.loaded_at))
            .is_some_and(|loaded| now.saturating_sub(loaded) <= 3_600_000)
        {
            return Ok(());
        }
        let list = self
            .site
            .list_url
            .clone()
            .unwrap_or_else(|| format!("{}/list-mode/", self.site.manga_url_directory));
        let doc = self.get_doc(format!("{}{list}", self.base_url())).await?;
        let data = select(doc.html.root_element(), &self.site.list_selector)?
            .into_iter()
            .map(|link| {
                let full = abs(&doc.base, link.attr("href").unwrap_or_default());
                (permanent_slug(&full).to_owned(), slug(&full).to_owned())
            })
            .collect();
        if let Ok(mut cache) = self.slugs.lock() {
            *cache = Some(Cached {
                data,
                loaded_at: now,
            });
        }
        Ok(())
    }

    async fn fetch_update(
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
        self.refresh_slugs().await?;
        let previous_id = manga.memo.get("postId").and_then(serde_json::Value::as_str);
        let send_previous = self.site.send_view_count && previous_id.is_some();
        if send_previous {
            self.send_view(previous_id).await;
        }
        let (details, chapters, id) = {
            let raw_url = self.manga_url(&manga);
            let req_url = Url::parse(&raw_url).map_or(raw_url, String::from);
            let doc = self.get_doc(req_url).await?;
            let details = if fetch_details {
                Some(parse_details(
                    &doc.html,
                    &doc.location,
                    &doc.base,
                    &self.site,
                )?)
            } else {
                None
            };
            let chapters = if fetch_chapters {
                self.document_chapters(&doc)?
            } else {
                chapters
            };
            (details, chapters, post_id(&doc.html)?)
        };
        let mut manga = if let Some(mut details) = details {
            if send_previous {
                details.memo = manga.memo;
            } else {
                self.send_view(id.as_deref()).await;
                if let Some(id) = id {
                    details.memo.insert("postId".to_owned(), id.into());
                }
            }
            details.initialized = true;
            details
        } else {
            if !send_previous {
                self.send_view(id.as_deref()).await;
            }
            manga
        };
        if !fetch_details {
            manga.initialized = false;
        }
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn area_pages(
        &self,
        chapter_id: &str,
        referer: String,
    ) -> Result<Vec<Page>, SourceError> {
        let request = form_post(
            format!("{}/wp-admin/admin-ajax.php", self.base_url()),
            &[
                ("action", "get_secure_chapter_images"),
                ("chapter_id", chapter_id),
            ],
        )
        .header("Referer", referer);
        let response = self.send(request).await?;
        let parsed: serde_json::Value =
            serde_json::from_str(&response.text()).map_err(|err| error(err.to_string()))?;
        if parsed
            .pointer("/success")
            .unwrap_or(&serde_json::Value::Null)
            .as_bool()
            != Some(true)
        {
            return Err(error("Failed to load chapter."));
        }
        match parsed
            .pointer("/data/status")
            .unwrap_or(&serde_json::Value::Null)
            .as_str()
        {
            Some("unlocked") => {
                let body = parsed
                    .pointer("/data/content")
                    .unwrap_or(&serde_json::Value::Null)
                    .as_str()
                    .ok_or_else(|| error("Chapter content missing."))?;
                let doc = Html::parse_document(body);
                let images = select(doc.root_element(), "img")?.into_iter().map(|img| {
                    let raw = ["data-lazy-src", "data-src", "data-cfsrc", "src"]
                        .into_iter()
                        .find_map(|key| img.attr(key))
                        .unwrap_or_default();
                    Url::parse(raw).map_or_default(Into::into)
                });
                Ok(parse::pages(images))
            }
            Some("locked") => Err(error("Chapter locked. Open in WebView to unlock.")),
            _ => Ok(Vec::new()),
        }
    }

    async fn fetch_file(&self, url: &str) -> Result<Fetched, SourceError> {
        if self.site.has(Quirk::HijalaPairedPages)
            && let Some((left, right)) = hijala::pieces(url)?
        {
            return hijala::compose(self, &left, &right).await;
        }
        let mut request = Request::get(url);
        if self.site.has(Quirk::ImageAccept)
            && Url::parse(url).is_ok_and(|url| {
                [".webp", ".jpg", ".jpeg", ".png", ".gif"]
                    .iter()
                    .any(|suffix| url.path().to_ascii_lowercase().contains(suffix))
            })
        {
            request = request
                .header("Accept", "image/avif,image/webp,image/png,image/jpeg,*/*")
                .header("Sec-Fetch-Dest", "image")
                .header("Sec-Fetch-Mode", "no-cors")
                .header("Sec-Fetch-Site", "same-site");
        }
        let response = if self.site.has(Quirk::RefreshReaderImageTokens) {
            self.fetch_reader_image(request).await?
        } else {
            self.send(request).await?
        };
        Ok(response.into_fetched())
    }
}

fn form_post(url: String, pairs: &[(&str, &str)]) -> Request {
    let encoded = pairs
        .iter()
        .map(|(key, value)| format!("{}={}", query_component(key), query_component(value)))
        .collect::<Vec<_>>()
        .join("&");
    Request::post(url, encoded.into_bytes())
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Sec-Fetch-Dest", "empty")
        .header("Sec-Fetch-Mode", "cors")
}

fn query_component(value: &str) -> String {
    use std::fmt::Write;
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            let _formatted = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

fn slug(url: &str) -> &str {
    url.strip_suffix('/')
        .unwrap_or(url)
        .rsplit('/')
        .next()
        .unwrap_or_default()
}

fn permanent_slug(url: &str) -> &str {
    let slug = slug(url);
    slug.split_once('-')
        .filter(|(id, _)| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
        .map_or(slug, |(_, permanent)| permanent)
}

#[async_trait]
impl Source for MangaThemesia {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.resolve_base().await;
        if self.site.has(Quirk::HomepageBrowseSections) {
            return self.homepage_browse(1, "Popular").await;
        }
        if self.site.has(Quirk::LagoonCatalogue) {
            return lagoonscans::search(self, page, "", Some("popular"), &[], &Vec::new()).await;
        }
        self.fetch_browse(page, "popular").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.resolve_base().await;
        if self.site.has(Quirk::HomepageBrowseSections) {
            return self.homepage_browse(page, "Latest").await;
        }
        if self.site.has(Quirk::LagoonCatalogue) {
            return lagoonscans::search(self, page, "", Some("update"), &[], &Vec::new()).await;
        }
        let order = if self.site.has(Quirk::LectorHentaiListing)
            || self.site.has(Quirk::CatalogQuerySearch)
        {
            "latest"
        } else {
            "update"
        };
        self.fetch_browse(page, order).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.resolve_base().await;
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return self.by_url(url).await;
        }
        if self.site.has(Quirk::LiveSearchNonce) && !query.trim().is_empty() {
            return goonscans::live_search(self, query).await;
        }
        let genres = self
            .genres
            .lock()
            .ok()
            .and_then(|slot| slot.as_ref().map(|cache| cache.data.clone()))
            .unwrap_or_default();
        if self.site.has(Quirk::LagoonCatalogue) {
            return lagoonscans::search(self, page, query, None, filters, &genres).await;
        }
        let url = self.list_url(page, query, None, filters, &genres)?;
        self.fetch_list(url).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        self.resolve_base().await;
        let now = (self.now)();
        let (cached, fresh) = self
            .genres
            .lock()
            .ok()
            .and_then(|slot| {
                slot.as_ref().map(|value| {
                    (
                        Some(value.data.clone()),
                        now.saturating_sub(value.loaded_at) <= 259_200_000,
                    )
                })
            })
            .unwrap_or((None, false));
        if self.site.supports_filter_fetching
            && !fresh
            && let Ok(data) = self.fetch_genres().await
            && let Ok(mut cache) = self.genres.lock()
        {
            *cache = Some(Cached {
                data,
                loaded_at: now,
            });
        }
        Ok(filters::build(&self.site, cached.as_ref()))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.resolve_base().await;
        if self.site.has(Quirk::EncodedChapterPost) {
            return self
                .encoded_update(manga, chapters, fetch_details, fetch_chapters)
                .await;
        }
        self.fetch_update(manga, chapters, fetch_details, fetch_chapters)
            .await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|m| self.manga_url(m)),
            chapters.iter().map(|c| Some(self.chapter_url(c))).collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.resolve_base().await;
        if self.site.has(Quirk::LetheScans) {
            let raw_url = self.chapter_url(chapter);
            let req_url = Url::parse(&raw_url).map_or(raw_url, String::from);
            let (script_url, referer) = {
                let doc = self.get_doc(req_url).await?;
                let script_url = first(
                    doc.html.root_element(),
                    "script[data-src*=\"/litespeed/js/\"]",
                )?
                .and_then(|el| el.attr("data-src"))
                .map(|src| abs(&doc.base, src))
                .ok_or_else(|| error("missing litespeed script"))?;
                (script_url, doc.location.to_string())
            };
            let response = self
                .send(
                    Request::get(script_url)
                        .header("Referer", referer)
                        .header("Sec-Fetch-Dest", "script")
                        .header("Sec-Fetch-Mode", "no-cors"),
                )
                .await?;
            let script = response.text();
            return parse::parse_script_pages(&script);
        }
        if self.site.has(Quirk::RefreshReaderImageTokens) {
            let (post, pages) = {
                let doc = self.post_reader(self.chapter_url(chapter)).await?;
                (
                    post_id(&doc.html)?,
                    parse_pages(&doc.html, &doc.base, &self.site, &self.base_url()),
                )
            };
            self.send_view(post.as_deref()).await;
            return pages;
        }
        let (post, pages, area) = {
            let raw_url = self.chapter_url(chapter);
            let req_url = Url::parse(&raw_url).map_or(raw_url, String::from);
            let doc = self.get_doc(req_url).await?;
            let post = post_id(&doc.html)?;
            if self.site.has(Quirk::AreaChapterApi) {
                let id = first(doc.html.root_element(), "#comment_post_ID")?
                    .and_then(|el| el.attr("value"))
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| error("Chapter ID not found."))?;
                (
                    post,
                    Vec::new(),
                    Some((id.to_owned(), doc.location.to_string())),
                )
            } else {
                let mut pages = if self.site.has(Quirk::PackedReader) {
                    variants::packed_pages(&doc.html)?
                } else {
                    parse_pages(&doc.html, &doc.base, &self.site, &self.base_url())?
                };
                if self.site.has(Quirk::HijalaPairedPages) {
                    pages = hijala::paired_pages(&doc.html, &doc.location, pages)?;
                }
                (post, pages, None)
            }
        };
        self.send_view(post.as_deref()).await;
        if let Some((id, referer)) = area {
            return self.area_pages(&id, referer).await;
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let image = self.fetch_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(image)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_file(url).await
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let prefs = self
            .prefs
            .lock()
            .map_err(|_error| error("preferences unavailable"))?;
        Ok(prefs.list(&self.site))
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        let mut prefs = self
            .prefs
            .lock()
            .map_err(|_error| error("preferences unavailable"))?;
        let changed_base = prefs.set(&self.site, position, value)?;
        if changed_base {
            if let Ok(mut genres) = self.genres.lock() {
                *genres = None;
            }
            if let Ok(mut slugs) = self.slugs.lock() {
                *slugs = None;
            }
        }
        Ok(prefs.list(&self.site))
    }
}
