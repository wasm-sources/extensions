#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Duration, Months};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://neko-hentai.net";
const SOURCE_ID: i64 = 8_966_822_301_805_339_760;
const PLACEHOLDER_ARTISTS: &[&str] = &["Unknown", "Unknows"];

pub struct NekoHentai {
    info: SourceInfo,
    net: Net,
    clock: Clock,
}

impl NekoHentai {
    #[must_use]
    pub fn new(lang: &str, net: Net, clock: Clock) -> Self {
        let info = SourceInfo {
            id: SOURCE_ID,
            name: "Neko Hentai".into(),
            lang: lang.into(),
            supports_latest: true,
            is_configurable: false,
            display_name: format!("Neko Hentai ({})", lang.to_uppercase()),
            base_url: Some(BASE_URL.into()),
            home_url: Some(BASE_URL.into()),
        };
        Self { info, net, clock }
    }

    async fn get_text(&self, url: &str) -> Result<String, SourceError> {
        let resp = self.net.send(Request::get(url)).await?.success()?;
        Ok(resp.text())
    }

    async fn listing(&self, page: i32, path: &[&str]) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(BASE_URL).map_err(|err| SourceError::Other(err.to_string()))?;
        if !path.is_empty() {
            let mut segs = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base URL".into()))?;
            for segment in path {
                segs.push(&segment.replace(' ', "+"));
            }
            segs.push("");
        }
        url.query_pairs_mut().append_pair("page", &page.to_string());
        let html = self.get_text(url.as_str()).await?;
        let doc = Html::parse_document(&html);
        let has_next_page =
            select_first(&doc, "select.form-control option[selected] + option").is_some();
        let mangas = select_all(&doc, "div.item-grid")
            .into_iter()
            .filter_map(|el| manga_from_card(el, url.as_str()))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/{}/", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/{}/", chapter.url)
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

fn parse_selector(selector: &str) -> Option<Selector> {
    Selector::parse(selector).ok()
}

fn select_all<'a>(doc: &'a Html, selector: &str) -> Vec<ElementRef<'a>> {
    parse_selector(selector).map_or_default(|sel| doc.select(&sel).collect())
}

fn select_first<'a>(doc: &'a Html, selector: &str) -> Option<ElementRef<'a>> {
    let sel = parse_selector(selector)?;
    doc.select(&sel).next()
}

fn el_select_first<'a>(el: ElementRef<'a>, selector: &str) -> Option<ElementRef<'a>> {
    let sel = parse_selector(selector)?;
    el.select(&sel).next()
}

fn el_select_all<'a>(el: ElementRef<'a>, selector: &str) -> Vec<ElementRef<'a>> {
    parse_selector(selector).map_or_default(|sel| el.select(&sel).collect())
}

fn elem_text(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn elem_own_text(el: ElementRef<'_>) -> String {
    el.children()
        .filter_map(|child| child.value().as_text().map(|t| t.text.as_ref()))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn resolve_url(base: &str, href: &str) -> Option<String> {
    let base_url = Url::parse(base).ok()?;
    base_url.join(href).ok().map(String::from)
}

fn slug_from_url(raw: &str) -> Option<String> {
    let url = Url::parse(raw).ok()?;
    url.path_segments()?
        .find(|seg| !seg.is_empty())
        .map(ToOwned::to_owned)
}

fn background_image(el: ElementRef<'_>) -> Option<String> {
    let style = el.value().attr("style")?;
    let re = Regex::new(r"url\(([^)]+)\)").ok()?;
    let caps = re.captures(style)?;
    Some(caps[1].to_owned())
}

fn manga_from_card(el: ElementRef<'_>, base: &str) -> Option<SManga> {
    let link = el_select_first(el, "a")?;
    let href = link.value().attr("href")?;
    let abs = resolve_url(base, href)?;
    let url = slug_from_url(&abs)?;
    let title = elem_text(el_select_first(link, "h2")?);
    let thumbnail_url = el_select_first(link, ".poster").and_then(background_image);
    Some(SManga {
        url,
        title: Some(title),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

fn parse_manga_details(
    mut manga: SManga,
    doc: &Html,
    page_url: &str,
) -> Result<SManga, SourceError> {
    let h1 =
        select_first(doc, "h1").ok_or_else(|| SourceError::Other("missing manga title".into()))?;
    manga.title = Some(elem_own_text(h1));
    manga.thumbnail_url = select_first(doc, "img.img-thumbnail")
        .and_then(|img| img.value().attr("src"))
        .and_then(|src| resolve_url(page_url, src));

    let mut info: HashMap<String, Vec<String>> = HashMap::new();
    for row in select_all(doc, "div.col-md-9 > div.row.mt-3") {
        if let Some(key_el) = el_select_first(row, ".col-2") {
            let key = elem_text(key_el);
            let vals: Vec<String> = el_select_all(row, ".col-9 a")
                .into_iter()
                .map(elem_text)
                .collect();
            info.insert(key, vals);
        }
    }

    let artist = info
        .get("ศิลปิน")
        .map(|vals| {
            vals.iter()
                .filter(|v| !PLACEHOLDER_ARTISTS.contains(&v.as_str()))
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|s| !s.is_empty());
    manga.artist.clone_from(&artist);
    manga.author = artist;

    let mut seen = HashSet::new();
    let mut genres = Vec::new();
    for key in ["หมวดหมู่", "ประเภท"] {
        if let Some(vals) = info.get(key) {
            for val in vals {
                if seen.insert(val.clone()) {
                    genres.push(val.clone());
                }
            }
        }
    }
    manga.genre = (!genres.is_empty()).then(|| genres.join(", "));

    let year = info
        .get("เผยแพร่ครั้งแรกปี")
        .map(|vals| vals.join(" "))
        .filter(|y| !y.is_empty() && y != "0");
    manga.extra_info = year
        .iter()
        .map(|v| ext_common::api::ExtraInfo {
            label: "เผยแพร่ครั้งแรกปี".to_owned(),
            value: v.clone(),
        })
        .collect();
    manga.description = year.map(|y| format!("**เผยแพร่ครั้งแรกปี:** {y}"));
    manga.initialized = true;
    Ok(manga)
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&byte) = bytes.get(i) {
        if byte == b'%'
            && i + 2 < bytes.len()
            && let Some(digits) = bytes.get(i + 1..i + 3)
            && let Ok(hex) = std::str::from_utf8(digits)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(byte);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn chapter_from_row(row: ElementRef<'_>, page_url: &str, now_ms: i64) -> Option<SChapter> {
    let link = el_select_first(row, "a")?;
    let href = link.value().attr("href")?;
    let abs = resolve_url(page_url, href)?;
    let parsed = Url::parse(&abs).ok()?;
    let url = parsed
        .path_segments()?
        .filter(|seg| !seg.is_empty())
        .map(percent_decode)
        .collect::<Vec<_>>()
        .join("/");
    let name = elem_text(link);
    let date_text = row
        .children()
        .filter_map(ElementRef::wrap)
        .filter(|child| child.value().name() == "div")
        .last()
        .map(elem_text);
    let date_upload = parse_relative_date(date_text.as_deref(), now_ms);
    Some(SChapter {
        url,
        name,
        date_upload,
        chapter_number: -1.0,
        scanlator: None,
        memo: Map::new(),
        ..Default::default()
    })
}

fn oneshot_chapter(manga: &SManga, doc: &Html, now_ms: i64) -> Option<SChapter> {
    let heading = select_all(doc, "div.heading")
        .into_iter()
        .find(|el| el_select_first(*el, "i.fa-star").is_some())?;
    let name = elem_text(el_select_first(heading, "h2")?);
    let header_text = select_first(doc, ".sr-post-header").map(elem_text);
    let date_str = header_text
        .as_deref()
        .and_then(|t| t.split_once("อัพเดทเมื่อ ").map(|(_, rest)| rest))
        .map(|rest| rest.split(" /").next().unwrap_or(rest));
    Some(SChapter {
        url: manga.url.clone(),
        name,
        date_upload: parse_relative_date(date_str, now_ms),
        chapter_number: -1.0,
        scanlator: None,
        memo: Map::new(),
        ..Default::default()
    })
}

fn parse_relative_date(date: Option<&str>, now_ms: i64) -> i64 {
    let Some(date) = date else {
        return 0;
    };
    let Some(amount) = date
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<i64>().ok())
    else {
        return 0;
    };
    let Some(now) = DateTime::from_timestamp_millis(now_ms) else {
        return 0;
    };
    let result = if date.contains("วินาที") {
        Some(now - Duration::seconds(amount))
    } else if date.contains("นาที") {
        Some(now - Duration::minutes(amount))
    } else if date.contains("ชั่วโมง") {
        Some(now - Duration::hours(amount))
    } else if date.contains("วัน") {
        Some(now - Duration::days(amount))
    } else if date.contains("สัปดาห์") {
        Some(now - Duration::weeks(amount))
    } else if date.contains("เดือน") {
        u32::try_from(amount)
            .ok()
            .and_then(|m| now.checked_sub_months(Months::new(m)))
    } else if date.contains("ปี") {
        u32::try_from(amount)
            .ok()
            .and_then(|y| y.checked_mul(12))
            .and_then(|m| now.checked_sub_months(Months::new(m)))
    } else {
        return 0;
    };
    result.map_or(0, |dt| dt.timestamp_millis())
}

#[async_trait]
impl Source for NekoHentai {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: "Tap 'Reset' to load filters".into(),
        }])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let html = self.get_text(&format!("{BASE_URL}/")).await?;
        let doc = Html::parse_document(&html);
        let mangas = select_all(&doc, ".bg-top div.col-sm-12")
            .into_iter()
            .filter_map(|el| {
                let link = el_select_first(el, ".sr-title-sm a")?;
                let abs = resolve_url(BASE_URL, link.value().attr("href")?)?;
                let url = slug_from_url(&abs)?;
                let title = elem_text(link);
                let thumbnail_url =
                    el_select_first(el, ".img-top-image").and_then(background_image);
                Some(SManga {
                    url,
                    title: Some(title),
                    artist: None,
                    author: None,
                    description: None,
                    genre: None,
                    status: 0,
                    thumbnail_url,
                    update_strategy: UpdateStrategy::AlwaysUpdate,
                    initialized: false,
                    memo: Map::new(),
                    ..Default::default()
                })
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(page, &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let keyword = query.trim();
        if !keyword.is_empty() {
            let mut search_page = Url::parse(&format!("{BASE_URL}/search/"))
                .map_err(|err| SourceError::Other(err.to_string()))?;
            search_page.query_pairs_mut().append_pair("s", keyword);
            let form_body = url::form_urlencoded::Serializer::new(String::new())
                .append_pair("keysearch", keyword)
                .finish();
            let req = Request::post(
                format!("{BASE_URL}/controller/search.php"),
                form_body.into_bytes(),
            )
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Referer", search_page.as_str());
            let resp = self.net.send(req).await?.success()?;
            let doc = Html::parse_document(&resp.text());
            let mangas = select_all(&doc, "div.item-grid")
                .into_iter()
                .filter_map(|el| manga_from_card(el, BASE_URL))
                .collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        self.listing(page, &[]).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_url = Self::manga_url(&manga);
        let html = self.get_text(&manga_url).await?;
        let now_ms = (self.clock)();
        let (details, last_page, mut all_chapters, early_return) = {
            let doc = Html::parse_document(&html);
            let mut details = parse_manga_details(manga, &doc, &manga_url)?;
            if select_first(&doc, "#manga-content").is_some() {
                details.status = 2;
                details.update_strategy = UpdateStrategy::OnlyFetchOnce;
                let chapter = oneshot_chapter(&details, &doc, now_ms)
                    .ok_or_else(|| SourceError::Other("missing oneshot chapter".into()))?;
                (details, 1, vec![chapter], true)
            } else if !fetch_chapters {
                (details, 1, chapters, true)
            } else {
                let last_page = select_all(&doc, "select.form-control option")
                    .into_iter()
                    .filter_map(|opt| opt.value().attr("value"))
                    .filter_map(|val| resolve_url(&manga_url, val))
                    .filter_map(|abs| Url::parse(&abs).ok())
                    .filter_map(|u| {
                        u.query_pairs()
                            .find(|(k, _)| k == "page")
                            .and_then(|(_, v)| v.parse::<i32>().ok())
                    })
                    .max()
                    .unwrap_or(1);
                let first_chapters: Vec<SChapter> = select_all(&doc, "div.ep-row")
                    .into_iter()
                    .filter_map(|row| chapter_from_row(row, &manga_url, now_ms))
                    .collect();
                (details, last_page, first_chapters, false)
            }
        };
        if early_return {
            return Ok(MangaUpdate {
                manga: details,
                chapters: all_chapters,
                related: None,
            });
        }
        for p in 2..=last_page {
            let mut url =
                Url::parse(&manga_url).map_err(|err| SourceError::Other(err.to_string()))?;
            url.query_pairs_mut().append_pair("page", &p.to_string());
            let page_html = self.get_text(url.as_str()).await?;
            let page_doc = Html::parse_document(&page_html);
            all_chapters.extend(
                select_all(&page_doc, "div.ep-row")
                    .into_iter()
                    .filter_map(|row| chapter_from_row(row, url.as_str(), now_ms)),
            );
        }
        all_chapters.reverse();
        Ok(MangaUpdate {
            manga: details,
            chapters: all_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = Self::chapter_url(chapter);
        let html = self.get_text(&url).await?;
        let doc = Html::parse_document(&html);
        let pages = select_all(&doc, "#manga-content img")
            .into_iter()
            .enumerate()
            .map(|(index, img)| {
                let raw = img
                    .value()
                    .attr("data-src")
                    .or_else(|| img.value().attr("src"));
                let image_url = raw.and_then(|src| resolve_url(&url, src));
                Page {
                    index: i32::try_from(index).unwrap_or(0),
                    url: String::new(),
                    image_url,
                    music_key: None,
                }
            })
            .collect();
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}
