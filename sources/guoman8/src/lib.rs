mod html;
mod unpacker;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::NaiveDate;
use ext_common::api::{
    ExtraInfo, Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, document_base, jsoup_text, parse_selector, select_first};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 7_024_429_962_748_324_561;
const BASE_URL: &str = "https://www.guoman8.cc";
const BASE_DOMAIN: &str = "guoman8.cc";
const IMAGE_HOST: &str = "https://images.tingliu.cc";
const HEADER_NOTE: &str = "关键词搜索时不使用筛选";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const SHANGHAI_OFFSET_MS: i64 = 8 * 3_600 * 1_000;

const SORTS: &[(&str, &str)] = &[
    ("人气最旺", "order-hits"),
    ("最近更新", "order-addtime"),
    ("最新发布", "order-id"),
    ("评分最高", "order-gold"),
];

#[derive(Clone)]
struct FilterGroup {
    name: String,
    options: Vec<(String, String)>,
}

pub struct Guoman8 {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    filter_groups: Mutex<Option<Vec<FilterGroup>>>,
}

impl Guoman8 {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "国漫吧".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("国漫吧 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            filter_groups: Mutex::new(None),
        }
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let mut response = self.net.send(Request::get(url)).await?;
        if response.code == 403 && response.text().contains("window.location.href") {
            response = self.net.send(Request::get(url)).await?;
        }
        let response = response.success()?;
        let document = Html::parse_document(&response.text());
        let base = document_base(&document, &response.url)?;
        Ok((document, base))
    }

    async fn get_manga_list(&self, kind: &str, options: &str) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("cannot modify url path".to_owned()))?
            .push(kind)
            .push(options);
        let (document, base) = self.get_document(url.as_str()).await?;
        let card_sel = parse_selector("#contList a.bcover, .book-result a.bcover")?;
        let img_sel = parse_selector("img")?;
        let pager_sel = parse_selector(".pager a")?;
        let mut mangas = Vec::new();
        for card in document.select(&card_sel) {
            let href = abs_url(&base, card, "href");
            let parsed = Url::parse(&href)
                .map_err(|error| SourceError::Other(format!("invalid url {href}: {error}")))?;
            let id = parsed
                .path_segments()
                .and_then(|mut segments| segments.next())
                .unwrap_or_default()
                .to_owned();
            let title = card.attr("title").unwrap_or_default().to_owned();
            let thumbnail_url = card.select(&img_sel).next().and_then(|img| {
                let raw = img
                    .attr("data-src")
                    .filter(|value| !value.is_empty())
                    .or_else(|| img.attr("src"))?;
                Some(to_cover_url(raw))
            });
            mangas.push(SManga {
                url: id,
                title: Some(title),
                thumbnail_url,
                ..SManga::default()
            });
        }
        let has_next_page = document
            .select(&pager_sel)
            .any(|anchor| jsoup_text(anchor).contains("下一页"));
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn fetch_manga_update(&self, manga_id: &str) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}/{manga_id}/");
        let (document, base) = self.get_document(&url).await?;
        let manga = parse_manga_details(&document, manga_id)?;
        let chapters = parse_chapters(&document, &base, manga_id)?;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    fn build_filters(groups: Option<&[FilterGroup]>) -> Vec<Filter> {
        let mut filters = vec![Filter::Header {
            name: HEADER_NOTE.to_owned(),
        }];
        if let Some(groups) = groups {
            for group in groups {
                let mut values = Vec::with_capacity(group.options.len() + 1);
                values.push("全部".to_owned());
                values.extend(group.options.iter().map(|(label, _)| label.clone()));
                filters.push(Filter::Select {
                    name: group.name.clone(),
                    values,
                    default: 0,
                });
            }
        }
        filters.push(Filter::Select {
            name: "排序".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        });
        if groups.is_none() {
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: FILTER_HINT.to_owned(),
            });
        }
        filters
    }

    async fn load_filter_groups(&self) -> Result<Vec<FilterGroup>, SourceError> {
        if let Some(cached) = self
            .filter_groups
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
        {
            return Ok(cached);
        }
        let (document, base) = self.get_document(&format!("{BASE_URL}/list/")).await?;
        let filter_sel = parse_selector(".filter-nav .filter")?;
        let label_sel = parse_selector("label")?;
        let link_sel = parse_selector("a")?;
        let mut groups = Vec::new();
        for filter in document.select(&filter_sel) {
            let raw_name = filter
                .select(&label_sel)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing filter label".to_owned()))?;
            let name = raw_name
                .strip_prefix("按")
                .unwrap_or(&raw_name)
                .strip_suffix("：")
                .unwrap_or(&raw_name)
                .to_owned();
            let mut options = Vec::new();
            for link in filter.select(&link_sel).skip(1) {
                let href = abs_url(&base, link, "href");
                let parsed = Url::parse(&href)
                    .map_err(|error| SourceError::Other(format!("invalid url {href}: {error}")))?;
                let seg = percent_decode(
                    parsed
                        .path_segments()
                        .and_then(Iterator::last)
                        .unwrap_or_default(),
                );
                let val = seg.split("-order").next().unwrap_or(&seg).to_owned();
                options.push((jsoup_text(link), val));
            }
            groups.push(FilterGroup { name, options });
        }
        if let Ok(mut guard) = self.filter_groups.lock() {
            *guard = Some(groups.clone());
        }
        Ok(groups)
    }

    async fn select_groups_for_search(&self) -> Result<Vec<Vec<String>>, SourceError> {
        let groups = self.load_filter_groups().await?;
        let mut all = Vec::with_capacity(groups.len() + 1);
        for group in groups {
            let mut vals = Vec::with_capacity(group.options.len() + 1);
            vals.push(String::new());
            vals.extend(group.options.into_iter().map(|(_, val)| val));
            all.push(vals);
        }
        all.push(SORTS.iter().map(|(_, val)| (*val).to_owned()).collect());
        Ok(all)
    }
}

fn to_cover_url(raw: &str) -> String {
    to_https(&raw.replace("i.mangagod.com", "img.guoman8.cc"))
}

fn to_https(raw: &str) -> String {
    raw.strip_prefix("http://")
        .map_or_else(|| raw.to_owned(), |rest| format!("https://{rest}"))
}

fn extract_links(document: &Html, label: &str) -> Result<Vec<String>, SourceError> {
    let span_sel = parse_selector(".detail-list span")?;
    let strong_sel = parse_selector("strong")?;
    let link_sel = parse_selector("a")?;
    let mut results = Vec::new();
    for span in document.select(&span_sel) {
        let has_label = span.select(&strong_sel).any(|strong| {
            strong.parent().is_some_and(|p| p == *span) && jsoup_text(strong).contains(label)
        });
        if has_label {
            for anchor in span.select(&link_sel) {
                results.push(jsoup_text(anchor));
            }
        }
    }
    Ok(results)
}

fn extract_intro(document: &Html) -> Result<Option<String>, SourceError> {
    let p_sel = parse_selector("#intro-all p")?;
    let parts: Vec<String> = document
        .select(&p_sel)
        .map(|el| jsoup_text(el).trim_end_matches('…').to_owned())
        .collect();
    let mut iter = parts.into_iter();
    let Some(mut acc) = iter.next() else {
        return Ok(None);
    };
    for end in iter {
        let overlap = (0..=3)
            .rev()
            .find(|&n| {
                let tail: String = acc
                    .chars()
                    .rev()
                    .take(n)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                end.starts_with(&tail)
            })
            .unwrap_or(0);
        let rest: String = end.chars().skip(overlap).collect();
        acc.push_str(&rest);
    }
    Ok(Some(acc))
}

fn parse_manga_details(document: &Html, manga_id: &str) -> Result<SManga, SourceError> {
    let region = extract_links(document, "漫画地区")?.into_iter().next();
    let title = select_first(document, ".book-title h1")?
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let alt_titles: Vec<String> = extract_links(document, "漫画别名")?
        .into_iter()
        .flat_map(|item| item.split('，').map(str::to_owned).collect::<Vec<_>>())
        .map(|item| item.trim().to_owned())
        .filter(|item| !item.is_empty())
        .collect();
    let thumbnail_url = select_first(document, ".hcover img")?
        .and_then(|img| img.attr("src"))
        .map(to_cover_url);
    let authors = extract_links(document, "漫画作者")?;
    let author = if authors.is_empty() {
        None
    } else {
        Some(authors.join(", "))
    };
    let status = match select_first(document, ".status strong + span")?
        .map(jsoup_text)
        .as_deref()
    {
        Some("连载中") => 1,
        Some("已完结") => 2,
        _ => 0,
    };
    let original_language = match region.as_deref() {
        Some("日本漫画") => Some("ja".to_owned()),
        Some("韩国漫画") => Some("ko".to_owned()),
        Some("国产漫画" | "港台漫画") => Some("zh".to_owned()),
        _ => None,
    };
    let intro = extract_intro(document)?;
    let mut md = MarkdownDescription::default();
    if let Some(text) = intro.as_deref() {
        md.description_text(text);
    }
    let description = md.build();
    let mut genres = Vec::new();
    if let Some(ref reg) = region {
        genres.push(reg.clone());
    }
    genres.extend(extract_links(document, "漫画剧情")?);
    let years = extract_links(document, "出品年代")?;
    let extra_info = if years.is_empty() {
        Vec::new()
    } else {
        vec![ExtraInfo {
            label: "出品年代".to_owned(),
            value: years.join(", "),
        }]
    };
    Ok(SManga {
        url: manga_id.to_owned(),
        title: Some(title),
        alt_titles,
        thumbnail_url,
        author,
        status,
        original_language,
        description,
        genres,
        extra_info,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapters(
    document: &Html,
    base: &Url,
    manga_id: &str,
) -> Result<Vec<SChapter>, SourceError> {
    let newest = select_first(document, ".detail-list .status a")?
        .and_then(|anchor| anchor.attr("href"))
        .map(str::to_owned);
    let red_sel = parse_selector(".status .red")?;
    let updated = document
        .select(&red_sel)
        .next_back()
        .map(jsoup_text)
        .and_then(|text| parse_shanghai_date(&text))
        .unwrap_or(0);
    let ul_sel = parse_selector(".chapter-list ul")?;
    let link_sel = parse_selector("a")?;
    let uls: Vec<_> = document.select(&ul_sel).collect();
    let mut chapters = Vec::new();
    for ul in uls.into_iter().rev() {
        for link in ul.select(&link_sel) {
            let href = abs_url(base, link, "href");
            let parsed = Url::parse(&href)
                .map_err(|error| SourceError::Other(format!("invalid url {href}: {error}")))?;
            let slug = parsed
                .path_segments()
                .and_then(Iterator::last)
                .unwrap_or_default()
                .strip_suffix(".html")
                .unwrap_or_default()
                .to_owned();
            let raw_href = link.attr("href");
            let date_upload = if newest.as_deref().is_some() && raw_href == newest.as_deref() {
                updated
            } else {
                0
            };
            let mut memo = serde_json::Map::new();
            memo.insert(
                "manga".to_owned(),
                serde_json::Value::String(manga_id.to_owned()),
            );
            chapters.push(SChapter {
                url: slug,
                name: link.attr("title").unwrap_or_default().to_owned(),
                date_upload,
                memo,
                ..SChapter::default()
            });
        }
    }
    Ok(chapters)
}

fn parse_shanghai_date(raw: &str) -> Option<i64> {
    let date = NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d").ok()?;
    let dt = date.and_hms_opt(0, 0, 0)?;
    Some(dt.and_utc().timestamp_millis() - SHANGHAI_OFFSET_MS)
}

fn resolve_manga_id(raw_url: &str) -> Option<String> {
    let parsed = Url::parse(raw_url).ok()?;
    let host = parsed.host_str()?;
    if host != BASE_DOMAIN && !host.ends_with(&format!(".{BASE_DOMAIN}")) {
        return None;
    }
    let first = parsed.path_segments()?.next()?;
    let id = first.parse::<i64>().ok()?;
    Some(id.to_string())
}

#[async_trait]
impl Source for Guoman8 {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_manga_list("list", &format!("order-hits-p-{page}"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_manga_list("list", &format!("order-addtime-p-{page}"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            return self
                .get_manga_list("search", &format!("q_{trimmed}-p-{page}"))
                .await;
        }
        let groups = self.select_groups_for_search().await?;
        let mut selected = Vec::new();
        for (idx, values) in groups.iter().enumerate() {
            let filter_idx = i32::try_from(idx + 1).unwrap_or(i32::MAX);
            let state = filters
                .iter()
                .find(|change| change.position == filter_idx)
                .and_then(|change| change.select_state)
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(0);
            if let Some(val) = values.get(state)
                && !val.is_empty()
            {
                selected.push(val.as_str());
            }
        }
        self.get_manga_list("list", &format!("{}-p-{page}", selected.join("-")))
            .await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let groups = self
            .filter_groups
            .lock()
            .ok()
            .and_then(|guard| guard.clone());
        Ok(Self::build_filters(groups.as_deref()))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_manga_update(&manga.url).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|item| format!("{BASE_URL}/{}/", item.url));
        let chapter_urls = chapters
            .iter()
            .map(|ch| {
                ch.memo
                    .get("manga")
                    .and_then(serde_json::Value::as_str)
                    .map(|manga_id| format!("{BASE_URL}/{manga_id}/{}.html", ch.url))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let manga_id = chapter
            .memo
            .get("manga")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| SourceError::Other("missing manga id in chapter memo".to_owned()))?;
        let url = format!("{BASE_URL}/{manga_id}/{}.html", chapter.url);
        let (document, _) = self.get_document(&url).await?;
        let script_sel = parse_selector("script")?;
        let script = document
            .select(&script_sel)
            .map(|el| el.text().collect::<String>())
            .find(|text| text.contains("eval"))
            .ok_or_else(|| SourceError::Other("missing packed script".to_owned()))?;
        let unpacked = unpacker::unpack(&script);
        let after_fs = unpacked
            .split_once("\"fs\":")
            .map(|(_, rest)| rest)
            .ok_or_else(|| SourceError::Other("missing fs in unpacked script".to_owned()))?;
        let raw_list = after_fs
            .split_once(",\"fc\"")
            .map(|(before, _)| before)
            .ok_or_else(|| SourceError::Other("missing fc in unpacked script".to_owned()))?;
        let files: Vec<String> = serde_json::from_str(raw_list)
            .map_err(|error| SourceError::Other(format!("invalid page list json: {error}")))?;
        let mut pages = Vec::new();
        for file in files.into_iter().filter(|f| !f.is_empty()) {
            let index = i32::try_from(pages.len())
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let image_url = if file.starts_with('/') {
                format!("{IMAGE_HOST}{file}")
            } else {
                to_https(&file)
            };
            pages.push(Page {
                index,
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            });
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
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
        let update = self.fetch_manga_update(&id).await?;
        Ok(ResolvedResource::Manga {
            manga: update.manga,
            chapter: None,
        })
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes.get(i) == Some(&b'%')
            && let (Some(&hi), Some(&lo)) = (bytes.get(i + 1), bytes.get(i + 2))
            && let (Some(h), Some(l)) = (hex_val(hi), hex_val(lo))
        {
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        if let Some(&b) = bytes.get(i) {
            out.push(b);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
