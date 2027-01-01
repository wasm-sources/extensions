mod filters;
pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, NaiveDateTime, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::metadata::chapter_number_string;
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::{
    GENRE_OPTIONS, SORT_LEGACY, SORT_MODERN, STATUS_OPTIONS, build_filters, legacy_filter_id,
};
use crate::sites::{Quirk, Site};

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

static ID_SLUG_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^[a-z]{2}\d+$").ok());
static NON_SLUG_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[^a-z0-9\s-]").ok());
static SLUG_SEP_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\s-]+").ok());
static ALT_PREFIX_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^Alternative\s*:\s*").ok());
static CDNS_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"cdns\s*=\s*\[([^\]]+)]").ok());
static BACKUP_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"backupImage\s*=\s*\[([^\]]+)]").ok());
static CHAPTER_IMAGES_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"chapterImages\s*=\s*\[([^\]]+)]").ok());
static BLANK_LINES_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n{3,}").ok());

#[derive(Deserialize)]
struct ApiResponse {
    #[serde(default)]
    success: bool,
    data: Option<ApiDataResponse>,
}

#[derive(Deserialize)]
struct ApiDataResponse {
    #[serde(default)]
    chapters: Vec<ApiChapter>,
}

#[derive(Deserialize)]
struct ApiChapter {
    chapter_name: Option<String>,
    chapter_slug: Option<String>,
    chapter_num: Option<f64>,
    updated_at: Option<String>,
}

struct PrefState {
    mirror: usize,
    merge_images: bool,
    force_modern_layout: bool,
}

pub struct MangaBox {
    config: Site,
    info: SourceInfo,
    net: Net,
    _now: Arc<dyn Fn() -> i64 + Send + Sync>,
    prefs: Mutex<PrefState>,
    cdns: Mutex<Vec<String>>,
}

impl MangaBox {
    #[must_use]
    pub fn new(site: Site, net: Net, now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        let display_name = format!("{} ({})", site.name, site.lang.to_uppercase());
        let info = SourceInfo {
            id: site.id,
            name: site.name.clone(),
            lang: site.lang.clone(),
            supports_latest: true,
            is_configurable: true,
            display_name,
            base_url: Some(site.base_url.clone()),
            home_url: Some(site.base_url.clone()),
        };
        Self {
            config: site,
            info,
            net,
            _now: now,
            prefs: Mutex::new(PrefState {
                mirror: 0,
                merge_images: false,
                force_modern_layout: false,
            }),
            cdns: Mutex::new(Vec::new()),
        }
    }

    fn current_base_url(&self) -> String {
        if let Ok(guard) = self.prefs.lock()
            && let Some(m) = self.config.mirrors.get(guard.mirror)
        {
            return m.url.trim_end_matches('/').to_owned();
        }
        self.config.base_url.trim_end_matches('/').to_owned()
    }

    fn use_legacy(&self) -> bool {
        let Ok(guard) = self.prefs.lock() else {
            return false;
        };
        if guard.force_modern_layout {
            return false;
        }
        self.config
            .mirrors
            .get(guard.mirror)
            .is_some_and(|m| m.legacy)
    }

    fn compute_manga_slug(&self, manga: &SManga) -> String {
        let raw = manga.url.rsplit('/').next().unwrap_or(&manga.url);
        if self.config.has_quirk(Quirk::TitleSlugForIdSlugs)
            && ID_SLUG_RE.as_ref().is_some_and(|re| re.is_match(raw))
            && let Some(title) = manga.title.as_deref()
        {
            return title_to_slug(title);
        }
        raw.to_owned()
    }

    fn get_manga_slug(&self, manga: &mut SManga) -> String {
        if let Some(slug) = manga.memo.get("slug").and_then(Value::as_str) {
            return slug.to_owned();
        }
        let slug = self.compute_manga_slug(manga);
        manga.url = format!("/manga/{slug}");
        let mut map = Map::new();
        map.insert("slug".to_owned(), Value::String(slug.clone()));
        manga.memo = map;
        slug
    }

    fn checked_manga_url(&self, manga: &mut SManga) -> Result<String, SourceError> {
        if self.config.has_quirk(Quirk::RejectLegacyMangabatUrl)
            && manga.url.contains("mangabat.com/")
        {
            return Err(SourceError::Other(
                "Migrate this entry from \"Mangabat\" to \"Mangabat\" to continue reading"
                    .to_owned(),
            ));
        }
        if self.config.has_quirk(Quirk::RejectLegacyManganatoUrls) {
            for prefix in [
                "https://chapmanganato.to/",
                "https://manganato.com/",
                "https://readmanganato.com/",
            ] {
                if manga.url.starts_with(prefix) {
                    return Err(SourceError::Other(
                        "Migrate this entry from \"Manganato\" to \"Manganato\" to continue reading"
                            .to_owned(),
                    ));
                }
            }
        }
        let slug = self.get_manga_slug(manga);
        Ok(format!("{}/manga/{slug}", self.current_base_url()))
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let req = Request::get(url).header("Referer", format!("{}/", self.current_base_url()));
        let resp = self.net.send(req).await?.success()?;
        let base = Url::parse(&resp.url)
            .map_err(|e| SourceError::Other(format!("invalid url {}: {e}", resp.url)))?;
        Ok((Html::parse_document(&resp.text()), base))
    }

    fn parse_list_page(
        &self,
        doc: &Html,
        base: &Url,
        is_search: bool,
    ) -> Result<MangasPage, SourceError> {
        let legacy = self.use_legacy();
        let link_sel = sel("h3 a")?;
        let img_sel = sel("img")?;
        let data_id_sel = sel("a[data-id]")?;

        let items: Vec<ElementRef<'_>> = if legacy {
            if is_search {
                doc.select(&sel(
                    ".panel_story_list .story_item, div.list-truyen-item-wrap, div.list-comic-item-wrap",
                )?)
                .collect()
            } else {
                doc.select(&sel(
                    "div.truyen-list > div.list-truyen-item-wrap, div.comic-list > .list-comic-item-wrap",
                )?)
                .filter(|el| el.select(&data_id_sel).next().is_some())
                .collect()
            }
        } else {
            doc.select(&sel("div.grid > div.group")?).collect()
        };

        let mut mangas = Vec::new();
        for el in items {
            let Some(link) = el.select(&link_sel).next() else {
                continue;
            };
            let mut m = SManga {
                url: strip_domain(&abs_url(base, link, "href")),
                title: Some(jsoup_text(link)),
                thumbnail_url: el.select(&img_sel).next().map(|i| abs_url(base, i, "src")),
                ..SManga::default()
            };
            self.get_manga_slug(&mut m);
            mangas.push(m);
        }

        let has_next_page = if legacy {
            if is_search {
                doc.select(&sel(
                    ".page_select + a[href]:not(.page_last), a.page-select + a:not(.page-last)",
                )?)
                .next()
                .is_some()
            } else {
                let has_group_page = doc.select(&sel("div.group_page")?).next().is_some();
                let has_next = doc
                    .select(&sel("div.group-page a:not([href]) + a")?)
                    .any(|a| !jsoup_text(a).to_lowercase().contains("last"));
                has_group_page || has_next
            }
        } else {
            let nav_sel = sel("nav[aria-label=Pagination] a")?;
            doc.select(&nav_sel).any(|a| {
                a.attr("aria-label").is_some_and(|l| l.contains("Next"))
                    || jsoup_text(a).to_lowercase().contains("next")
            })
        };

        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Keep the site-specific parsing branches together"
    )]
    fn parse_manga_details(&self, doc: &Html, base: &Url) -> Result<SManga, SourceError> {
        let legacy = self.use_legacy();
        let mut manga = SManga {
            url: base.to_string(),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            ..SManga::default()
        };
        self.get_manga_slug(&mut manga);

        let info_el = if legacy {
            doc.select(&sel("div.manga-info-top, div.panel-story-info")?)
                .next()
        } else {
            let h1_sel = sel("h1")?;
            doc.select(&sel("div.relative.overflow-hidden")?)
                .find(|el| el.select(&h1_sel).next().is_some())
        };

        if let Some(info) = info_el {
            let heading_sel = sel("h1, h2")?;
            if let Some(h) = info.select(&heading_sel).next() {
                manga.title = Some(jsoup_text(h));
            }
            if legacy {
                let li_sel = sel("li")?;
                let td_sel = sel("td")?;
                let author_text = info
                    .select(&li_sel)
                    .find(|li| jsoup_text(*li).to_lowercase().contains("author"))
                    .map(jsoup_text)
                    .or_else(|| next_td_after_own_text(info, &td_sel, "author"));
                manga.author = author_text
                    .as_deref()
                    .map(|s| s.split_once(':').map_or(s, |(_, rhs)| rhs).trim())
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned);

                let mut status_parts = Vec::new();
                for li in info.select(&li_sel) {
                    let t = jsoup_text(li);
                    if t.to_lowercase().contains("status") {
                        status_parts.push(t);
                    }
                }
                if let Some(td_val) = next_td_after_own_text(info, &td_sel, "status") {
                    status_parts.push(td_val);
                }
                manga.status = parse_status(&status_parts.join(" "));

                let a_sel = sel("a")?;
                let top_sel = sel("div.manga-info-top li")?;
                let genres: Vec<String> = if let Some(li) = doc
                    .select(&top_sel)
                    .find(|li| jsoup_text(*li).to_lowercase().contains("genres"))
                {
                    li.select(&a_sel).map(jsoup_text).collect()
                } else {
                    next_td_links_after_own_text(info, &td_sel, &a_sel, "genres")
                };
                if !genres.is_empty() {
                    manga.genre = Some(genres.join(", "));
                }
            } else {
                let span_sel = sel("aside span")?;
                let authors = sibling_span_texts(info, &span_sel, "Author");
                if !authors.is_empty() {
                    manga.author = Some(authors.join(", "));
                }
                let statuses = sibling_span_texts(info, &span_sel, "Status");
                manga.status = parse_status(&statuses.join(" "));
                let genres: Vec<String> = info
                    .select(&sel("a[href^=\"/genre/\"]")?)
                    .map(jsoup_text)
                    .collect();
                if !genres.is_empty() {
                    manga.genre = Some(genres.join(", "));
                }
            }
        } else if let Some(body) = doc.select(&sel("body")?).next()
            && jsoup_text(body).starts_with("REDIRECT :")
        {
            return Err(SourceError::Other("Source URL has changed".to_owned()));
        }

        let alt_names = if legacy {
            doc.select(&sel(".story-alternative")?)
                .next()
                .map(own_text)
                .or_else(|| {
                    let tr_sel = sel("tr").ok()?;
                    let marker_sel = sel(".info-alternative").ok()?;
                    let h2_sel = sel("h2").ok()?;
                    doc.select(&tr_sel)
                        .find(|tr| tr.select(&marker_sel).next().is_some())
                        .and_then(|tr| tr.select(&h2_sel).next())
                        .map(own_text)
                })
        } else {
            let h1_sel = sel("h1")?;
            let p_sel = sel("h1 + p")?;
            doc.select(&sel("div.relative.overflow-hidden")?)
                .find(|el| el.select(&h1_sel).next().is_some())
                .and_then(|el| el.select(&p_sel).next())
                .map(own_text)
        }
        .map(|s| {
            ALT_PREFIX_RE
                .as_ref()
                .map_or_else(|| s.clone(), |re| re.replace(&s, "").into_owned())
        });

        let desc_sel = if legacy {
            sel("div#noidungm, div#panel-story-info-description, div#contentBox")?
        } else {
            sel("div.prose-summary")?
        };
        let desc_md = doc
            .select(&desc_sel)
            .next()
            .map(description_to_markdown)
            .filter(|s| !s.is_empty());

        let mut sections = Vec::new();
        if let Some(d) = desc_md {
            sections.push(d);
        }
        if let Some(alt) = alt_names
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            sections.push(format!(
                "**Alternative Names:**\n- {}",
                escape_markdown(alt)
            ));
            let main = manga.title.as_deref().unwrap_or_default().trim();
            if !alt.eq_ignore_ascii_case(main) {
                manga.alt_titles = vec![alt.to_owned()];
            }
        }
        manga.description = if sections.is_empty() {
            None
        } else {
            Some(sections.join("\n\n"))
        };

        manga.thumbnail_url = if legacy {
            doc.select(&sel("div.manga-info-pic img, span.info-image img")?)
                .next()
                .map(|img| abs_url(base, img, "src"))
        } else {
            let h1_sel = sel("h1")?;
            let img_sel = sel("img")?;
            doc.select(&sel("div.relative.overflow-hidden")?)
                .find(|el| el.select(&h1_sel).next().is_some())
                .and_then(|el| el.select(&img_sel).next())
                .map(|img| abs_url(base, img, "src"))
        };

        Ok(manga)
    }

    async fn fetch_chapters(&self, manga: &mut SManga) -> Result<Vec<SChapter>, SourceError> {
        let slug = self.get_manga_slug(manga);
        let base_url = self.current_base_url();
        let url = format!("{base_url}/api/manga/{slug}/chapters?limit=-1");
        let req = Request::get(url)
            .header("Referer", format!("{base_url}{}", manga.url))
            .header("X-Requested-With", "XMLHttpRequest");
        let resp = self.net.send(req).await?.success()?;
        let api: ApiResponse = serde_json::from_str(&resp.text())
            .map_err(|e| SourceError::Other(format!("invalid chapter api json: {e}")))?;
        if !api.success {
            return Ok(Vec::new());
        }
        let scanlator = base_url
            .strip_prefix("https://")
            .unwrap_or(&base_url)
            .to_owned();
        let mut out = Vec::new();
        for ch in api.data.map_or_default(|d| d.chapters) {
            let (Some(ch_slug), Some(ch_name)) = (ch.chapter_slug, ch.chapter_name) else {
                continue;
            };
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "SChapter.chapter_number is f32"
            )]
            let chapter_number = ch
                .chapter_num
                .filter(|n| n.is_finite())
                .map_or(-1.0, |n| n as f32);
            out.push(SChapter {
                url: format!("{base_url}/manga/{slug}/{ch_slug}"),
                name: ch_name,
                date_upload: parse_chapter_date(ch.updated_at.as_deref()),
                chapter_number,
                scanlator: Some(scanlator.clone()),
                memo: Map::new(),
                number: ch.chapter_num.map(chapter_number_string),
                ..Default::default()
            });
        }
        Ok(out)
    }

    fn current_preferences(&self) -> Vec<Preference> {
        let Ok(guard) = self.prefs.lock() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if self.config.mirrors.len() > 1 {
            let entries = self
                .config
                .mirrors
                .iter()
                .map(|m| {
                    if m.name.is_empty() {
                        m.url.clone()
                    } else {
                        m.name.clone()
                    }
                })
                .collect();
            let entry_values = (0..self.config.mirrors.len())
                .map(|i| i.to_string())
                .collect();
            out.push(Preference::ListPreference {
                key: Some("preferred_mirror".to_owned()),
                title: Some("Preferred Mirror".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(guard.mirror.to_string()),
                default: Some("0".to_owned()),
                entries,
                entry_values,
            });
        }
        out.push(Preference::SwitchPreference {
            key: Some("pref_merge_images".to_owned()),
            title: Some("Merge Split Images".to_owned()),
            summary: Some(
                "Images are sometimes split vertically. This setting enables detecting and merging split images. Note that this isn't 100% accurate."
                    .to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(guard.merge_images),
            default: false,
        });
        out.push(Preference::SwitchPreference {
            key: Some("pref_force_modern_layout".to_owned()),
            title: Some("Force Modern Layout".to_owned()),
            summary: Some(
                "Disregard the per-mirror legacy layout setting and always use the modern layout parser."
                    .to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(guard.force_modern_layout),
            default: false,
        });
        out
    }
}

#[async_trait]
impl Source for MangaBox {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{}/manga-list/hot-manga?page={page}",
            self.current_base_url()
        );
        let (doc, base) = self.get_doc(url).await?;
        self.parse_list_page(&doc, &base, false)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{}/manga-list/latest-manga?page={page}",
            self.current_base_url()
        );
        let (doc, base) = self.get_doc(url).await?;
        self.parse_list_page(&doc, &base, false)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(parsed) = Url::parse(query.trim())
            && matches!(parsed.scheme(), "http" | "https")
        {
            let (doc, base) = self.get_doc(parsed.into()).await?;
            let manga = self.parse_manga_details(&doc, &base)?;
            return Ok(MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            });
        }

        let base_url = self.current_base_url();
        let legacy = self.use_legacy();
        let url_str = if legacy {
            if query.trim().is_empty() {
                let sort_idx = select_index(filters, 2);
                let status_idx = select_index(filters, 3);
                let genre_idx = select_index(filters, 4);
                let sort = SORT_LEGACY.get(sort_idx).map(|(v, _)| *v);
                let status = STATUS_OPTIONS.get(status_idx).map(|(v, _)| *v);
                let genre = GENRE_OPTIONS.get(genre_idx).map(|(v, _)| *v);
                let mut url = Url::parse(&format!("{base_url}/genre"))
                    .map_err(|e| SourceError::Other(format!("invalid url: {e}")))?;
                if let Some(g) = genre
                    && let Ok(mut segs) = url.path_segments_mut()
                {
                    segs.push(g);
                }
                {
                    let mut qp = url.query_pairs_mut();
                    if let (Some(s), Some(st)) = (sort, status)
                        && let Some(id) = legacy_filter_id(s, st)
                    {
                        qp.append_pair("filter", id);
                    }
                    qp.append_pair("page", &page.to_string());
                }
                url.into()
            } else {
                let mut url = Url::parse(&format!("{base_url}/search/story"))
                    .map_err(|e| SourceError::Other(format!("invalid url: {e}")))?;
                if let Ok(mut segs) = url.path_segments_mut() {
                    segs.push(&normalize_search_query(query));
                }
                url.query_pairs_mut().append_pair("page", &page.to_string());
                url.into()
            }
        } else if query.trim().is_empty() {
            let sort_idx = select_index(filters, 2);
            let status_idx = select_index(filters, 3);
            let genre_idx = select_index(filters, 4);
            let sort = SORT_MODERN.get(sort_idx).map(|(v, _)| *v);
            let status = STATUS_OPTIONS
                .get(status_idx)
                .map(|(v, _)| *v)
                .filter(|&v| v != "all");
            let genre = GENRE_OPTIONS
                .get(genre_idx)
                .map(|(v, _)| *v)
                .filter(|&v| v != "all");
            if status.is_none() && genre.is_none() && (sort.is_none() || sort == Some("latest")) {
                return self.latest(page).await;
            }
            let mut url = Url::parse(&format!("{base_url}/search"))
                .map_err(|e| SourceError::Other(format!("invalid url: {e}")))?;
            {
                let mut qp = url.query_pairs_mut();
                if let Some(st) = status {
                    qp.append_pair("status", st);
                }
                if let Some(g) = genre {
                    qp.append_pair("genres", g);
                }
                if let Some(s) = sort {
                    qp.append_pair("sort", s);
                }
                qp.append_pair("page", &page.to_string());
            }
            url.into()
        } else {
            let mut url = Url::parse(&format!("{base_url}/search"))
                .map_err(|e| SourceError::Other(format!("invalid url: {e}")))?;
            url.query_pairs_mut()
                .append_pair("q", query.trim())
                .append_pair("page", &page.to_string());
            url.into()
        };

        let (doc, base) = self.get_doc(url_str).await?;
        self.parse_list_page(&doc, &base, true)
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters(self.use_legacy()))
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut updated_manga = if fetch_details {
            let url = self.checked_manga_url(&mut manga)?;
            let (doc, base) = self.get_doc(url).await?;
            self.parse_manga_details(&doc, &base)?
        } else {
            manga.clone()
        };
        updated_manga.initialized = true;
        let mut for_chapters = updated_manga.clone();
        let updated_chapters = if fetch_chapters {
            self.fetch_chapters(&mut for_chapters).await?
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
        let manga_url = match manga {
            Some(m) => {
                let mut cloned = m.clone();
                Some(self.checked_manga_url(&mut cloned)?)
            }
            None => None,
        };
        let base_url = self.current_base_url();
        let chapter_urls = chapters
            .iter()
            .map(|c| {
                if c.url.starts_with("http") {
                    Some(c.url.clone())
                } else {
                    Some(format!("{base_url}{}", c.url))
                }
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = if chapter.url.starts_with("http") {
            chapter.url.clone()
        } else {
            format!("{}{}", self.current_base_url(), chapter.url)
        };
        let (doc, base) = self.get_doc(chapter_url).await?;
        let location = base.to_string();
        let data_page_sel = sel("div[data-page]")?;
        let urls: Vec<String> = if doc.select(&data_page_sel).next().is_none() {
            let script_sel = sel("script")?;
            let content: String = doc
                .select(&script_sel)
                .map(|el| el.text().collect::<String>())
                .filter(|s| s.contains("cdns ="))
                .collect::<Vec<_>>()
                .join("\n");
            let mut cdns = extract_js_array(&content, CDNS_RE.as_ref());
            cdns.extend(extract_js_array(&content, BACKUP_RE.as_ref()));
            let chapter_images = extract_js_array(&content, CHAPTER_IMAGES_RE.as_ref());

            if !cdns.is_empty()
                && let Ok(mut guard) = self.cdns.lock()
            {
                for cdn in &cdns {
                    if !guard.contains(cdn) {
                        guard.push(cdn.clone());
                    }
                }
            }

            if !chapter_images.is_empty() && !cdns.is_empty() {
                if let Ok(base_cdn) = Url::parse(
                    cdns.first()
                        .ok_or_else(|| SourceError::Other("invalid cdns index".to_owned()))?,
                ) {
                    chapter_images
                        .into_iter()
                        .map(|path| {
                            let mut u = base_cdn.clone();
                            let normalized = format!("/{path}").replace("//", "/");
                            u.set_path(&normalized);
                            u.into()
                        })
                        .collect()
                } else {
                    Vec::new()
                }
            } else {
                doc.select(&sel("div.container-chapter-reader > img")?)
                    .map(|img| abs_url(&base, img, "src"))
                    .collect()
            }
        } else {
            doc.select(&sel("div[data-page] > img")?)
                .map(|img| abs_url(&base, img, "src"))
                .collect()
        };

        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(i, image_url)| Page {
                index: i32::try_from(i).unwrap_or(i32::MAX),
                url: location.clone(),
                image_url: Some(image_url),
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
            Some(u) if !u.is_empty() => u.clone(),
            _ => self.image_url(page).await?,
        };
        let referer = format!("{}/", self.current_base_url());
        let first = self
            .net
            .send(Request::get(&url).header("Referer", &referer))
            .await;
        if let Ok(resp) = first
            && (200..300).contains(&resp.code)
        {
            let fetched = resp.into_fetched();
            if let Some(tx) = progress {
                let _progress_sent = tx.send(100).await;
            }
            return Ok(fetched);
        }

        let cdns = self.cdns.lock().map_or_default(|g| g.clone());
        if let Ok(orig) = Url::parse(&url) {
            for cdn in cdns {
                if let Ok(mut alt) = Url::parse(&cdn) {
                    alt.set_path(orig.path());
                    alt.set_fragment(orig.fragment());
                    if let Ok(resp) = self
                        .net
                        .send(Request::get(alt.as_str()).header("Referer", &referer))
                        .await
                        && (200..300).contains(&resp.code)
                    {
                        let fetched = resp.into_fetched();
                        if let Some(tx) = progress {
                            let _progress_sent = tx.send(100).await;
                        }
                        return Ok(fetched);
                    }
                }
            }
        }
        Err(SourceError::Other("All CDN attempts failed.".to_owned()))
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url).header("Referer", format!("{}/", self.current_base_url())))
            .await?
            .success()?
            .into_fetched())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.current_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        let offset = usize::from(self.config.mirrors.len() > 1);
        if let Ok(mut guard) = self.prefs.lock() {
            if offset == 1 && position == 0 {
                if let PrefValue::Text(v) = value {
                    guard.mirror = v
                        .parse::<usize>()
                        .unwrap_or(0)
                        .min(self.config.mirrors.len() - 1);
                }
            } else if position == offset {
                if let PrefValue::Bool(v) = value {
                    guard.merge_images = v;
                }
            } else if position == offset + 1
                && let PrefValue::Bool(v) = value
            {
                guard.force_modern_layout = v;
            }
        }
        Ok(self.current_preferences())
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

fn next_td_after_own_text(info: ElementRef<'_>, td_sel: &Selector, needle: &str) -> Option<String> {
    for td in info.select(td_sel) {
        if own_text(td).to_lowercase().contains(needle)
            && let Some(next) = td.next_siblings().find_map(ElementRef::wrap)
            && next.value().name() == "td"
        {
            return Some(jsoup_text(next));
        }
    }
    None
}

fn next_td_links_after_own_text(
    info: ElementRef<'_>,
    td_sel: &Selector,
    a_sel: &Selector,
    needle: &str,
) -> Vec<String> {
    for td in info.select(td_sel) {
        if own_text(td).to_lowercase().contains(needle)
            && let Some(next) = td.next_siblings().find_map(ElementRef::wrap)
            && next.value().name() == "td"
        {
            return next.select(a_sel).map(jsoup_text).collect();
        }
    }
    Vec::new()
}

fn sibling_span_texts(info: ElementRef<'_>, span_sel: &Selector, needle: &str) -> Vec<String> {
    let mut out = Vec::new();
    for span in info.select(span_sel) {
        if own_text(span)
            .to_lowercase()
            .contains(&needle.to_lowercase())
            && let Some(next) = span.next_siblings().find_map(ElementRef::wrap)
            && next.value().name() == "span"
        {
            let t = jsoup_text(next);
            if !t.is_empty() {
                out.push(t);
            }
        }
    }
    out
}

fn parse_status(text: &str) -> i32 {
    if text.contains("Ongoing") {
        STATUS_ONGOING
    } else if text.contains("Completed") {
        STATUS_COMPLETED
    } else {
        STATUS_UNKNOWN
    }
}

fn parse_chapter_date(raw: Option<&str>) -> i64 {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return 0;
    };
    if let Ok(dt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S") {
        return dt.and_utc().timestamp_millis();
    }
    DateTime::parse_from_rfc3339(s).map_or(0, |dt| dt.with_timezone(&Utc).timestamp_millis())
}

fn extract_js_array(script: &str, re: Option<&Regex>) -> Vec<String> {
    let Some(caps) = re.and_then(|r| r.captures(script)) else {
        return Vec::new();
    };
    let Some(inner) = caps.get(1) else {
        return Vec::new();
    };
    inner
        .as_str()
        .split(',')
        .map(|item| {
            item.trim()
                .trim_matches('"')
                .replace("\\/", "/")
                .trim_end_matches('/')
                .to_owned()
        })
        .filter(|s| !s.is_empty())
        .collect()
}

#[must_use]
pub fn normalize_search_query(query: &str) -> String {
    let mut out = String::with_capacity(query.len());
    for ch in query.to_lowercase().chars() {
        let mapped = match ch {
            'à' | 'á' | 'ạ' | 'ả' | 'ã' | 'â' | 'ầ' | 'ấ' | 'ậ' | 'ẩ' | 'ẫ' | 'ă' | 'ằ' | 'ắ'
            | 'ặ' | 'ẳ' | 'ẵ' => 'a',
            'è' | 'é' | 'ẹ' | 'ẻ' | 'ẽ' | 'ê' | 'ề' | 'ế' | 'ệ' | 'ể' | 'ễ' => {
                'e'
            }
            'ì' | 'í' | 'ị' | 'ỉ' | 'ĩ' => 'i',
            'ò' | 'ó' | 'ọ' | 'ỏ' | 'õ' | 'ô' | 'ồ' | 'ố' | 'ộ' | 'ổ' | 'ỗ' | 'ơ' | 'ờ' | 'ớ'
            | 'ợ' | 'ở' | 'ỡ' => 'o',
            'ù' | 'ú' | 'ụ' | 'ủ' | 'ũ' | 'ư' | 'ừ' | 'ứ' | 'ự' | 'ử' | 'ữ' => {
                'u'
            }
            'ỳ' | 'ý' | 'ỵ' | 'ỷ' | 'ỹ' => 'y',
            'đ' => 'd',
            '!' | '@' | '%' | '^' | '*' | '(' | ')' | '+' | '=' | '<' | '>' | '?' | '/' | ','
            | '.' | ':' | ';' | '\'' | ' ' | '"' | '&' | '#' | '[' | ']' | '~' | '-' | '$'
            | '_' => '_',
            other => other,
        };
        out.push(mapped);
    }
    let mut collapsed = String::with_capacity(out.len());
    let mut prev_us = false;
    for ch in out.chars() {
        if ch == '_' {
            if !prev_us {
                collapsed.push('_');
                prev_us = true;
            }
        } else {
            collapsed.push(ch);
            prev_us = false;
        }
    }
    collapsed.trim_matches('_').to_owned()
}

fn title_to_slug(title: &str) -> String {
    let lower = title.to_lowercase();
    let stripped = NON_SLUG_RE.as_ref().map_or_else(
        || lower.clone(),
        |re| re.replace_all(&lower, "").into_owned(),
    );
    let trimmed = stripped.trim();
    let dashed = SLUG_SEP_RE.as_ref().map_or_else(
        || trimmed.to_owned(),
        |re| re.replace_all(trimmed, "-").into_owned(),
    );
    dashed.trim_matches('-').to_owned()
}

fn description_to_markdown(el: ElementRef<'_>) -> String {
    let mut raw = String::new();
    append_desc_children(el, &mut raw);
    let mut cleaned = String::with_capacity(raw.len());
    for (i, line) in raw.split('\n').enumerate() {
        if i > 0 {
            cleaned.push('\n');
        }
        let mut prev_ws = false;
        for ch in line.trim().chars() {
            if matches!(ch, ' ' | '\t') {
                if !prev_ws {
                    cleaned.push(' ');
                    prev_ws = true;
                }
            } else {
                cleaned.push(ch);
                prev_ws = false;
            }
        }
    }
    let collapsed = BLANK_LINES_RE.as_ref().map_or_else(
        || cleaned.clone(),
        |re| re.replace_all(&cleaned, "\n\n").into_owned(),
    );
    collapsed.trim().to_owned()
}

fn append_desc_children(parent: ElementRef<'_>, out: &mut String) {
    for node in parent.children() {
        match node.value() {
            Node::Text(t) => {
                let normalized = t.text.as_ref().replace("\r\n", "\n").replace('\r', "\n");
                for (i, line) in normalized.split('\n').enumerate() {
                    if i > 0 {
                        out.push('\n');
                    }
                    out.push_str(&escape_markdown(line));
                }
            }
            Node::Element(_) => {
                if let Some(el) = ElementRef::wrap(node) {
                    match el.value().name() {
                        "h2" | "script" | "style" => {}
                        "br" => out.push('\n'),
                        "p" | "div" | "blockquote" | "li" => {
                            out.push_str("\n\n");
                            append_desc_children(el, out);
                            out.push_str("\n\n");
                        }
                        _ => append_desc_children(el, out),
                    }
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_search_queries_like_kotlin() {
        assert_eq!(normalize_search_query("One Piece!"), "one_piece");
        assert_eq!(
            normalize_search_query("Đấu Phá Thương Khung"),
            "dau_pha_thuong_khung"
        );
    }

    #[test]
    fn parses_chapter_dates() {
        assert_eq!(
            parse_chapter_date(Some("2025-12-22 19:57:22")),
            1_766_433_442_000
        );
        assert_eq!(parse_chapter_date(None), 0);
    }

    #[test]
    fn extracts_cdn_and_image_arrays() {
        let js = r#"var cdns = ["https:\/\/img1.example\/", "https:\/\/img2.example\/"]; var chapterImages = ["a\/1.webp", "a\/2.webp"];"#;
        assert_eq!(
            extract_js_array(js, CDNS_RE.as_ref()),
            vec!["https://img1.example", "https://img2.example"]
        );
        assert_eq!(
            extract_js_array(js, CHAPTER_IMAGES_RE.as_ref()),
            vec!["a/1.webp", "a/2.webp"]
        );
    }
}
