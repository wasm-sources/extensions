pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

use crate::sites::{Quirk, Site};

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;

static TOKEN_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"['"]_token['"]\s*:\s*['"]([0-9A-Za-z]+)['"]"#).ok());
static DRIVE_ID_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"drive\.google\.com/(?:uc\?(?:.*&)?id=|file/d/|open\?id=)([A-Za-z0-9_-]{10,})").ok()
});
static BLANK_LINES_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n{3,}").ok());

const DETAIL_AUTHOR: &[&str] = &[
    "author(s)",
    "autor(es)",
    "auteur(s)",
    "著作",
    "yazar(lar)",
    "mangaka(lar)",
    "pengarang/penulis",
    "pengarang",
    "penulis",
    "autor",
    "المؤلف",
    "перевод",
    "autor/autorzy",
];
const DETAIL_ARTIST: &[&str] = &[
    "artist(s)",
    "artiste(s)",
    "sanatçi(lar)",
    "artista(s)",
    "artist(s)/ilustrator",
    "الرسام",
    "seniman",
    "rysownik/rysownicy",
    "artista",
];
const DETAIL_GENRE: &[&str] = &[
    "categories",
    "categorías",
    "catégories",
    "ジャンル",
    "kategoriler",
    "categorias",
    "kategorie",
    "التصنيفات",
    "жанр",
    "kategori",
    "tagi",
    "género",
];
const DETAIL_STATUS: &[&str] = &[
    "status",
    "statut",
    "estado",
    "状態",
    "durum",
    "الحالة",
    "статус",
];
const DETAIL_STATUS_COMPLETE: &[&str] = &[
    "complete",
    "مكتملة",
    "complet",
    "completo",
    "zakończone",
    "concluído",
    "finalizado",
];
const DETAIL_STATUS_ONGOING: &[&str] = &[
    "ongoing",
    "مستمرة",
    "en cours",
    "em lançamento",
    "prace w toku",
    "ativo",
    "em andamento",
    "activo",
    "publicándose",
    "publicandose",
];
const DETAIL_STATUS_DROPPED: &[&str] = &["dropped"];

const ALPHA_CHARS: &str = "#ABCDEFGHIJKLMNOPQRSTUVWXYZ";

#[derive(Deserialize)]
struct SearchResultDto {
    #[serde(default)]
    suggestions: Vec<SuggestionDto>,
}

#[derive(Deserialize)]
struct SuggestionDto {
    value: String,
    data: String,
}

#[derive(Clone, Debug, Default)]
struct FilterData {
    categories: Vec<(String, String)>,
    statuses: Vec<(String, String)>,
    tags: Vec<(String, String)>,
    sort_options: Vec<(String, String)>,
}

struct I18n {
    filter_warning: &'static str,
    category: &'static str,
    status: &'static str,
    type_title: &'static str,
    year: &'static str,
    author: &'static str,
    tag: &'static str,
    title_begins_with: &'static str,
    sort_by: &'static str,
}

fn i18n_for(lang: &str) -> I18n {
    if lang == "es" {
        I18n {
            filter_warning: "Ignorados si se realiza una búsqueda textual",
            category: "Categoría",
            status: "Estado",
            type_title: "Tipo",
            year: "Año de lanzamiento",
            author: "Autor",
            tag: "Etiqueta",
            title_begins_with: "El título comienza con",
            sort_by: "Ordenar por",
        }
    } else {
        I18n {
            filter_warning: "Ignored if using text search",
            category: "Category",
            status: "Status",
            type_title: "Type",
            year: "Year of release",
            author: "Author",
            tag: "Tag",
            title_begins_with: "Title begins with",
            sort_by: "Sort by",
        }
    }
}

pub struct MMRCMS {
    config: Site,
    info: SourceInfo,
    net: Net,
    _now: Arc<dyn Fn() -> i64 + Send + Sync>,
    filter_data: Mutex<Option<FilterData>>,
}

impl MMRCMS {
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
            info,
            net,
            _now: now,
            filter_data: Mutex::new(None),
        }
    }

    fn base_url(&self) -> &str {
        self.config.base_url.trim_end_matches('/')
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let normalized = Url::parse(&url).map_or(url, Into::into);
        let req = Request::get(normalized).header("Referer", format!("{}/", self.base_url()));
        let resp = self.net.send(req).await?.success()?;
        let base = Url::parse(&resp.url)
            .map_err(|e| SourceError::Other(format!("invalid url {}: {e}", resp.url)))?;
        Ok((Html::parse_document(&resp.text()), base))
    }

    fn guess_cover(&self, manga_url: &str, url: Option<String>) -> String {
        match url {
            Some(u) if !u.is_empty() && !u.ends_with("no-image.png") => u,
            _ => {
                let slug = manga_url.rsplit('/').next().unwrap_or(manga_url);
                format!(
                    "{}/uploads/manga/{slug}/cover/cover_250x350.jpg",
                    self.base_url()
                )
            }
        }
    }

    fn parse_default_list(
        &self,
        doc: &Html,
        base: &Url,
        selector: &str,
        next_selector: &str,
        dedup: bool,
    ) -> Result<MangasPage, SourceError> {
        let item_sel = sel(selector)?;
        let anchor_sel = sel(".media-heading a, .manga-heading a")?;
        let img_sel = sel("img")?;
        let mut seen = HashSet::new();
        let mut mangas = Vec::new();
        for el in doc.select(&item_sel) {
            let Some(anchor) = el.select(&anchor_sel).next() else {
                continue;
            };
            let url = strip_domain(&abs_url(base, anchor, "href"));
            if dedup && !seen.insert(url.clone()) {
                continue;
            }
            let title = Some(jsoup_text(anchor));
            let img = el.select(&img_sel).next().map(|i| img_attr(i, base));
            let thumbnail_url = Some(self.guess_cover(&url, img));
            mangas.push(SManga {
                url,
                title,
                thumbnail_url,
                ..SManga::default()
            });
        }
        let has_next_page = doc.select(&sel(next_selector)?).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn parse_rco_list(&self, doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
        let item_sel = sel("div.comic-list-layout .grid > .group")?;
        let anchor_sel = sel("a.block.text-sm.font-semibold")?;
        let img_sel = sel("img")?;
        let mut mangas = Vec::new();
        for el in doc.select(&item_sel) {
            let Some(anchor) = el.select(&anchor_sel).next() else {
                continue;
            };
            let url = strip_domain(&abs_url(base, anchor, "href"));
            let title = Some(jsoup_text(anchor));
            let src = el
                .select(&img_sel)
                .next()
                .and_then(|i| i.attr("src"))
                .map(ToOwned::to_owned);
            let thumbnail_url = Some(self.guess_cover(&url, src));
            mangas.push(SManga {
                url,
                title,
                thumbnail_url,
                ..SManga::default()
            });
        }
        let has_next_page = doc.select(&sel("nav a[rel=next]")?).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn parse_search_directory(
        &self,
        suggestions: &[SuggestionDto],
        page: i32,
    ) -> Result<MangasPage, SourceError> {
        let page_usize = usize::try_from(page.max(1)).unwrap_or(1);
        let start = (page_usize - 1) * 24;
        let end = (page_usize * 24).min(suggestions.len());
        if start > end {
            return Err(SourceError::Other(format!(
                "fromIndex({start}) > toIndex({end})"
            )));
        }
        let slice = suggestions
            .get(start..end)
            .ok_or_else(|| SourceError::Other("invalid suggestions index".to_owned()))?;
        let scanvf = self.config.has_quirk(Quirk::ScanVfDirectoryUrls);
        let mangas = slice
            .iter()
            .map(|s| {
                let url = if scanvf {
                    format!("/{}", s.data)
                } else {
                    format!("/{}/{}", self.config.item_path, s.data)
                };
                let thumbnail_url = Some(self.guess_cover(&url, None));
                SManga {
                    url,
                    title: Some(s.value.clone()),
                    thumbnail_url,
                    ..SManga::default()
                }
            })
            .collect();
        let has_next_page = (page_usize + 1) * 24 <= suggestions.len();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn parse_manga_details(&self, doc: &Html, base: &Url) -> Result<SManga, SourceError> {
        if self.config.has_quirk(Quirk::ReadComicsOnlineLayout) {
            return self.parse_rco_details(doc, base);
        }

        let title = doc
            .select(&sel(&self.config.details_title_selector)?)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let cover_el = doc
            .select(&sel(".row img.img-responsive")?)
            .next()
            .map(|i| img_attr(i, base));
        let thumbnail_url = Some(self.guess_cover(base.as_str(), cover_el));
        let description = doc
            .select(&sel(".row .well")?)
            .next()
            .map(well_description)
            .filter(|s| !s.is_empty());

        let mut author = None;
        let mut artist = None;
        let mut genre = None;
        let mut status = STATUS_UNKNOWN;

        let a_sel = sel("a")?;
        for dt in doc.select(&sel(".row .dl-horizontal dt")?) {
            let label = jsoup_text(dt).to_lowercase();
            let key = label.strip_suffix(':').unwrap_or(&label);
            let next = dt.next_siblings().find_map(ElementRef::wrap);
            if DETAIL_AUTHOR.contains(&key) {
                author = next.map(jsoup_text).filter(|s| !s.is_empty());
            } else if DETAIL_ARTIST.contains(&key) {
                artist = next.map(jsoup_text).filter(|s| !s.is_empty());
            } else if DETAIL_GENRE.contains(&key) {
                let g: Vec<String> =
                    next.map_or_default(|dd| dd.select(&a_sel).map(jsoup_text).collect());
                genre = if g.is_empty() {
                    None
                } else {
                    Some(g.join(", "))
                };
            } else if DETAIL_STATUS.contains(&key) {
                let st = next.map(|dd| jsoup_text(dd).to_lowercase());
                status = match st.as_deref() {
                    Some(s) if DETAIL_STATUS_COMPLETE.contains(&s) => STATUS_COMPLETED,
                    Some(s) if DETAIL_STATUS_ONGOING.contains(&s) => STATUS_ONGOING,
                    Some(s) if DETAIL_STATUS_DROPPED.contains(&s) => STATUS_CANCELLED,
                    _ => STATUS_UNKNOWN,
                };
            }
        }

        if self.config.has_quirk(Quirk::OnmaDetails) {
            let div_text_sel = sel("div.text")?;
            let div_a_sel = sel("div.text a")?;
            for h3 in doc.select(&sel(".panel-body h3")?) {
                let raw = own_text(h3).to_lowercase();
                let key = raw.strip_suffix(" :").unwrap_or(&raw);
                if DETAIL_AUTHOR.contains(&key) {
                    author = h3
                        .select(&div_text_sel)
                        .next()
                        .map(jsoup_text)
                        .filter(|s| !s.is_empty());
                } else if DETAIL_ARTIST.contains(&key) {
                    artist = h3
                        .select(&div_text_sel)
                        .next()
                        .map(jsoup_text)
                        .filter(|s| !s.is_empty());
                } else if DETAIL_GENRE.contains(&key) {
                    let g: Vec<String> = h3.select(&div_a_sel).map(jsoup_text).collect();
                    genre = if g.is_empty() {
                        None
                    } else {
                        Some(g.join(", "))
                    };
                } else if DETAIL_STATUS.contains(&key) {
                    let st = h3.select(&div_text_sel).next().map(jsoup_text);
                    status = match st.as_deref() {
                        Some(s) if DETAIL_STATUS_COMPLETE.contains(&s) => STATUS_COMPLETED,
                        Some(s) if DETAIL_STATUS_ONGOING.contains(&s) => STATUS_ONGOING,
                        Some(s) if DETAIL_STATUS_DROPPED.contains(&s) => STATUS_CANCELLED,
                        _ => STATUS_UNKNOWN,
                    };
                }
            }
        }

        Ok(SManga {
            url: String::new(),
            title: Some(title),
            author,
            artist,
            description,
            genre,
            status,
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        })
    }

    fn parse_rco_details(&self, doc: &Html, base: &Url) -> Result<SManga, SourceError> {
        let title = doc
            .select(&sel("h1.text-2xl")?)
            .next()
            .map_or_default(jsoup_text);
        let cover = doc
            .select(&sel("img.w-full.rounded-xl")?)
            .next()
            .map(|i| img_attr(i, base));
        let thumbnail_url = Some(self.guess_cover(base.as_str(), cover));

        let h3_sel = sel("h3")?;
        let p_sel = sel("p")?;
        let description = doc
            .select(&sel("div")?)
            .find(|div| {
                div.select(&h3_sel)
                    .any(|h| jsoup_text(h).contains("Synopsis"))
            })
            .and_then(|div| div.select(&p_sel).next())
            .map(jsoup_text);

        let status = doc
            .select(&sel("div.flex.flex-wrap.gap-2 span.rounded-full")?)
            .next()
            .map(|s| jsoup_text(s).to_lowercase())
            .map_or(STATUS_UNKNOWN, |st| {
                if DETAIL_STATUS_COMPLETE.contains(&st.as_str()) {
                    STATUS_COMPLETED
                } else if DETAIL_STATUS_ONGOING.contains(&st.as_str()) {
                    STATUS_ONGOING
                } else if DETAIL_STATUS_DROPPED.contains(&st.as_str()) {
                    STATUS_CANCELLED
                } else {
                    STATUS_UNKNOWN
                }
            });

        let a_sel = sel("a")?;
        let mut genres = Vec::new();
        for div in doc.select(&sel("dl div")?) {
            if jsoup_text(div).contains("Genres:") {
                genres.extend(div.select(&a_sel).map(jsoup_text));
            }
        }
        let span_sel = sel("span")?;
        let mut authors = Vec::new();
        for div in doc.select(&sel("div")?) {
            if div
                .select(&span_sel)
                .any(|s| jsoup_text(s).contains("Author:"))
            {
                authors.extend(div.select(&a_sel).map(jsoup_text));
            }
        }

        Ok(SManga {
            url: String::new(),
            title: Some(title),
            author: Some(authors.join(", ")),
            artist: None,
            description,
            genre: Some(genres.join(", ")),
            status,
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        })
    }

    fn parse_chapters(&self, doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
        let manga_title = doc
            .select(&sel(&self.config.details_title_selector)?)
            .next()
            .map_or_default(jsoup_text);

        if self.config.has_quirk(Quirk::ReadComicsOnlineLayout) {
            let mut chapters = Vec::new();
            let name_sel = sel(".text-brand-400")?;
            let date_sel = sel(".text-slate-500")?;
            for a in doc.select(&sel(".overflow-hidden.border-ink-600 > a")?) {
                let ch_name = a
                    .select(&name_sel)
                    .next()
                    .map_or_else(|| jsoup_text(a), jsoup_text);
                let date_str = a.select(&date_sel).next().map(jsoup_text);
                chapters.push(SChapter {
                    url: strip_domain(&abs_url(base, a, "href")),
                    name: self.clean_chapter_name(&manga_title, &ch_name),
                    date_upload: parse_mmrcms_date(date_str.as_deref(), true),
                    chapter_number: -1.0,
                    scanlator: None,
                    memo: Map::new(),
                    ..Default::default()
                });
            }
            return Ok(chapters);
        }

        let wrapper_sel = sel(".chapter-title-rtl")?;
        let a_sel = sel("a")?;
        let date_sel = sel(".date-chapter-title-rtl")?;
        let mut chapters = Vec::new();
        for li in doc.select(&sel("ul.chapters > li:not(.btn)")?) {
            let Some(wrapper) = li.select(&wrapper_sel).next() else {
                continue;
            };
            let Some(anchor) = wrapper.select(&a_sel).next() else {
                continue;
            };
            let date_str = li.select(&date_sel).next().map(jsoup_text);
            chapters.push(SChapter {
                url: strip_domain(&abs_url(base, anchor, "href")),
                name: self.clean_chapter_name(&manga_title, &jsoup_text(wrapper)),
                date_upload: parse_mmrcms_date(date_str.as_deref(), false),
                chapter_number: -1.0,
                scanlator: None,
                memo: Map::new(),
                ..Default::default()
            });
        }
        Ok(chapters)
    }

    fn clean_chapter_name(&self, manga_title: &str, raw_name: &str) -> String {
        let target = format!("{}{manga_title}", self.config.chapter_name_prefix);
        let initial = raw_name.replacen(&target, self.config.resolved_chapter_string(), 1);
        match initial.split_once(':') {
            Some((left, right)) => {
                let l = left.trim();
                let r = right.trim();
                if l == r {
                    l.to_owned()
                } else {
                    format!("{l}: {r}")
                }
            }
            None => initial.trim().to_owned(),
        }
    }

    async fn ensure_filter_data(&self) -> Result<FilterData, SourceError> {
        if let Ok(guard) = self.filter_data.lock()
            && let Some(data) = guard.as_ref()
        {
            return Ok(data.clone());
        }
        let data = if self.config.supports_advanced_search {
            let (doc, _) = self
                .get_doc(format!("{}/advanced-search", self.base_url()))
                .await?;
            FilterData {
                categories: select_options(&doc, "select[name='categories[]'] option")?,
                statuses: select_options(&doc, "select[name='status[]'] option")?,
                tags: select_options(&doc, "select[name='types[]'] option")?,
                sort_options: Vec::new(),
            }
        } else {
            let (doc, base) = self
                .get_doc(format!(
                    "{}/{}-list",
                    self.base_url(),
                    self.config.item_path
                ))
                .await?;
            let categories = doc
                .select(&sel("a.category")?)
                .filter_map(|a| {
                    let href = abs_url(&base, a, "href");
                    let u = Url::parse(&href).ok()?;
                    let cat = u.query_pairs().find(|(k, _)| k == "cat")?.1.into_owned();
                    Some((jsoup_text(a), cat))
                })
                .collect();
            let tags = doc
                .select(&sel("div.tag-links a")?)
                .filter_map(|a| {
                    let href = abs_url(&base, a, "href");
                    let u = Url::parse(&href).ok()?;
                    let last = u.path_segments()?.next_back()?.to_owned();
                    Some((jsoup_text(a), last))
                })
                .collect();
            let input_sel = sel("input")?;
            let sort_options = doc
                .select(&sel("#sort-types label")?)
                .filter_map(|label| {
                    let input = label.select(&input_sel).next()?;
                    let id = input.attr("id")?.to_owned();
                    Some((own_text(label), id))
                })
                .collect();
            FilterData {
                categories,
                statuses: Vec::new(),
                tags,
                sort_options,
            }
        };
        if let Ok(mut guard) = self.filter_data.lock() {
            *guard = Some(data.clone());
        }
        Ok(data)
    }
}

#[async_trait]
impl Source for MMRCMS {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        if self.config.has_quirk(Quirk::ReadComicsOnlineLayout) {
            let url = format!("{}/comic-list?sort=views&page={page}", self.base_url());
            let (doc, base) = self.get_doc(url).await?;
            return self.parse_rco_list(&doc, &base);
        }
        let url = if self.config.has_quirk(Quirk::UtsukushiiPopularUrl) {
            format!("{}/manga-list?page={page}", self.base_url())
        } else {
            format!(
                "{}/filterList?page={page}&sortBy=views&asc=false",
                self.base_url()
            )
        };
        let (doc, base) = self.get_doc(url).await?;
        self.parse_default_list(
            &doc,
            &base,
            &self.config.search_manga_selector,
            ".pagination a[rel=next]",
            false,
        )
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        if self.config.has_quirk(Quirk::ReadComicsOnlineLayout) {
            let url = format!("{}/comic-list?sort=latest&page={page}", self.base_url());
            let (doc, base) = self.get_doc(url).await?;
            return self.parse_rco_list(&doc, &base);
        }
        let url = format!("{}/latest-release?page={page}", self.base_url());
        let (doc, base) = self.get_doc(url).await?;
        self.parse_default_list(
            &doc,
            &base,
            "div.mangalist div.manga-item",
            ".pagination a[rel=next]",
            true,
        )
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Keep the site-specific parsing branches together"
    )]
    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(parsed) = Url::parse(query.trim())
            && matches!(parsed.scheme(), "http" | "https")
            && let Ok(base) = Url::parse(self.base_url())
            && parsed.host_str().map(|h| h.trim_start_matches("www."))
                == base.host_str().map(|h| h.trim_start_matches("www."))
        {
            let segs: Vec<&str> = parsed.path_segments().map_or_default(Iterator::collect);
            if segs.len() >= 2
                && *segs
                    .first()
                    .ok_or_else(|| SourceError::Other("invalid segs index".to_owned()))?
                    == self.config.item_path
            {
                let manga_url = format!(
                    "/{}/{}",
                    self.config.item_path,
                    *segs
                        .get(1)
                        .ok_or_else(|| SourceError::Other("invalid segs index".to_owned()))?
                );
                let manga = SManga {
                    url: manga_url.clone(),
                    ..SManga::default()
                };
                let mut updated = self.manga_update(manga, Vec::new(), true, false).await?;
                updated.manga.url = manga_url;
                return Ok(MangasPage {
                    mangas: vec![updated.manga],
                    has_next_page: false,
                });
            }
            return Ok(MangasPage::default());
        }

        if self.config.has_quirk(Quirk::ReadComicsOnlineLayout) {
            let mut url = Url::parse(&format!("{}/advanced-search", self.base_url()))
                .map_err(|e| SourceError::Other(format!("invalid url: {e}")))?;
            url.query_pairs_mut()
                .append_pair("name", query)
                .append_pair("page", &page.to_string());
            let (doc, base) = self.get_doc(url.into()).await?;
            let img_sel = sel("img")?;
            let p_sel = sel("p")?;
            let mut mangas = Vec::new();
            for el in doc.select(&sel("div a")?) {
                let Some(img) = el.select(&img_sel).next() else {
                    continue;
                };
                let Some(p) = el.select(&p_sel).next() else {
                    continue;
                };
                mangas.push(SManga {
                    url: strip_domain(&abs_url(&base, el, "href")),
                    title: Some(jsoup_text(p)),
                    thumbnail_url: Some(abs_url(&base, img, "src")),
                    ..SManga::default()
                });
            }
            let has_next_page = doc.select(&sel("span a[rel=next]")?).next().is_some();
            return Ok(MangasPage {
                mangas,
                has_next_page,
            });
        }

        if query.is_empty() && self.config.supports_advanced_search {
            let token = {
                let (doc, _) = self
                    .get_doc(format!("{}/advanced-search", self.base_url()))
                    .await?;
                let script_sel = sel("script")?;
                doc.select(&script_sel)
                    .map(|el| el.text().collect::<String>())
                    .find(|s| s.contains("_token"))
                    .and_then(|s| {
                        TOKEN_RE
                            .as_ref()
                            .and_then(|re| re.captures(&s))
                            .and_then(|c| c.get(1))
                            .map(|m| m.as_str().to_owned())
                    })
            };
            let cached = self.filter_data.lock().ok().and_then(|g| g.clone());
            let mut param_url = Url::parse(self.base_url())
                .map_err(|e| SourceError::Other(format!("invalid url: {e}")))?;
            {
                let mut qp = param_url.query_pairs_mut();
                apply_advanced_filters(&mut qp, cached.as_ref(), filters);
            }
            let params = param_url.query().unwrap_or_default().to_owned();
            let body_bytes = {
                let mut form = form_urlencoded::Serializer::new(String::new());
                form.append_pair("params", &params);
                form.append_pair("page", &page.to_string());
                if let Some(tok) = token {
                    form.append_pair("_token", &tok);
                }
                form.finish().into_bytes()
            };
            let req = Request::post(format!("{}/advSearchFilter", self.base_url()), body_bytes)
                .header("Content-Type", "application/x-www-form-urlencoded")
                .header("Referer", format!("{}/", self.base_url()));
            let resp = self.net.send(req).await?.success()?;
            let base = Url::parse(&resp.url)
                .map_err(|e| SourceError::Other(format!("invalid url: {e}")))?;
            let doc = Html::parse_document(&resp.text());
            return self.parse_default_list(
                &doc,
                &base,
                &self.config.search_manga_selector,
                ".pagination a[rel=next]",
                false,
            );
        }

        if query.is_empty() {
            let mut url = Url::parse(&format!("{}/filterList", self.base_url()))
                .map_err(|e| SourceError::Other(format!("invalid url: {e}")))?;
            {
                let mut qp = url.query_pairs_mut();
                qp.append_pair("page", &page.to_string());
                let cached = self.filter_data.lock().ok().and_then(|g| g.clone());
                apply_basic_filters(&mut qp, cached.as_ref(), filters);
            }
            let (doc, base) = self.get_doc(url.into()).await?;
            return self.parse_default_list(
                &doc,
                &base,
                &self.config.search_manga_selector,
                ".pagination a[rel=next]",
                false,
            );
        }

        let mut url = Url::parse(&format!("{}/search", self.base_url()))
            .map_err(|e| SourceError::Other(format!("invalid url: {e}")))?;
        url.query_pairs_mut().append_pair("query", query);
        let req = Request::get(url.as_str()).header("Referer", format!("{}/", self.base_url()));
        let resp = self.net.send(req).await?.success()?;
        let dto: SearchResultDto = serde_json::from_str(&resp.text())
            .map_err(|e| SourceError::Other(format!("invalid search json: {e}")))?;
        self.parse_search_directory(&dto.suggestions, page)
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let i18n = i18n_for(&self.config.lang);
        let cached = self.filter_data.lock().ok().and_then(|g| g.clone());
        let fetched = cached.is_some();
        if !fetched && self.config.fetch_filter_options {
            let _preload = self.ensure_filter_data().await;
        }

        let mut out = vec![
            Filter::Header {
                name: i18n.filter_warning.to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
        ];

        if self.config.supports_advanced_search {
            if let Some(data) = cached.as_ref() {
                if !data.categories.is_empty() {
                    out.push(checkbox_group(i18n.category, &data.categories));
                }
                if !data.statuses.is_empty() {
                    out.push(checkbox_group(i18n.status, &data.statuses));
                }
                if !data.tags.is_empty() {
                    out.push(checkbox_group(i18n.type_title, &data.tags));
                }
            }
            out.push(Filter::Text {
                name: i18n.year.to_owned(),
                default: String::new(),
            });
            out.push(Filter::Text {
                name: i18n.author.to_owned(),
                default: String::new(),
            });
        } else {
            if let Some(data) = cached.as_ref()
                && !data.categories.is_empty()
            {
                let mut vals = vec!["Any".to_owned()];
                vals.extend(data.categories.iter().map(|(n, _)| n.clone()));
                out.push(Filter::Select {
                    name: i18n.category.to_owned(),
                    values: vals,
                    default: 0,
                });
            }
            let mut alpha = vec!["Any".to_owned()];
            alpha.extend(ALPHA_CHARS.chars().map(|c| c.to_string()));
            out.push(Filter::Select {
                name: i18n.title_begins_with.to_owned(),
                values: alpha,
                default: 0,
            });
            if let Some(data) = cached.as_ref() {
                if !data.tags.is_empty() {
                    let mut vals = vec!["Any".to_owned()];
                    vals.extend(data.tags.iter().map(|(n, _)| n.clone()));
                    out.push(Filter::Select {
                        name: i18n.tag.to_owned(),
                        values: vals,
                        default: 0,
                    });
                }
                if !data.sort_options.is_empty() {
                    out.push(Filter::Sort {
                        name: i18n.sort_by.to_owned(),
                        values: data.sort_options.iter().map(|(n, _)| n.clone()).collect(),
                        default: Some(SortSelection {
                            index: 0,
                            ascending: true,
                        }),
                    });
                }
            }
        }

        if !fetched && self.config.fetch_filter_options {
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
        let details = self.parse_manga_details(&doc, &base)?;
        let chapters = self.parse_chapters(&doc, &base)?;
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
        let base = self.base_url();
        let manga_url = manga.map(|m| format!("{base}{}", m.url));
        let chapter_urls = chapters
            .iter()
            .map(|c| Some(format!("{base}{}", c.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{}{}", self.base_url(), chapter.url);
        let (doc, base) = self.get_doc(url).await?;
        let selector = if self.config.has_quirk(Quirk::ReadComicsOnlineLayout) {
            "#reader-all img"
        } else {
            "#all > img.img-responsive"
        };
        let rewrite_drive = self.config.has_quirk(Quirk::GoogleDrivePageRewrite);
        let pages = doc
            .select(&sel(selector)?)
            .enumerate()
            .map(|(i, img)| {
                let mut img_url = img_attr(img, &base);
                if rewrite_drive
                    && let Some(id) = DRIVE_ID_RE
                        .as_ref()
                        .and_then(|re| re.captures(&img_url))
                        .and_then(|c| c.get(1))
                        .map(|m| m.as_str())
                {
                    img_url = format!("https://lh3.googleusercontent.com/d/{id}");
                }
                Page {
                    index: i32::try_from(i).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(img_url),
                    music_key: None,
                }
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
        let fetched = self.net.send(req).await?.success()?.into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        let req = Request::get(url).header("Referer", format!("{}/", self.base_url()));
        Ok(self.net.send(req).await?.success()?.into_fetched())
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

fn checkbox_group(name: &str, opts: &[(String, String)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: opts
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: label.clone(),
                default: false,
            })
            .collect(),
    }
}

fn select_options(doc: &Html, css: &str) -> Result<Vec<(String, String)>, SourceError> {
    Ok(doc
        .select(&sel(css)?)
        .map(|el| {
            (
                jsoup_text(el),
                el.attr("value").unwrap_or_default().to_owned(),
            )
        })
        .collect())
}

fn apply_advanced_filters(
    qp: &mut url::form_urlencoded::Serializer<'_, url::UrlQuery<'_>>,
    data: Option<&FilterData>,
    changes: &[FilterChange],
) {
    let mut pos = 2i32;
    if let Some(d) = data {
        for (opts, param) in [
            (&d.categories, "categories[]"),
            (&d.statuses, "status[]"),
            (&d.tags, "types[]"),
        ] {
            if opts.is_empty() {
                continue;
            }
            for ch in changes {
                if ch.position == pos
                    && let Some(sub) = ch.group_change.as_deref()
                    && sub.check_box_state == Some(true)
                    && let Ok(idx) = usize::try_from(sub.position)
                    && let Some((_, val)) = opts.get(idx)
                {
                    qp.append_pair(param, val);
                }
            }
            pos += 1;
        }
    }
    for param in ["release", "author"] {
        let val = changes
            .iter()
            .find(|c| c.position == pos)
            .and_then(|c| c.text_state.as_deref())
            .unwrap_or_default();
        qp.append_pair(param, val);
        pos += 1;
    }
}

fn apply_basic_filters(
    qp: &mut url::form_urlencoded::Serializer<'_, url::UrlQuery<'_>>,
    data: Option<&FilterData>,
    changes: &[FilterChange],
) {
    let mut pos = 2i32;
    if let Some(d) = data
        && !d.categories.is_empty()
    {
        let idx = changes
            .iter()
            .find(|c| c.position == pos)
            .and_then(|c| c.select_state)
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(0);
        if idx > 0
            && let Some((_, val)) = d.categories.get(idx - 1)
        {
            qp.append_pair("cat", val);
        }
        pos += 1;
    }

    let alpha_idx = changes
        .iter()
        .find(|c| c.position == pos)
        .and_then(|c| c.select_state)
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(0);
    if alpha_idx > 0
        && let Some(ch) = ALPHA_CHARS.chars().nth(alpha_idx - 1)
    {
        qp.append_pair("alpha", &ch.to_string());
    }
    pos += 1;

    if let Some(d) = data {
        if !d.tags.is_empty() {
            let idx = changes
                .iter()
                .find(|c| c.position == pos)
                .and_then(|c| c.select_state)
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(0);
            if idx > 0
                && let Some((_, val)) = d.tags.get(idx - 1)
            {
                qp.append_pair("tag", val);
            }
            pos += 1;
        }
        if !d.sort_options.is_empty() {
            let sel_state = changes
                .iter()
                .find(|c| c.position == pos)
                .and_then(|c| c.sort_state.as_ref());
            let (idx, asc) = sel_state.map_or((0usize, true), |s| {
                (usize::try_from(s.index).unwrap_or(0), s.ascending)
            });
            if let Some((_, val)) = d.sort_options.get(idx) {
                qp.append_pair("sortBy", val);
                qp.append_pair("asc", if asc { "true" } else { "false" });
            }
        }
    }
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

fn img_attr(el: ElementRef<'_>, base: &Url) -> String {
    for attr in [
        "data-background-image",
        "data-cfsrc",
        "data-lazy-src",
        "data-src",
        "src",
    ] {
        if el.attr(attr).is_some() {
            return abs_url(base, el, attr);
        }
    }
    String::new()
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

fn parse_mmrcms_date(raw: Option<&str>, no_dot: bool) -> i64 {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return 0;
    };
    let fmt = if no_dot { "%d %b %Y" } else { "%d %b. %Y" };
    let parsed = NaiveDate::parse_from_str(s, fmt)
        .or_else(|_| NaiveDate::parse_from_str(&s.replace('.', ""), "%d %b %Y"));
    parsed
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .and_then(|dt| Local.from_local_datetime(&dt).earliest())
        .map_or(0, |dt| dt.timestamp_millis())
}

fn well_description(el: ElementRef<'_>) -> String {
    let mut raw = String::new();
    append_well_children(el, &mut raw);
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

fn append_well_children(parent: ElementRef<'_>, out: &mut String) {
    for node in parent.children() {
        match node.value() {
            Node::Text(t) => {
                let normalized = t.text.as_ref().replace("\r\n", "\n").replace('\r', "\n");
                for (i, line) in normalized.split('\n').enumerate() {
                    if i > 0 {
                        out.push('\n');
                    }
                    for ch in line.chars() {
                        if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
                            out.push('\\');
                        }
                        out.push(ch);
                    }
                }
            }
            Node::Element(_) => {
                if let Some(el) = ElementRef::wrap(node) {
                    match el.value().name() {
                        "h5" | "script" | "style" => {}
                        "br" => out.push('\n'),
                        "p" | "div" | "blockquote" | "li" => {
                            out.push_str("\n\n");
                            append_well_children(el, out);
                            out.push_str("\n\n");
                        }
                        _ => append_well_children(el, out),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mmrcms_dates() {
        let d1 = parse_mmrcms_date(Some("15 Jan. 2024"), false);
        let d2 = parse_mmrcms_date(Some("15 Jan 2024"), true);
        assert!(d1 > 0);
        assert_eq!(d1, d2);
        assert_eq!(parse_mmrcms_date(None, false), 0);
    }

    #[test]
    fn cleans_duplicate_chapter_names() {
        let s = crate::sites::site("scanvf").unwrap();
        let engine = MMRCMS::new(s, Net::Tape(std::path::PathBuf::new()), Arc::new(|| 0));
        assert_eq!(
            engine.clean_chapter_name("One Piece", "One Piece 100 : Chapitre 100"),
            "Chapitre 100"
        );
        assert_eq!(
            engine.clean_chapter_name("One Piece", "One Piece 100 : Romance Dawn"),
            "Chapitre 100: Romance Dawn"
        );
    }
}
