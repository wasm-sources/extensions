mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDateTime, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::{Net, Request};
use regex::Regex;
use scraper::Html;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, document_base, jsoup_text, parse_selector, select_first};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 2_160_305_004_161_233_114;
const BASE_URL: &str = "https://www.aymry.com";
const BASE_HOST: &str = "www.aymry.com";
const PAGE_SIZE: usize = 48;
const MOBILE_USER_AGENT: &str = "Mozilla/5.0 (Linux; Android 13; Pixel 7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Mobile Safari/537.36";
const STATUS_LABELS: &[&str] = &["全部", "连载中", "已完结"];
const STATUS_VALUES: &[&str] = &["3", "4", "1"];

static IMAGE_COUNT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"num:'(\d+)',count:'(\d+)'").ok());

pub struct Aymry {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl Aymry {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "艾米漫画".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("艾米漫画 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let request = Request::get(url).header("User-Agent", MOBILE_USER_AGENT);
        let response = self.net.send(request).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = document_base(&document, &response.url)?;
        Ok((document, base))
    }

    async fn get_manga_list(&self, page: i32, status: &str) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/lists/9/%E5%85%A8%E9%83%A8/{status}/{page}.html");
        let (document, base) = self.get_document(&url).await?;
        let mangas = parse_mangas(&document, &base, ".comic-item a", ".title")?;
        let has_next_page = mangas.len() == PAGE_SIZE;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }
}

fn parse_mangas(
    document: &Html,
    base: &Url,
    card_css: &str,
    title_css: &str,
) -> Result<Vec<SManga>, SourceError> {
    let card_sel = parse_selector(card_css)?;
    let heading_sel = parse_selector(title_css)?;
    let img_sel = parse_selector("img")?;
    let mut mangas = Vec::new();
    for card in document.select(&card_sel) {
        let href = card.attr("href").unwrap_or_default();
        let url = href
            .strip_prefix("/book/")
            .unwrap_or(href)
            .strip_suffix('/')
            .unwrap_or_else(|| href.strip_prefix("/book/").unwrap_or(href))
            .to_owned();
        let title_el = card
            .select(&heading_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let thumbnail_url = card
            .select(&img_sel)
            .next()
            .map(|img| abs_url(base, img, "src"))
            .filter(|s| !s.is_empty());
        mangas.push(SManga {
            url,
            title: Some(jsoup_text(title_el)),
            thumbnail_url,
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn parse_manga_details(document: &Html, base: &Url, id: &str) -> Result<SManga, SourceError> {
    let title_el = select_first(document, "#js_comic-title")?
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let thumbnail_url = select_first(document, ".book-cover img")?
        .map(|img| abs_url(base, img, "src"))
        .filter(|s| !s.is_empty());
    let author = select_first(document, ".book-name .author")?.map(|el| {
        jsoup_text(el)
            .split([',', '|'])
            .map(str::trim)
            .collect::<Vec<_>>()
            .join(", ")
    });
    let status = match select_first(document, ".book-cover .origin")?
        .map(jsoup_text)
        .as_deref()
    {
        Some("连载") => 1,
        Some("完结") => 2,
        _ => 0,
    };
    let description = select_first(document, "#js_desc_content")?.and_then(|el| {
        let mut md = MarkdownDescription::default();
        md.description_html(&el.inner_html(), base.as_str(), true);
        md.build()
    });
    let genre_sel = parse_selector(".types a.type")?;
    let genres: Vec<String> = document.select(&genre_sel).map(jsoup_text).collect();
    Ok(SManga {
        url: id.to_owned(),
        title: Some(jsoup_text(title_el)),
        thumbnail_url,
        author,
        status,
        description,
        genres,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_shanghai_datetime(text: &str) -> i64 {
    let Ok(naive) = NaiveDateTime::parse_from_str(text.trim(), "%Y-%m-%d %H:%M:%S") else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(8 * 3600) else {
        return 0;
    };
    offset
        .from_local_datetime(&naive)
        .single()
        .map_or(0, |dt| dt.timestamp_millis())
}

fn parse_chapters(
    document: &Html,
    base: &Url,
    manga_id: &str,
) -> Result<Vec<SChapter>, SourceError> {
    let updated = select_first(document, ".update_time")?
        .map_or(0, |el| parse_shanghai_datetime(&jsoup_text(el)));
    let link_sel = parse_selector("a.comic-chapter-link")?;
    let mut items = Vec::new();
    for link in document.select(&link_sel) {
        let full_href = abs_url(base, link, "href");
        let parsed = Url::parse(&full_href).map_err(|error| {
            SourceError::Other(format!("invalid chapter url {full_href}: {error}"))
        })?;
        let raw_id = parsed
            .path_segments()
            .and_then(Iterator::last)
            .unwrap_or_default()
            .trim_end_matches(".html")
            .to_owned();
        let sort_key = raw_id
            .parse::<i64>()
            .map_err(|error| SourceError::Other(format!("invalid chapter id {raw_id}: {error}")))?;
        items.push((sort_key, raw_id, jsoup_text(link)));
    }
    items.sort_by_key(|item| std::cmp::Reverse(item.0));
    let mut chapters = Vec::with_capacity(items.len());
    for (index, (_, id, name)) in items.into_iter().enumerate() {
        let mut memo = Map::new();
        memo.insert("manga".to_owned(), Value::String(manga_id.to_owned()));
        chapters.push(SChapter {
            url: id,
            name,
            date_upload: if index == 0 { updated } else { 0 },
            memo,
            number: Some("nan".to_owned()),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn chapter_url(chapter: &SChapter) -> String {
    let manga_id = chapter
        .memo
        .get("manga")
        .and_then(Value::as_str)
        .unwrap_or_default();
    format!("{BASE_URL}/chapter/{manga_id}/{}.html", chapter.url)
}

fn extract_page_count(document: &Html) -> Result<(usize, usize), SourceError> {
    let script_sel = parse_selector("script")?;
    let script = document
        .select(&script_sel)
        .map(|el| el.text().collect::<String>())
        .find(|text| text.contains("var read"))
        .ok_or_else(|| SourceError::Other("missing reader script".to_owned()))?;
    let regex = IMAGE_COUNT
        .as_ref()
        .ok_or_else(|| SourceError::Other("invalid image count regex".to_owned()))?;
    let captures = regex
        .captures(&script)
        .ok_or_else(|| SourceError::Other("missing image count".to_owned()))?;
    let size = captures
        .get(1)
        .and_then(|m| m.as_str().parse::<usize>().ok())
        .filter(|&n| n > 0)
        .ok_or_else(|| SourceError::Other("invalid page size".to_owned()))?;
    let count = captures
        .get(2)
        .and_then(|m| m.as_str().parse::<usize>().ok())
        .ok_or_else(|| SourceError::Other("invalid image count".to_owned()))?;
    Ok((size, count))
}

fn status_from_filters(filters: &[FilterChange]) -> &'static str {
    filters
        .iter()
        .find(|change| change.position == 1)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|idx| STATUS_VALUES.get(idx).copied())
        .unwrap_or("3")
}

fn resolve_manga_id(raw_url: &str) -> Option<String> {
    let url = Url::parse(raw_url).ok()?;
    if url.host_str() != Some(BASE_HOST) {
        return None;
    }
    let id = url.path_segments()?.nth(1)?.parse::<i64>().ok()?;
    Some(id.to_string())
}

#[async_trait]
impl Source for Aymry {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_document(&format!("{BASE_URL}/")).await?;
        let raw = parse_mangas(&document, &base, ".card a", ".card-title")?;
        let mut seen = HashSet::new();
        let mangas = raw
            .into_iter()
            .filter(|m| seen.insert(m.url.clone()))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_manga_list(page, "3").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            let status = status_from_filters(filters);
            return self.get_manga_list(page, status).await;
        }
        let mut url = Url::parse(&format!("{BASE_URL}/search"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut().append_pair("searchkey", trimmed);
        let (document, base) = self.get_document(url.as_str()).await?;
        let mangas = parse_mangas(&document, &base, ".comic-item a", ".title")?;
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "关键词搜索时不使用筛选".to_owned(),
            },
            Filter::Select {
                name: "进度".to_owned(),
                values: STATUS_LABELS.iter().map(|s| (*s).to_owned()).collect(),
                default: 0,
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
        let url = format!("{BASE_URL}/book/{}/", manga.url);
        let (document, base) = self.get_document(&url).await?;
        let updated = parse_manga_details(&document, &base, &manga.url)?;
        let chapters = parse_chapters(&document, &base, &manga.url)?;
        Ok(MangaUpdate {
            manga: updated,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|item| format!("{BASE_URL}/book/{}/", item.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let base_chapter_url = chapter_url(chapter);
        let mut pages = Vec::new();
        let total_pages = {
            let (first_doc, _) = self.get_document(&base_chapter_url).await?;
            let (size, count) = extract_page_count(&first_doc)?;
            append_chapter_pages(&first_doc, &mut pages)?;
            count.div_ceil(size)
        };
        let prefix = base_chapter_url.trim_end_matches(".html");
        for page_num in 2..=total_pages {
            let next_url = format!("{prefix}_{page_num}.html");
            let (doc, _) = self.get_document(&next_url).await?;
            append_chapter_pages(&doc, &mut pages)?;
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let request = Request::get(url).header("User-Agent", MOBILE_USER_AGENT);
        let fetched = self.net.send(request).await?.success()?.into_fetched();
        if let Some(sender) = progress {
            let _sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        let request = Request::get(url).header("User-Agent", MOBILE_USER_AGENT);
        Ok(self.net.send(request).await?.success()?.into_fetched())
    }

    async fn set_preference(
        &self,
        _index: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(resolve_manga_id(url).is_some())
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let id = resolve_manga_id(url).ok_or(SourceError::NotFound)?;
        let update = self
            .manga_update(
                SManga {
                    url: id,
                    ..SManga::default()
                },
                Vec::new(),
                true,
                false,
            )
            .await?;
        Ok(ResolvedResource::Manga {
            manga: update.manga,
            chapter: None,
        })
    }
}

fn append_chapter_pages(doc: &Html, pages: &mut Vec<Page>) -> Result<(), SourceError> {
    let img_sel = parse_selector(".acgn-reader-chapter__item img[src^=http]")?;
    for img in doc.select(&img_sel) {
        let index =
            i32::try_from(pages.len()).map_err(|error| SourceError::Other(error.to_string()))?;
        pages.push(Page {
            index,
            url: String::new(),
            image_url: img.attr("src").map(str::to_owned),
            music_key: None,
        });
    }
    Ok(())
}
