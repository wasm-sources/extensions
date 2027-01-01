mod filters;
pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaStats, MangaUpdate, MangasPage, Page, PrefValue,
    Preference, SChapter, SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::metadata::rating_from_scale;
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::{apply_filters, build_filters};
use crate::sites::Site;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
struct AjaxResponse {
    html: String,
}

pub struct MangaReader {
    config: Site,
    info: SourceInfo,
    net: Net,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    base_url_override: Mutex<String>,
}

impl MangaReader {
    #[must_use]
    pub fn new(site: Site, net: Net, now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        let display_name = format!("{} ({})", site.name, site.lang.to_uppercase());
        let info = SourceInfo {
            id: site.id,
            name: site.name.clone(),
            lang: site.lang.clone(),
            supports_latest: true,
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
            now,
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

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let normalized = Url::parse(&url).map_or(url, Into::into);
        let req =
            Request::get(normalized).header("Referer", format!("{}/", self.current_base_url()));
        let resp = self.net.send(req).await?.success()?;
        let base = Url::parse(&resp.url)
            .map_err(|e| SourceError::Other(format!("invalid url {}: {e}", resp.url)))?;
        Ok((Html::parse_document(&resp.text()), base))
    }

    fn parse_search_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
        let item_sel = sel(".manga_list-sbs .manga-poster")?;
        let img_sel = sel("img")?;
        let next_sel = sel("ul.pagination > li.active + li")?;
        let mut mangas = Vec::new();
        for el in doc.select(&item_sel) {
            let Some(img) = el.select(&img_sel).next() else {
                continue;
            };
            let href = el.attr("href").unwrap_or_default();
            let url = strip_domain(href);
            let title = Some(img.attr("alt").unwrap_or_default().to_owned());
            let thumbnail_url = Some(img_attr(img, base));
            mangas.push(SManga {
                url,
                title,
                thumbnail_url,
                ..SManga::default()
            });
        }
        let has_next_page = doc.select(&next_sel).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn parse_manga_details(
        &self,
        doc: &Html,
        base: &Url,
        manga: &mut SManga,
    ) -> Result<(), SourceError> {
        let author_label = if self.config.lang == "ja" {
            "著者:"
        } else {
            "Authors:"
        };
        let status_label = if self.config.lang == "ja" {
            "地位:"
        } else {
            "Status:"
        };
        if let Some(detail) = doc.select(&sel("#ani_detail")?).next() {
            if let Some(name_el) = detail.select(&sel(".manga-name")?).next() {
                manga.title = Some(own_text(name_el));
            }
            manga.thumbnail_url = detail
                .select(&sel("img")?)
                .next()
                .map(|i| img_attr(i, base));
            let genres: Vec<String> = detail.select(&sel(".genres > a")?).map(own_text).collect();
            manga.genre = Some(genres.join(", "));
            manga.genres = genres;

            let mut desc = String::new();
            if let Some(d) = detail.select(&sel(".description")?).next() {
                desc.push_str(&own_text(d));
            }
            desc.push_str("\n\n");
            if let Some(alt_el) = detail.select(&sel(".manga-name-or")?).next() {
                let alt = own_text(alt_el);
                if !alt.is_empty() && manga.title.as_deref() != Some(alt.as_str()) {
                    manga.alt_titles = vec![alt.clone()];
                    desc.push_str("Alternative Title: ");
                    desc.push_str(&alt);
                }
            }
            manga.description = Some(desc.trim().to_owned());
            if let Some(views) = detail
                .select(&sel(".anisc-info .view")?)
                .next()
                .and_then(|el| parse_view_count(&el.text().collect::<String>()))
            {
                manga.stats = MangaStats {
                    views: Some(views),
                    likes: None,
                    followers: None,
                };
            }
            if let Some(votes) = detail
                .select(&sel("[data-name=voted]")?)
                .next()
                .and_then(|el| el.text().collect::<String>().trim().parse::<i32>().ok())
                .filter(|v| *v > 0)
                && let Some(score) = detail
                    .select(&sel("[data-name=rating]")?)
                    .next()
                    .and_then(|el| el.text().collect::<String>().trim().parse::<f64>().ok())
            {
                manga.rating = rating_from_scale(score, 10.0, Some(votes));
            }

            let head_sel = sel(".item-head")?;
            let a_sel = sel("a")?;
            let status_name_sel = sel(".name")?;
            for info in detail.select(&sel(".anisc-info > .item")?) {
                let head = info.select(&head_sel).next().map_or_default(own_text);
                if head == author_label {
                    parse_authors(info, &a_sel, manga);
                } else if head == status_label {
                    let st = info.select(&status_name_sel).next().map(jsoup_text);
                    manga.status = parse_status(st.as_deref());
                }
            }
        }
        manga.update_strategy = UpdateStrategy::AlwaysUpdate;
        manga.initialized = true;
        Ok(())
    }

    fn parse_chapters(&self, doc: &Html) -> Result<Vec<SChapter>, SourceError> {
        let list_sel = sel(&format!(
            "#{} > li.chapter-item",
            self.config.chapter_id_select
        ))?;
        let a_sel = sel("a")?;
        let name_sel = sel(".name")?;
        let mut chapters = Vec::new();
        for el in doc.select(&list_sel) {
            let Some(a) = el.select(&a_sel).next() else {
                continue;
            };
            let href = a.attr("href").unwrap_or_default();
            let data_id = el.attr("data-id").unwrap_or_default();
            let url = strip_domain(&format!("{href}#{data_id}"));
            let name = a
                .select(&name_sel)
                .next()
                .map_or_else(|| jsoup_text(a), jsoup_text);
            chapters.push(SChapter {
                url,
                name,
                date_upload: 0,
                chapter_number: -1.0,
                scanlator: None,
                memo: Map::new(),
                ..Default::default()
            });
        }
        Ok(chapters)
    }

    async fn fetch_sort_list(
        &self,
        page: i32,
        sort_value: &str,
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{}/filter/", self.current_base_url()))
            .map_err(|e| SourceError::Other(format!("invalid url: {e}")))?;
        url.query_pairs_mut()
            .append_pair("sort", sort_value)
            .append_pair(&self.config.page_param, &page.to_string());
        let url_str = url.as_str().replace('+', "%20");
        let (doc, base) = self.get_doc(url_str).await?;
        Self::parse_search_page(&doc, &base)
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
impl Source for MangaReader {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_sort_list(page, "most-viewed").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_sort_list(page, "latest-updated").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let base_url = self.current_base_url();
        if let Ok(parsed) = Url::parse(query.trim())
            && matches!(parsed.scheme(), "http" | "https")
        {
            let Ok(base) = Url::parse(&base_url) else {
                return Ok(MangasPage::default());
            };
            if parsed.host_str() != base.host_str() {
                return Ok(MangasPage::default());
            }
            let manga = SManga {
                url: parsed.path().to_owned(),
                ..SManga::default()
            };
            let updated = self.manga_update(manga, Vec::new(), true, false).await?;
            return if updated
                .manga
                .title
                .as_deref()
                .is_some_and(|t| !t.is_empty())
            {
                Ok(MangasPage {
                    mangas: vec![updated.manga],
                    has_next_page: false,
                })
            } else {
                Ok(MangasPage::default())
            };
        }

        let mut url =
            Url::parse(&base_url).map_err(|e| SourceError::Other(format!("invalid url: {e}")))?;
        if query.trim().is_empty() {
            url.set_path("/filter/");
            let now_ms = (self.now)();
            let mut qp = url.query_pairs_mut();
            apply_filters(&mut qp, &self.config, now_ms, filters);
            qp.append_pair(&self.config.page_param, &page.to_string());
        } else {
            if !self.config.search_path_segment.is_empty() {
                url.set_path(&format!("/{}", self.config.search_path_segment));
            }
            url.query_pairs_mut()
                .append_pair(&self.config.search_keyword, query)
                .append_pair(&self.config.page_param, &page.to_string());
        }
        let url_str = url.as_str().replace('+', "%20");
        let (doc, base) = self.get_doc(url_str).await?;
        Self::parse_search_page(&doc, &base)
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters(&self.config, (self.now)()))
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{}{}", self.current_base_url(), manga.url);
        let (doc, base) = self.get_doc(url).await?;
        self.parse_manga_details(&doc, &base, &mut manga)?;
        let chapters = self.parse_chapters(&doc)?;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base_url = self.current_base_url();
        let manga_url = manga.map(|m| format!("{base_url}{}", m.url));
        let chapter_urls = chapters
            .iter()
            .map(|c| {
                let path = c
                    .url
                    .rsplit_once('#')
                    .map_or(c.url.as_str(), |(before, _)| before);
                Some(format!("{base_url}{path}"))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let base_url = self.current_base_url();
        let frag = chapter.url.rsplit_once('#').map_or("", |(_, after)| after);
        let chapter_id = if frag.is_empty() {
            let (doc, _) = self.get_doc(format!("{base_url}{}", chapter.url)).await?;
            doc.select(&sel("div[data-reading-id]")?)
                .next()
                .and_then(|el| el.attr("data-reading-id"))
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .ok_or_else(|| SourceError::Other("Unable to retrieve chapter id".to_owned()))?
        } else {
            frag.to_owned()
        };

        let ajax_url = self
            .config
            .ajax_url_template
            .replace("{baseUrl}", &base_url)
            .replace("{id}", &chapter_id);
        let chapter_path = chapter
            .url
            .rsplit_once('#')
            .map_or(chapter.url.as_str(), |(before, _)| before);
        let referer_raw = format!("{base_url}{chapter_path}");

        let req = Request::get(&ajax_url)
            .header("Accept", "application/json, text/javascript, */*; q=0.01")
            .header("Referer", referer_raw)
            .header("X-Requested-With", "XMLHttpRequest");
        let resp = self.net.send(req).await?.success()?;
        let ajax: AjaxResponse = serde_json::from_str(&resp.text())
            .map_err(|e| SourceError::Other(format!("invalid ajax json: {e}")))?;

        let base = Url::parse(&base_url)
            .map_err(|e| SourceError::Other(format!("invalid base url: {e}")))?;
        let doc = Html::parse_fragment(&ajax.html);
        let page_sel = sel(&self.config.page_list_selector)?;
        let img_sel = sel("img")?;
        let mut pages = Vec::new();
        for (i, el) in doc.select(&page_sel).enumerate() {
            let mut img_url = img_attr(el, &base);
            if img_url.is_empty()
                && let Some(nested) = el.select(&img_sel).next()
            {
                img_url = img_attr(nested, &base);
            }
            pages.push(Page {
                index: i32::try_from(i).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(img_url),
                music_key: None,
            });
        }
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
        let req = Request::get(&url).header("Referer", &url);
        let fetched = self.net.send(req).await?.success()?.into_fetched();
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
    let raw = if el.attr("data-lazy-src").is_some() {
        abs_url(base, el, "data-lazy-src")
    } else if el.attr("data-src").is_some() {
        abs_url(base, el, "data-src")
    } else if el.attr("data-url").is_some() {
        abs_url(base, el, "data-url")
    } else {
        abs_url(base, el, "src")
    };
    raw.trim().to_owned()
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

fn parse_authors(info: ElementRef<'_>, a_sel: &Selector, manga: &mut SManga) {
    let authors: Vec<ElementRef<'_>> = info.select(a_sel).collect();
    if authors.is_empty() {
        return;
    }
    let names: Vec<String> = authors
        .iter()
        .map(|a| own_text(*a).replace(',', ""))
        .collect();
    if authors.len() == 1 {
        manga.author = names.first().cloned();
        return;
    }
    let mut author_list = Vec::new();
    let mut artist_list = Vec::new();
    for (a, name) in authors.iter().zip(names) {
        let is_art = a.next_sibling().is_some_and(|sib| match sib.value() {
            Node::Text(t) => t.text.contains("(Art)"),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => false,
        });
        if is_art {
            artist_list.push(name);
        } else {
            author_list.push(name);
        }
    }
    if !author_list.is_empty() {
        manga.author = Some(author_list.join(", "));
    }
    if !artist_list.is_empty() {
        manga.artist = Some(artist_list.join(", "));
    }
}

fn parse_status(s: Option<&str>) -> i32 {
    match s.map(str::to_lowercase).as_deref() {
        Some("ongoing" | "publishing" | "releasing") => STATUS_ONGOING,
        Some("completed" | "finished") => STATUS_COMPLETED,
        Some("on-hold" | "on_hiatus") => STATUS_ON_HIATUS,
        Some("canceled" | "discontinued") => STATUS_CANCELLED,
        _ => STATUS_UNKNOWN,
    }
}

fn parse_view_count(raw: &str) -> Option<i64> {
    let trimmed = raw.trim().replace(',', "");
    let token = trimmed.split_whitespace().next()?;
    let (digits, mult) =
        if let Some(n) = token.strip_suffix('K').or_else(|| token.strip_suffix('k')) {
            (n, 1_000.0)
        } else if let Some(n) = token.strip_suffix('M').or_else(|| token.strip_suffix('m')) {
            (n, 1_000_000.0)
        } else if let Some(n) = token.strip_suffix('B').or_else(|| token.strip_suffix('b')) {
            (n, 1_000_000_000.0)
        } else {
            (token, 1.0)
        };
    let value = digits.parse::<f64>().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "parsed view count fits in i64"
    )]
    Some((value * mult).round() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_statuses() {
        assert_eq!(parse_status(Some("Publishing")), STATUS_ONGOING);
        assert_eq!(parse_status(Some("Finished")), STATUS_COMPLETED);
        assert_eq!(parse_status(Some("On_Hiatus")), STATUS_ON_HIATUS);
        assert_eq!(parse_status(Some("Discontinued")), STATUS_CANCELLED);
        assert_eq!(parse_status(None), STATUS_UNKNOWN);
    }

    #[test]
    fn splits_authors_and_artists() {
        let doc = Html::parse_fragment(
            r#"<div><a href="/a">Alice,</a> (Story), <a href="/b">Bob</a> (Art)</div>"#,
        );
        let div = doc.select(&sel("div").unwrap()).next().unwrap();
        let mut manga = SManga::default();
        parse_authors(div, &sel("a").unwrap(), &mut manga);
        assert_eq!(manga.author.as_deref(), Some("Alice"));
        assert_eq!(manga.artist.as_deref(), Some("Bob"));
    }
}
