pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::metadata::comic_type_language;
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::sites::{Quirk, RawEntries, Site};

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

const DEFAULT_SORTS: &[(&str, &str)] = &[
    ("Default", ""),
    ("Trending", "trending"),
    ("Newest", "latest"),
    ("Rating", "rating"),
    ("A-Z", "alphabet"),
];

pub struct YiiMadara {
    requests: ext_common::RateLimit,
    config: Site,
    info: SourceInfo,
    net: Net,
    _now: Arc<dyn Fn() -> i64 + Send + Sync>,
    genres: Mutex<Option<Vec<(String, String)>>>,
}

impl YiiMadara {
    #[must_use]
    pub fn new(site: Site, net: Net, now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        let display_name = format!("{} ({})", site.name, site.lang.to_uppercase());
        let info = SourceInfo {
            id: site.id,
            name: site.name.clone(),
            lang: site.lang.clone(),
            supports_latest: true,
            is_configurable: false,
            display_name,
            base_url: Some(site.base_url.clone()),
            home_url: Some(site.base_url.clone()),
        };
        Self {
            config: site,
            requests: ext_common::RateLimit::default(),
            info,
            net,
            _now: now,
            genres: Mutex::new(None),
        }
    }

    fn base_url(&self) -> &str {
        self.config.base_url.trim_end_matches('/')
    }

    fn sort_options(&self) -> Vec<(String, String)> {
        if self.config.sort_options.is_empty() {
            DEFAULT_SORTS
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect()
        } else {
            self.config.sort_options.clone()
        }
    }

    fn categories(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        if let Some(p) = &self.config.completed_path {
            out.push(("Completed".to_owned(), p.clone()));
        }
        if let Some(p) = &self.config.raw_path {
            out.push(("Raw".to_owned(), p.clone()));
        }
        out
    }

    fn list_url(&self, path: &str, page: i32) -> Result<Url, SourceError> {
        let mut url = Url::parse(self.base_url())
            .map_err(|e| SourceError::Other(format!("invalid base url: {e}")))?;
        let use_page_seg = self.config.page_segment
            || (self.config.has_quirk(Quirk::DirectoryPageSegment)
                && self.config.directory_path.as_deref() == Some(path));
        let mut full_path = format!("/{}", path.trim_matches('/'));
        if use_page_seg {
            full_path.push_str("/page");
        }
        full_path.push('/');
        full_path.push_str(&page.to_string());
        if self.config.trailing_slash {
            full_path.push('/');
        }
        url.set_path(&full_path);
        Ok(url)
    }

    async fn send(&self, req: Request) -> Result<ext_common::Response, SourceError> {
        if self.config.has_quirk(Quirk::RateLimitSameHost)
            && matches!(self.net, Net::Host(_))
            && let (Ok(target), Ok(base)) = (Url::parse(&req.url), Url::parse(self.base_url()))
            && target.host_str() == base.host_str()
        {
            self.requests.wait(2, 1);
        }
        self.net.send(req).await?.success()
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let normalized = Url::parse(&url).map_or(url, Into::into);
        let req = Request::get(normalized).header("Referer", format!("{}/", self.base_url()));
        let resp = self.send(req).await?;
        let base = Url::parse(&resp.url)
            .map_err(|e| SourceError::Other(format!("invalid url {}: {e}", resp.url)))?;
        Ok((Html::parse_document(&resp.text()), base))
    }

    fn filter_raw(&self, mangas: Vec<SManga>, raw_listing: bool) -> Vec<SManga> {
        let mode = self.config.resolved_raw_entries();
        mangas
            .into_iter()
            .filter(|m| match mode {
                RawEntries::Show => true,
                RawEntries::Hide => raw_listing || !is_raw(m),
                RawEntries::Only => raw_listing || is_raw(m),
            })
            .collect()
    }

    fn parse_manga_list(
        &self,
        doc: &Html,
        base: &Url,
        raw_listing: bool,
    ) -> Result<MangasPage, SourceError> {
        let item_sel = sel("div.page-item, div.page-item-detail, div.home-item, div.manga-item")?;
        let link_sel = sel("h3 a")?;
        let img_sel = sel("img")?;
        let next_sel = sel("#blog-pager li.next a")?;
        let mut mangas = Vec::new();
        for el in doc.select(&item_sel) {
            let Some(link) = el.select(&link_sel).next() else {
                continue;
            };
            mangas.push(SManga {
                url: strip_domain(&abs_url(base, link, "href")),
                title: Some(jsoup_text(link)),
                thumbnail_url: el.select(&img_sel).next().map(|i| img_url(i, base)),
                ..SManga::default()
            });
        }
        let mangas = self.filter_raw(mangas, raw_listing);
        let has_next_page = doc.select(&next_sel).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn directory_page(
        &self,
        page: i32,
        order: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let path = self
            .config
            .directory_path
            .as_deref()
            .ok_or_else(|| SourceError::Other("missing directoryPath".to_owned()))?;
        let mut url = self.list_url(path, page)?;
        if let Some(ord) = order {
            url.query_pairs_mut().append_pair("orderby", ord);
        }
        let (doc, base) = self.get_doc(url.into()).await?;
        let raw_listing = self.config.raw_path.as_deref() == Some(path);
        self.parse_manga_list(&doc, &base, raw_listing)
    }

    fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
        let heading = doc
            .select(&sel(".post-title h1")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing .post-title h1".to_owned()))?;
        let own = own_text(heading);
        let title = if own.is_empty() {
            jsoup_text(heading)
        } else {
            own
        };
        let thumbnail_url = doc
            .select(&sel(".summary_image img")?)
            .next()
            .map(|i| img_url(i, base));

        let author = find_info(doc, "Author")?.and_then(|els| info_names(&els));
        let artist = find_info(doc, "Artist")?.and_then(|els| info_names(&els));
        let mut genre_parts = Vec::new();
        if let Some(g) = find_info(doc, "Genre")?.and_then(|els| info_names(&els)) {
            genre_parts.push(g);
        }
        let kind = find_info(doc, "Type")?.and_then(|els| info_value(&els));
        let original_language = kind
            .as_deref()
            .and_then(comic_type_language)
            .map(str::to_owned);
        if let Some(t) = kind {
            genre_parts.push(t);
        }
        let genre = if genre_parts.is_empty() {
            None
        } else {
            Some(genre_parts.join(", "))
        };

        let status = match find_info(doc, "Status")?
            .map(|els| join_elements_text(&els).to_lowercase())
            .as_deref()
        {
            Some("ongoing") => STATUS_ONGOING,
            Some("completed") => STATUS_COMPLETED,
            _ => STATUS_UNKNOWN,
        };

        let p_sel = sel("p")?;
        let synopsis = doc
            .select(&sel(".dsct, .ss-manga, .post-content_item .entry-content")?)
            .next()
            .and_then(|block| {
                let ps: Vec<ElementRef<'_>> = block.select(&p_sel).collect();
                let nodes = if ps.is_empty() { vec![block] } else { ps };
                let parts: Vec<String> = nodes
                    .into_iter()
                    .map(jsoup_text)
                    .filter(|s| !s.is_empty())
                    .collect();
                if parts.is_empty() {
                    None
                } else {
                    Some(parts.join("\n\n"))
                }
            });
        let alt_names = find_info(doc, "Alternative")?.and_then(|els| info_value(&els));
        let title_trimmed = title.trim();
        let alt_titles: Vec<String> = alt_names
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(title_trimmed))
            .map(str::to_owned)
            .into_iter()
            .collect();
        let mut desc_parts = Vec::new();
        if let Some(s) = synopsis {
            desc_parts.push(s);
        }
        if let Some(a) = alt_names {
            desc_parts.push(format!("Alternative names: {a}"));
        }
        let description = if desc_parts.is_empty() {
            None
        } else {
            Some(desc_parts.join("\n\n"))
        };

        Ok(SManga {
            url: String::new(),
            title: Some(title),
            author,
            artist,
            description,
            alt_titles,
            genre,
            original_language,
            status,
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        })
    }

    fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
        let li_sel = sel("ul.row-content-chapter li")?;
        let a_sel = sel("a")?;
        let time_sel = sel(".chapter-time")?;
        let mut out = Vec::new();
        for li in doc.select(&li_sel) {
            let Some(a) = li.select(&a_sel).next() else {
                continue;
            };
            let date_str = li.select(&time_sel).next().map(jsoup_text);
            out.push(SChapter {
                url: strip_domain(&abs_url(base, a, "href")),
                name: jsoup_text(a),
                date_upload: parse_yiimadara_date(date_str.as_deref()),
                chapter_number: -1.0,
                scanlator: None,
                memo: Map::new(),
                ..Default::default()
            });
        }
        Ok(out)
    }

    fn chapter_url(&self, chapter: &SChapter) -> Result<String, SourceError> {
        if self.config.has_quirk(Quirk::Manga18fxBrowse) && chapter.url.starts_with("http") {
            return Ok(chapter.url.clone());
        }
        if chapter.url.starts_with('/') {
            return Ok(format!("{}{}", self.base_url(), chapter.url));
        }
        let manga_path = chapter
            .memo
            .get("mangaPath")
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Other("Refresh the chapter list".to_owned()))?;
        Ok(format!(
            "{}{}/{}",
            self.base_url(),
            manga_path.trim_end_matches('/'),
            chapter.url
        ))
    }

    async fn load_genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        if !self.config.static_genres.is_empty() {
            return Ok(self.config.static_genres.clone());
        }
        if let Ok(guard) = self.genres.lock()
            && let Some(g) = guard.as_ref()
        {
            return Ok(g.clone());
        }
        let (doc, base) = self.get_doc(format!("{}/", self.base_url())).await?;
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for a in doc.select(&sel("a[href*=\"genre/\"]")?) {
            let href = abs_url(&base, a, "href");
            if let Ok(parsed) = Url::parse(&href) {
                let path = parsed.path().trim_matches('/').to_owned();
                if seen.insert(path.clone()) {
                    out.push((jsoup_text(a), path));
                }
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(out.clone());
        }
        Ok(out)
    }
}

#[async_trait]
impl Source for YiiMadara {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        if self.config.has_quirk(Quirk::Manga18fxBrowse) {
            let mut url = Url::parse(&format!("{}/hot-manga", self.base_url()))
                .map_err(|e| SourceError::Other(format!("invalid url: {e}")))?;
            url.query_pairs_mut().append_pair("page", &page.to_string());
            let (doc, base) = self.get_doc(url.into()).await?;
            return self.parse_manga_list(&doc, &base, false);
        }
        self.directory_page(page, Some("trending")).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        if self.config.has_quirk(Quirk::Manga18fxBrowse) {
            let url = self.list_url("page", page)?;
            let (doc, base) = self.get_doc(url.into()).await?;
            return self.parse_manga_list(&doc, &base, false);
        }
        self.directory_page(page, None).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(parsed) = Url::parse(query.trim())
            && matches!(parsed.scheme(), "http" | "https")
            && let Ok(base) = Url::parse(self.base_url())
            && parsed.host_str() == base.host_str()
        {
            let segs: Vec<&str> = parsed.path_segments().map_or_default(Iterator::collect);
            if segs.first().copied() == Some(self.config.manga_path.as_str())
                && let Some(slug) = segs.get(1).copied().filter(|s| !s.is_empty())
            {
                let mut manga_url = format!("/{}/{slug}", self.config.manga_path);
                if self.config.trailing_slash {
                    manga_url.push('/');
                }
                let manga = SManga {
                    url: manga_url,
                    ..SManga::default()
                };
                let updated = self.manga_update(manga, Vec::new(), true, false).await?;
                return Ok(MangasPage {
                    mangas: vec![updated.manga],
                    has_next_page: false,
                });
            }
            return Ok(MangasPage::default());
        }

        if !query.trim().is_empty() {
            let mut url = Url::parse(self.base_url())
                .map_err(|e| SourceError::Other(format!("invalid url: {e}")))?;
            url.set_path(if self.config.trailing_slash {
                "/search/"
            } else {
                "/search"
            });
            let safe_query = query.replace('\'', "’");
            url.query_pairs_mut()
                .append_pair(&self.config.search_param, &safe_query)
                .append_pair("page", &page.to_string());
            let (doc, base) = self.get_doc(url.into()).await?;
            return self.parse_manga_list(&doc, &base, false);
        }

        let genres = if !self.config.static_genres.is_empty() {
            self.config.static_genres.clone()
        } else if !filters.is_empty() && self.config.supports_filter_fetching {
            self.load_genres().await.unwrap_or_default()
        } else {
            self.genres
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .unwrap_or_default()
        };
        let categories = self.categories();
        let sorts = self.sort_options();

        let mut pos = 1i32;
        let mut selected_genre = None;
        if !genres.is_empty() {
            let idx = select_index(filters, pos);
            if idx > 0
                && let Some((_, val)) = genres.get(idx - 1)
                && !val.is_empty()
            {
                selected_genre = Some(val.clone());
            }
            pos += 1;
        }
        let mut selected_cat = None;
        if !categories.is_empty() {
            let idx = select_index(filters, pos);
            if idx > 0
                && let Some((_, val)) = categories.get(idx - 1)
                && !val.is_empty()
            {
                selected_cat = Some(val.clone());
            }
            pos += 1;
        }
        let sort_idx = select_index(filters, pos);
        let sort_val = sorts
            .get(sort_idx)
            .map(|(_, v)| v.as_str())
            .filter(|v| !v.is_empty());

        let Some(path) = selected_genre
            .or(selected_cat)
            .or_else(|| self.config.directory_path.clone())
        else {
            return self.latest(page).await;
        };

        let mut url = self.list_url(&path, page)?;
        if let Some(s) = sort_val {
            url.query_pairs_mut().append_pair("orderby", s);
        }
        let (doc, base) = self.get_doc(url.into()).await?;
        let raw_listing = self.config.raw_path.as_deref() == Some(path.as_str());
        self.parse_manga_list(&doc, &base, raw_listing)
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let cached = if self.config.static_genres.is_empty() {
            self.genres.lock().ok().and_then(|g| g.clone())
        } else {
            Some(self.config.static_genres.clone())
        };
        let fetched = cached.is_some();
        if !fetched && self.config.supports_filter_fetching {
            let _preload = self.load_genres().await;
        }

        let mut out = vec![Filter::Header {
            name: "Ignored when using text search; Genre takes priority over Category".to_owned(),
        }];
        if let Some(genres) = cached.filter(|g| !g.is_empty()) {
            let mut vals = vec!["All".to_owned()];
            vals.extend(genres.into_iter().map(|(n, _)| n));
            out.push(Filter::Select {
                name: "Genre".to_owned(),
                values: vals,
                default: 0,
            });
        }
        let categories = self.categories();
        if !categories.is_empty() {
            let mut vals = vec!["All".to_owned()];
            vals.extend(categories.into_iter().map(|(n, _)| n));
            out.push(Filter::Select {
                name: "Category".to_owned(),
                values: vals,
                default: 0,
            });
        }
        out.push(Filter::Select {
            name: "Sort by".to_owned(),
            values: self.sort_options().into_iter().map(|(n, _)| n).collect(),
            default: 0,
        });
        if !fetched && self.config.supports_filter_fetching {
            out.push(Filter::Separator {
                name: String::new(),
            });
            out.push(Filter::Header {
                name: "Tap 'Reset' to load filters".to_owned(),
            });
        }
        Ok(out)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{}{}", self.base_url(), manga.url);
        let (doc, base) = self.get_doc(url).await?;
        let mut details = Self::parse_details(&doc, &base)?;
        details.url = manga.url;
        let chapters = Self::parse_chapters(&doc, &base)?;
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
        let manga_url = manga.map(|m| format!("{}{}", self.base_url(), m.url));
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for c in chapters {
            chapter_urls.push(Some(self.chapter_url(c)?));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = self.chapter_url(chapter)?;
        let (doc, base) = self.get_doc(url).await?;
        let pages = doc
            .select(&sel(".read-content img")?)
            .enumerate()
            .map(|(i, img)| Page {
                index: i32::try_from(i).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(img_url(img, &base)),
                music_key: None,
            })
            .collect();
        Ok(pages)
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
            Some(u) if !u.is_empty() => u.clone(),
            _ => self.image_url(page).await?,
        };
        let req = Request::get(url).header("Referer", format!("{}/", self.base_url()));
        let fetched = self.send(req).await?.into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        let req = Request::get(url).header("Referer", format!("{}/", self.base_url()));
        Ok(self.send(req).await?.into_fetched())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}

fn sel(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|e| SourceError::Other(format!("invalid selector {css}: {e:?}")))
}

fn select_index(changes: &[FilterChange], position: i32) -> usize {
    changes
        .iter()
        .find(|c| c.position == position)
        .and_then(|c| c.select_state)
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(0)
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn own_text(el: ElementRef<'_>) -> String {
    el.children()
        .filter_map(|c| match c.value() {
            Node::Text(t) => Some(t.text.as_ref()),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(v) if !v.is_empty() => {
            if v.starts_with("http://") || v.starts_with("https://") {
                v.to_owned()
            } else {
                base.join(v).map_or_default(Into::into)
            }
        }
        _ => String::new(),
    }
}

fn img_url(el: ElementRef<'_>, base: &Url) -> String {
    let ds = abs_url(base, el, "data-src");
    if ds.is_empty() {
        abs_url(base, el, "src")
    } else {
        ds
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(q) = parsed.query() {
                out.push('?');
                out.push_str(q);
            }
            if let Some(f) = parsed.fragment() {
                out.push('#');
                out.push_str(f);
            }
            out
        },
    )
}

fn is_raw(manga: &SManga) -> bool {
    manga.url.trim_end_matches('/').ends_with("-raw")
        || manga
            .title
            .as_deref()
            .is_some_and(|t| t.to_lowercase().ends_with(" raw"))
}

fn find_info<'a>(doc: &'a Html, label: &str) -> Result<Option<Vec<ElementRef<'a>>>, SourceError> {
    let label_lower = label.to_lowercase();
    for item in doc.select(&sel(".post-content_item")?) {
        let heading = item.children().filter_map(ElementRef::wrap).find(|c| {
            c.value().name() == "b" || c.value().classes().any(|cl| cl == "summary-heading")
        });
        if heading.is_some_and(|h| jsoup_text(h).to_lowercase().starts_with(&label_lower)) {
            let summary: Vec<ElementRef<'a>> = item
                .children()
                .filter_map(ElementRef::wrap)
                .filter(|c| c.value().classes().any(|cl| cl == "summary-content"))
                .collect();
            if !summary.is_empty() {
                return Ok(Some(summary));
            }
            let non_b: Vec<ElementRef<'a>> = item
                .children()
                .filter_map(ElementRef::wrap)
                .filter(|c| c.value().name() != "b")
                .collect();
            return Ok(Some(non_b));
        }
    }
    for minfo in doc.select(&sel(".minfo")?) {
        if own_text(minfo).to_lowercase().starts_with(&label_lower) {
            let italics: Vec<ElementRef<'a>> = minfo
                .children()
                .filter_map(ElementRef::wrap)
                .filter(|c| c.value().name() == "i")
                .collect();
            return Ok(Some(italics));
        }
    }
    Ok(None)
}

fn join_elements_text(els: &[ElementRef<'_>]) -> String {
    els.iter()
        .map(|e| jsoup_text(*e))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn info_value(els: &[ElementRef<'_>]) -> Option<String> {
    let text = join_elements_text(els);
    if text.is_empty() || text == "Updating" || text == "N/A" {
        None
    } else {
        Some(text)
    }
}

fn info_names(els: &[ElementRef<'_>]) -> Option<String> {
    let Ok(a_sel) = sel("a") else {
        return None;
    };
    let mut link_texts = Vec::new();
    for el in els {
        for a in el.select(&a_sel) {
            link_texts.push(jsoup_text(a));
        }
    }
    let names = if link_texts.is_empty() {
        info_value(els).into_iter().collect()
    } else {
        link_texts
    };
    let kept: Vec<String> = names
        .into_iter()
        .filter(|s| !s.is_empty() && s != "Updating")
        .collect();
    if kept.is_empty() {
        None
    } else {
        Some(kept.join(", "))
    }
}

fn parse_yiimadara_date(raw: Option<&str>) -> i64 {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return 0;
    };
    let year_len = s.rsplit_once(' ').map_or(0, |(_, y)| y.len());
    let parsed = if year_len == 2 {
        NaiveDate::parse_from_str(s, "%d %b %y")
    } else {
        NaiveDate::parse_from_str(s, "%d %b %Y")
            .or_else(|_| NaiveDate::parse_from_str(s, "%d %b %y"))
    };
    parsed
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .and_then(|dt| Local.from_local_datetime(&dt).earliest())
        .map_or(0, |dt| dt.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_raw_entries() {
        let raw1 = SManga {
            url: "/manga/foo-raw/".to_owned(),
            title: Some("Foo".to_owned()),
            ..SManga::default()
        };
        let raw2 = SManga {
            url: "/manga/bar".to_owned(),
            title: Some("Bar RAW".to_owned()),
            ..SManga::default()
        };
        let en = SManga {
            url: "/manga/baz".to_owned(),
            title: Some("Baz".to_owned()),
            ..SManga::default()
        };
        assert!(is_raw(&raw1));
        assert!(is_raw(&raw2));
        assert!(!is_raw(&en));
    }

    #[test]
    fn parses_full_and_short_year_dates() {
        let d4 = parse_yiimadara_date(Some("09 Oct 2026"));
        let d2 = parse_yiimadara_date(Some("09 Oct 26"));
        assert!(d4 > 0);
        assert_eq!(d4, d2);
        assert_eq!(parse_yiimadara_date(None), 0);
    }
}
