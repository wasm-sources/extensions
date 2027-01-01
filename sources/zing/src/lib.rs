pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

use crate::sites::{Quirk, Site};

static TITLE_SUFFIX_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)\s*\(Raw\s*[-–]\s*Free\)").ok());
static READING_CHAPTER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"reading_chapter:\s*(\d+)").ok());
static TAG_SEP_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\s,]+").ok());
static BLANK_LINES_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n{3,}").ok());

#[derive(Deserialize)]
struct DecodeImagesDto {
    #[serde(rename = "mes")]
    html: String,
    going: i32,
    #[serde(rename = "img_index")]
    img_index: i32,
}

pub struct Zing {
    config: Site,
    info: SourceInfo,
    net: Net,
    _now: Arc<dyn Fn() -> i64 + Send + Sync>,
    base_url_override: Mutex<String>,
}

impl Zing {
    #[must_use]
    pub fn new(site: Site, net: Net, now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        let display_name = format!("{} ({})", site.name, site.lang.to_uppercase());
        let info = SourceInfo {
            id: site.id,
            name: site.name.clone(),
            lang: site.lang.clone(),
            supports_latest: site.supports_latest,
            is_configurable: site.custom_base_url,
            display_name,
            base_url: Some(site.base_url.clone()),
            home_url: Some(site.base_url.clone()),
        };
        let initial_url = site.base_url.clone();
        Self {
            config: site,
            info,
            net,
            _now: now,
            base_url_override: Mutex::new(initial_url),
        }
    }

    fn current_base_url(&self) -> String {
        if let Ok(guard) = self.base_url_override.lock()
            && !guard.is_empty()
        {
            return guard.trim_end_matches('/').to_owned();
        }
        self.config.base_url.trim_end_matches('/').to_owned()
    }

    fn is_site_host(&self, url: &Url) -> bool {
        let Ok(base) = Url::parse(&self.current_base_url()) else {
            return false;
        };
        let Some(host) = url.host_str() else {
            return false;
        };
        let Some(base_host) = base.host_str() else {
            return false;
        };
        if host == base_host {
            return true;
        }
        let labels: Vec<&str> = host.split('.').collect();
        matches!(labels.as_slice(), [label,_] if *label == base_host.split('.').next().unwrap_or(""))
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let normalized = Url::parse(&url).map_or(url, Into::into);
        let req =
            Request::get(normalized).header("Referer", format!("{}/", self.current_base_url()));
        let resp = self.net.send(req).await?.success()?;
        let base = Url::parse(&resp.url)
            .map_err(|e| SourceError::Other(format!("invalid url {}: {e}", resp.url)))?;
        Ok((Html::parse_document(&resp.text()), base))
    }

    fn page_url(&self, page: i32) -> Result<Url, SourceError> {
        let base_url = self.current_base_url();
        let mut url = Url::parse(&format!("{base_url}/"))
            .map_err(|e| SourceError::Other(format!("invalid base url: {e}")))?;
        if page > 1 {
            url.set_path(&format!("/page/{page}/"));
        }
        Ok(url)
    }

    fn parse_grid_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
        let grid_sel = sel(".grid-of-mangas")?;
        let entry_sel = sel(".entry")?;
        let mut mangas = Vec::new();
        for grid in doc.select(&grid_sel) {
            if grid.value().classes().any(|c| c == "grid-of-popular") {
                continue;
            }
            for entry in grid.select(&entry_sel) {
                if let Some(m) = manga_from_card(entry, base)? {
                    mangas.push(m);
                }
            }
        }
        let has_next_page = doc.select(&sel(".z-pagination a.next")?).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn fetch_grid(&self, url: Url) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url.into()).await?;
        Self::parse_grid_page(&doc, &base)
    }

    async fn fetch_tag_page(&self, tag: &str, page: i32) -> Result<MangasPage, SourceError> {
        let base_url = self.current_base_url();
        let path = if page > 1 {
            format!("/manga-genre/{tag}/page/{page}/")
        } else {
            format!("/manga-genre/{tag}/")
        };
        let url = format!("{base_url}{path}");
        let req = Request::get(&url).header("Referer", format!("{base_url}/"));
        let resp = self.net.send(req).await?;
        if resp.code == 404 {
            return Ok(MangasPage::default());
        }
        let resp = resp.success()?;
        let base =
            Url::parse(&resp.url).map_err(|e| SourceError::Other(format!("invalid url: {e}")))?;
        let doc = Html::parse_document(&resp.text());
        Self::parse_grid_page(&doc, &base)
    }

    fn parse_details(&self, doc: &Html, base: &Url) -> Result<SManga, SourceError> {
        let title = doc
            .select(&sel(".z-single-mg h1.name")?)
            .next()
            .map(|h| remove_title_suffix(&jsoup_text(h)))
            .ok_or_else(|| SourceError::Other("missing .z-single-mg h1.name".to_owned()))?;
        let thumbnail_url = doc
            .select(&sel(".z-single-mg .main-thumb img")?)
            .next()
            .map(|i| abs_url(base, i, "src"))
            .filter(|s| !s.is_empty());

        let a_sel = sel("a")?;
        let mut genres = Vec::new();
        for g_el in doc.select(&sel(".z-single-mg .genres")?) {
            let in_related = g_el
                .ancestors()
                .filter_map(ElementRef::wrap)
                .any(|anc| anc.value().classes().any(|c| c == "grid-related"));
            if in_related {
                continue;
            }
            genres.extend(
                g_el.select(&a_sel)
                    .map(jsoup_text)
                    .filter(|g| g != "Uncategorized"),
            );
        }
        let genre = if genres.is_empty() {
            None
        } else {
            Some(genres.join(", "))
        };

        let alt_titles: Vec<String> = doc
            .select(&sel(".z-single-mg p")?)
            .find(|p| own_text(*p).contains("Other Names:"))
            .map(own_text)
            .and_then(|t| t.split_once(':').map(|(_, rhs)| rhs.to_owned()))
            .map_or_default(|rhs| rhs.split(';').map(ToOwned::to_owned).collect());

        let desc_md = doc
            .select(&sel(&self.config.description_selector)?)
            .next()
            .map(element_to_markdown)
            .filter(|s| !s.is_empty());

        let mut sections = Vec::new();
        if let Some(d) = desc_md {
            sections.push(d);
        }
        let mut seen_alt = HashSet::new();
        let mut alt_lines = Vec::new();
        for alt in &alt_titles {
            let t = alt.trim();
            if !t.is_empty() && seen_alt.insert(t.to_owned()) {
                alt_lines.push(format!("- {}", escape_markdown(t)));
            }
        }
        if !alt_lines.is_empty() {
            let mut block = "**Alternative Names:**\n".to_owned();
            block.push_str(&alt_lines.join("\n"));
            sections.push(block);
        }
        let description = if sections.is_empty() {
            None
        } else {
            Some(sections.join("\n\n"))
        };

        Ok(SManga {
            url: String::new(),
            title: Some(title),
            author: None,
            artist: None,
            description,
            genre,
            genres,
            alt_titles: alt_titles
                .into_iter()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect(),
            status: 0,
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        })
    }

    fn parse_chapters(&self, doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
        let link_sel = sel(&self.config.chapter_list_selector)?;
        let span_sel = sel("span")?;
        let muted_sel = sel("p.text-muted")?;
        let from_span = self.config.has_quirk(Quirk::ChapterNameFromSpan);
        let mut out = Vec::new();
        for link in doc.select(&link_sel) {
            let raw_name = if from_span {
                link.select(&span_sel)
                    .next()
                    .map_or_else(|| jsoup_text(link), jsoup_text)
            } else {
                jsoup_text(link)
            };
            let date_str = link
                .ancestors()
                .filter_map(ElementRef::wrap)
                .find(|anc| anc.value().classes().any(|c| c == "entry"))
                .and_then(|entry| entry.select(&muted_sel).next())
                .map(jsoup_text);
            out.push(SChapter {
                url: strip_domain(&abs_url(base, link, "href")),
                name: remove_title_suffix(&raw_name),
                date_upload: parse_jst_date(date_str.as_deref()),
                chapter_number: -1.0,
                scanlator: None,
                memo: Map::new(),
                ..Default::default()
            });
        }
        Ok(out)
    }

    fn current_preferences(&self) -> Vec<Preference> {
        if !self.config.custom_base_url {
            return Vec::new();
        }
        let current = self.current_base_url();
        vec![Preference::EditTextPreference {
            key: Some("overrideBaseUrl".to_owned()),
            title: Some("Custom Base URL".to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(self.config.base_url.clone()),
            dialog_title: Some("Custom Base URL".to_owned()),
            dialog_message: Some("Leave blank to use the default URL.".to_owned()),
            text: None,
        }]
    }
}

#[async_trait]
impl Source for Zing {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        if self.config.has_quirk(Quirk::PopularUsesLatestGrid) {
            return self.fetch_grid(self.page_url(page)?).await;
        }
        let (doc, base) = self
            .get_doc(format!("{}/", self.current_base_url()))
            .await?;
        let slide_sel = sel(".hero-banners .swiper-slide")?;
        let mut mangas = Vec::new();
        for slide in doc.select(&slide_sel) {
            if let Some(m) = manga_from_card(slide, &base)? {
                mangas.push(m);
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_grid(self.page_url(page)?).await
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
            if !self.is_site_host(&parsed) {
                return Ok(MangasPage::default());
            }
            let segs: Vec<&str> = parsed.path_segments().map_or_default(Iterator::collect);
            if segs.first().copied() == Some("manga-genre")
                && let Some(tag) = segs.get(1).copied().filter(|s| !s.is_empty())
            {
                return self.fetch_tag_page(tag, page).await;
            }
            if segs.first().copied() == Some(self.config.manga_sub_string.as_str())
                && let Some(slug) = segs
                    .get(1)
                    .copied()
                    .filter(|s| !s.is_empty() && *s != "page")
            {
                let manga_url = format!(
                    "{}/{}/{slug}/",
                    self.current_base_url(),
                    self.config.manga_sub_string
                );
                let (doc, base) = self.get_doc(manga_url.clone()).await?;
                let mut manga = self.parse_details(&doc, &base)?;
                manga.url = strip_domain(&manga_url);
                return Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                });
            }
            return Ok(MangasPage::default());
        }

        let raw_tag = filters
            .iter()
            .find(|c| c.position == 1)
            .and_then(|c| c.text_state.as_deref())
            .unwrap_or_default();
        let tag_lower = raw_tag.to_lowercase();
        let tag = TAG_SEP_RE.as_ref().map_or_else(
            || tag_lower.clone(),
            |re| re.replace_all(&tag_lower, "-").into_owned(),
        );
        let tag = tag.trim_matches('-');
        if query.is_empty() && !tag.is_empty() {
            return self.fetch_tag_page(tag, page).await;
        }
        let mut url = self.page_url(page)?;
        if !query.is_empty() {
            url.query_pairs_mut().append_pair("s", query);
        }
        self.fetch_grid(url).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "タグは検索語が空のときに使われます".to_owned(),
            },
            Filter::Text {
                name: "タグ".to_owned(),
                default: String::new(),
            },
        ])
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{}{}", self.current_base_url(), manga.url);
        let (doc, base) = self.get_doc(url).await?;
        let details = self.parse_details(&doc, &base)?;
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
        let base = self.current_base_url();
        let manga_url = manga.map(|m| format!("{base}{}", m.url));
        let chapter_urls = chapters
            .iter()
            .map(|c| Some(format!("{base}{}", c.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let base_url = self.current_base_url();
        let chapter_url = format!("{base_url}{}", chapter.url);
        let reading_chapter = {
            let (doc, _) = self.get_doc(chapter_url.clone()).await?;
            let script_sel = sel("script")?;
            doc.select(&script_sel)
                .map(|el| el.text().collect::<String>())
                .find(|s| s.contains("reading_chapter:"))
                .and_then(|s| {
                    READING_CHAPTER_RE
                        .as_ref()
                        .and_then(|re| re.captures(&s))
                        .and_then(|c| c.get(1))
                        .map(|m| m.as_str().to_owned())
                })
                .ok_or_else(|| {
                    SourceError::Other("画像が見つかりません。WebViewで開いてください".to_owned())
                })?
        };

        let ajax_url = format!("{base_url}/wp-admin/admin-ajax.php");
        let base = Url::parse(&format!("{base_url}/"))
            .map_err(|e| SourceError::Other(format!("invalid base url: {e}")))?;
        let img_sel = sel("img")?;

        let mut img_index = 0i32;
        let mut content = String::new();
        let mut images = Vec::new();
        loop {
            let body = {
                let mut form = form_urlencoded::Serializer::new(String::new());
                form.append_pair("action", "z_do_ajax")
                    .append_pair("_action", "decode_images")
                    .append_pair("reading_chapter", &reading_chapter)
                    .append_pair("img_index", &img_index.to_string())
                    .append_pair("content", &content);
                form.finish().into_bytes()
            };
            let req = Request::post(&ajax_url, body)
                .header("Content-Type", "application/x-www-form-urlencoded")
                .header("Referer", &chapter_url)
                .header("X-Requested-With", "XMLHttpRequest");
            let resp = self.net.send(req).await?.success()?;
            let dto: DecodeImagesDto = serde_json::from_str(&resp.text())
                .map_err(|e| SourceError::Other(format!("invalid decode_images json: {e}")))?;
            content.push_str(&dto.html);
            let (batch_empty, filtered) = {
                let frag = Html::parse_fragment(&dto.html);
                let all: Vec<_> = frag.select(&img_sel).collect();
                let empty = all.is_empty();
                let urls: Vec<String> = all
                    .into_iter()
                    .filter(|img| !img.value().classes().any(|c| c == "h-loading"))
                    .map(|img| abs_url(&base, img, "src"))
                    .collect();
                (empty, urls)
            };
            images.extend(filtered);
            let advanced = dto.img_index > img_index;
            img_index = dto.img_index;
            if !(dto.going == 1 && !batch_empty && advanced) {
                break;
            }
        }

        Ok(images
            .into_iter()
            .enumerate()
            .map(|(i, image_url)| Page {
                index: i32::try_from(i).unwrap_or(i32::MAX),
                url: String::new(),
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
        let req = Request::get(url).header("Referer", format!("{}/", self.current_base_url()));
        let fetched = self.net.send(req).await?.success()?.into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        let req = Request::get(url).header("Referer", format!("{}/", self.current_base_url()));
        Ok(self.net.send(req).await?.success()?.into_fetched())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.current_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && self.config.custom_base_url
            && let PrefValue::Text(v) = value
            && let Ok(mut guard) = self.base_url_override.lock()
        {
            if v.trim().is_empty() {
                guard.clone_from(&self.config.base_url);
            } else if let Ok(parsed) = Url::parse(v.trim())
                && matches!(parsed.scheme(), "http" | "https")
            {
                *guard = parsed.origin().ascii_serialization();
            }
        }
        Ok(self.current_preferences())
    }
}

fn sel(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|e| SourceError::Other(format!("invalid selector {css}: {e:?}")))
}

fn manga_from_card(el: ElementRef<'_>, base: &Url) -> Result<Option<SManga>, SourceError> {
    let Some(link) = el.select(&sel(".name a")?).next() else {
        return Ok(None);
    };
    let genres: Vec<String> = el.select(&sel(".genres a")?).map(jsoup_text).collect();
    let genre = if genres.is_empty() {
        None
    } else {
        Some(genres.join(", "))
    };
    let thumbnail_url = el
        .select(&sel(".thumb img")?)
        .next()
        .map(|i| abs_url(base, i, "src"))
        .filter(|s| !s.is_empty());
    Ok(Some(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(remove_title_suffix(&jsoup_text(link))),
        thumbnail_url,
        genre,
        ..SManga::default()
    }))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw = el.text().collect::<String>();
    let mut out = String::with_capacity(raw.len());
    let mut prev_ws = true;
    for ch in raw.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0C') {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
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
            let mut out = percent_decode_path(parsed.path());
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

fn percent_decode_path(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&byte) = bytes.get(i) {
        if byte == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (
                bytes.get(i + 1).copied().and_then(hex_val),
                bytes.get(i + 2).copied().and_then(hex_val),
            )
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(byte);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_owned())
}

const fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn remove_title_suffix(s: &str) -> String {
    TITLE_SUFFIX_RE
        .as_ref()
        .map_or_else(|| s.to_owned(), |re| re.replace_all(s, "").into_owned())
}

fn parse_jst_date(raw: Option<&str>) -> i64 {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(s, "%Y/%m/%d") else {
        return 0;
    };
    let Some(dt) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    let Some(tz) = FixedOffset::east_opt(9 * 3600) else {
        return 0;
    };
    tz.from_local_datetime(&dt)
        .single()
        .map_or(0, |d| d.timestamp_millis())
}

fn element_to_markdown(el: ElementRef<'_>) -> String {
    let mut raw = String::new();
    append_md_children(el, &mut raw);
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

fn append_md_children(parent: ElementRef<'_>, out: &mut String) {
    for node in parent.children() {
        match node.value() {
            Node::Text(t) => {
                let mut prev_ws = false;
                for ch in t.text.chars() {
                    if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0C') {
                        if !prev_ws {
                            out.push(' ');
                            prev_ws = true;
                        }
                    } else {
                        if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
                            out.push('\\');
                        }
                        out.push(ch);
                        prev_ws = false;
                    }
                }
            }
            Node::Element(_) => {
                if let Some(el) = ElementRef::wrap(node) {
                    match el.value().name() {
                        "script" | "style" => {}
                        "br" => out.push('\n'),
                        "p" | "div" | "blockquote" | "li" => {
                            out.push_str("\n\n");
                            append_md_children(el, out);
                            out.push_str("\n\n");
                        }
                        _ => append_md_children(el, out),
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
    fn strips_raw_free_suffix() {
        assert_eq!(remove_title_suffix("One Piece (Raw – Free)"), "One Piece");
        assert_eq!(remove_title_suffix("One Piece (Raw - Free)"), "One Piece");
    }

    #[test]
    fn parses_jst_dates() {
        assert_eq!(parse_jst_date(Some("2025/05/29")), 1_748_444_400_000);
        assert_eq!(parse_jst_date(None), 0);
    }
}
