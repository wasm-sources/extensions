mod dto;
mod filters;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use chrono::{Datelike, Duration, FixedOffset, NaiveDateTime, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::{ElementRef, Html, Selector};
use serde::de::DeserializeOwned;
use tokio::sync::Mutex;
use url::{Url, form_urlencoded};

use crate::dto::{
    ImageList, MangaList, clean_author, clean_description, clean_title, reading_mode,
};

const DATE_FORMAT: &str = "%Y-%m-%d %H:%M:%S";
const SHANGHAI_OFFSET_SECS: i32 = 8 * 3600;
const READER_TTL_MS: i64 = 5 * 60 * 1000;
const MOBILE_UA: &str = "Mozilla/5.0 (Linux; Android 13; Pixel 7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Mobile Safari/537.36";

const MANSHEN_ID: i64 = 2_266_629_538_225_145_461;
const YEMAN_ID: i64 = 4_547_276_979_067_089_996;

const MANSHEN_MIRRORS: &[&str] = &[
    "https://manshen.mikeno.xyz",
    "https://manshen.kakeno.xyz",
    "https://manshen.rasoya.xyz",
    "https://manshen.ratuno.xyz",
    "https://manshen.tomoya.xyz",
    "https://m.mhkami.com",
    "https://2cycomic.com",
];

const YEMAN_BASE: &str = "https://yemancomic.com";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Manshen,
    Yeman,
}

struct Reader {
    token: String,
    page_count: usize,
    opened_at: i64,
    images: HashMap<usize, String>,
}

pub struct MHkami {
    kind: Kind,
    info: SourceInfo,
    net: Net,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    mirror: AtomicUsize,
    readers: Mutex<HashMap<String, Reader>>,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|error| SourceError::Other(error.to_string()))
}

fn text_of(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn resolve_url(base: &str, href: &str) -> Option<String> {
    let base = Url::parse(base).ok()?;
    base.join(href.trim()).ok().map(String::from)
}

fn parse_json<T: DeserializeOwned>(response: &Response) -> Result<T, SourceError> {
    serde_json::from_slice(&response.body).map_err(|error| SourceError::Other(error.to_string()))
}

fn parse_shanghai_datetime(raw: &str) -> i64 {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return 0;
    }
    let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, DATE_FORMAT) else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(SHANGHAI_OFFSET_SECS) else {
        return 0;
    };
    offset
        .from_local_datetime(&naive)
        .earliest()
        .map_or(0, |dt| dt.timestamp_millis())
}

fn parse_latest_items(response: &Response) -> Result<Vec<SManga>, SourceError> {
    let doc = Html::parse_document(&response.text());
    let item_sel = selector(".update-body li.comic-item")?;
    let link_sel = selector("a")?;
    let title_sel = selector("p.title")?;
    let img_sel = selector("img")?;
    let mut mangas = Vec::new();
    for item in doc.select(&item_sel) {
        let Some(link) = item.select(&link_sel).next() else {
            continue;
        };
        let Some(heading) = item.select(&title_sel).next() else {
            continue;
        };
        let href = link.value().attr("href").unwrap_or_default();
        let id = href
            .strip_prefix("/book/")
            .unwrap_or(href)
            .trim_matches('/')
            .to_owned();
        let thumbnail_url = item
            .select(&img_sel)
            .next()
            .and_then(|img| img.value().attr("src"))
            .and_then(|src| resolve_url(&response.url, src));
        mangas.push(SManga {
            url: id,
            title: Some(clean_title(&text_of(heading))),
            thumbnail_url,
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn parse_details_and_chapters(
    manga: &SManga,
    response: &Response,
) -> Result<MangaUpdate, SourceError> {
    let doc = Html::parse_document(&response.text());
    let title_sel = selector("#js_comic-title")?;
    let head_title_sel = selector("title")?;
    let tag_sel = selector(".types a.type")?;
    let cover_sel = selector(".book-cover img")?;
    let author_sel = selector("span.author")?;
    let origin_sel = selector("span.origin")?;
    let desc_sel = selector("#js_desc_content")?;
    let chapter_sel = selector("a.comic-chapter-link")?;
    let update_sel = selector(".update_time")?;

    let heading = doc
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing comic title".into()))?;
    let manga_title = clean_title(&text_of(heading));
    let tags: Vec<String> = doc.select(&tag_sel).map(text_of).collect();
    let doc_title = doc.select(&head_title_sel).next().map_or_default(text_of);
    let alt_titles: Vec<String> = doc_title
        .split_once("又名")
        .map_or("", |(_, rest)| rest)
        .split(" 最新章节")
        .next()
        .unwrap_or_default()
        .split([',', '、'])
        .map(|part| clean_title(part.trim()))
        .filter(|part| !part.is_empty() && part != &manga_title)
        .collect();
    let thumbnail_url = doc
        .select(&cover_sel)
        .next()
        .and_then(|img| img.value().attr("src"))
        .and_then(|src| resolve_url(&response.url, src));
    let author = doc
        .select(&author_sel)
        .next()
        .and_then(|el| clean_author(&text_of(el)));
    let status = match doc.select(&origin_sel).next().map(text_of).as_deref() {
        Some("连载") => 1,
        Some("完结") => 2,
        _ => 0,
    };
    let description = doc
        .select(&desc_sel)
        .next()
        .and_then(|el| clean_description(&text_of(el)));

    let details = SManga {
        url: manga.url.clone(),
        title: Some(manga_title),
        alt_titles,
        thumbnail_url,
        author,
        status,
        description,
        genres: tags.clone(),
        reading_mode: reading_mode(&tags),
        initialized: true,
        ..SManga::default()
    };

    let mut chapters: Vec<SChapter> = doc
        .select(&chapter_sel)
        .map(|link| SChapter {
            url: link.value().attr("href").unwrap_or_default().to_owned(),
            name: text_of(link),
            ..SChapter::default()
        })
        .collect();
    chapters.reverse();
    if let Some(first) = chapters.first_mut()
        && let Some(update_el) = doc.select(&update_sel).next()
    {
        first.date_upload = parse_shanghai_datetime(&text_of(update_el));
    }

    Ok(MangaUpdate {
        manga: details,
        chapters,
        related: None,
    })
}

fn parse_reader(html: &str, opened_at: i64) -> Result<Reader, SourceError> {
    let doc = Html::parse_document(html);
    let slot_sel = selector(".reader-pic-slot")?;
    let mut token = String::new();
    let mut count = 0_usize;
    for slot in doc.select(&slot_sel) {
        if token.is_empty()
            && let Some(ctok) = slot.value().attr("data-ctok")
        {
            ctok.clone_into(&mut token);
        }
        count += 1;
    }
    Ok(Reader {
        token,
        page_count: count,
        opened_at,
        images: HashMap::new(),
    })
}

fn parse_book_id(url: &Url, is_yeman: bool) -> Option<String> {
    let host = url.host_str()?;
    if host.contains("yemancomic") != is_yeman {
        return None;
    }
    let mut segments = url.path_segments()?;
    let _first = segments.next()?;
    let second = segments.next()?;
    let id: i64 = second.parse().ok()?;
    Some(id.to_string())
}

impl MHkami {
    #[must_use]
    pub fn new(kind: Kind, net: Net, clock: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        let (id, name, base_url, is_configurable) = match kind {
            Kind::Manshen => (MANSHEN_ID, "漫神", "https://manshen.mikeno.xyz", true),
            Kind::Yeman => (YEMAN_ID, "野蛮漫画", YEMAN_BASE, false),
        };
        Self {
            kind,
            info: SourceInfo {
                id,
                name: name.into(),
                lang: "zh".into(),
                display_name: format!("{name} (ZH)"),
                supports_latest: true,
                is_configurable,
                base_url: Some(base_url.into()),
                home_url: Some(base_url.into()),
            },
            net,
            clock,
            mirror: AtomicUsize::new(0),
            readers: Mutex::new(HashMap::new()),
        }
    }

    fn base_url(&self) -> &'static str {
        match self.kind {
            Kind::Manshen => {
                let idx = self.mirror.load(Ordering::Acquire);
                MANSHEN_MIRRORS
                    .get(idx)
                    .copied()
                    .unwrap_or("https://manshen.mikeno.xyz")
            }
            Kind::Yeman => YEMAN_BASE,
        }
    }

    async fn get(&self, url: &str) -> Result<Response, SourceError> {
        let request = Request::get(url).header("User-Agent", MOBILE_UA);
        self.net.send(request).await?.success()
    }

    fn encode_form(pairs: &[(&str, &str)]) -> Vec<u8> {
        let mut serializer = form_urlencoded::Serializer::new(String::new());
        for (key, value) in pairs {
            serializer.append_pair(key, value);
        }
        serializer.finish().into_bytes()
    }

    async fn post_form(
        &self,
        url: &str,
        referer: Option<&str>,
        pairs: &[(&str, &str)],
    ) -> Result<Response, SourceError> {
        let body = Self::encode_form(pairs);
        let mut request = Request::post(url, body)
            .header("User-Agent", MOBILE_UA)
            .header("Content-Type", "application/x-www-form-urlencoded");
        if let Some(referer) = referer {
            request = request.header("Referer", referer);
        }
        self.net.send(request).await?.success()
    }

    async fn open_reader(&self, chapter_url: &str) -> Result<Reader, SourceError> {
        let html = self.get(chapter_url).await?.text();
        parse_reader(&html, (self.clock)())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        match self.kind {
            Kind::Manshen => {
                let current = self.mirror.load(Ordering::Acquire).to_string();
                let entries: Vec<String> = MANSHEN_MIRRORS
                    .iter()
                    .map(|url| url.strip_prefix("https://").unwrap_or(url).to_owned())
                    .collect();
                let entry_values: Vec<String> =
                    (0..MANSHEN_MIRRORS.len()).map(|i| i.to_string()).collect();
                vec![Preference::ListPreference {
                    key: Some("preferred_mirror".into()),
                    title: Some("镜像站点".into()),
                    summary: Some("%s".into()),
                    visible: true,
                    enabled: true,
                    current_value: Some(current),
                    default: Some("0".into()),
                    entries,
                    entry_values,
                }]
            }
            Kind::Yeman => Vec::new(),
        }
    }
}

#[async_trait]
impl Source for MHkami {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search(page, "", &[]).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let now_ms = (self.clock)();
        let offset = FixedOffset::east_opt(SHANGHAI_OFFSET_SECS)
            .ok_or_else(|| SourceError::Other("invalid timezone offset".into()))?;
        let today = offset
            .timestamp_millis_opt(now_ms)
            .single()
            .ok_or_else(|| SourceError::Other("invalid timestamp".into()))?
            .date_naive();
        let base = self.base_url();
        let mut mangas = Vec::new();
        for days_ago in 0_i64..=2 {
            let day = (today - Duration::days(days_ago))
                .weekday()
                .number_from_monday();
            let response = self.get(&format!("{base}/update/{day}.html")).await?;
            mangas.extend(parse_latest_items(&response)?);
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let base = self.base_url();
        let response = if query.is_empty() {
            let page_str = page.to_string();
            let pairs = [
                ("tags", filters::selected_tag(changes)),
                ("area", filters::selected_area(changes)),
                ("full", filters::selected_status(changes)),
                ("page", page_str.as_str()),
            ];
            self.post_form(&format!("{base}/api/comic/index/lists"), None, &pairs)
                .await?
        } else {
            self.post_form(
                &format!("{base}/api/front/index/search"),
                None,
                &[("key", query)],
            )
            .await?
        };
        let dto: MangaList = parse_json(&response)?;
        Ok(MangasPage {
            mangas: dto
                .data
                .into_iter()
                .map(dto::MangaDto::into_smanga)
                .collect(),
            has_next_page: page < dto.end,
        })
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::list())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{}/book/{}", self.base_url(), manga.url);
        parse_details_and_chapters(&manga, &self.get(&url).await?)
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.base_url();
        Ok((
            manga.map(|item| format!("{base}/book/{}", item.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{base}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        let is_yeman = self.kind == Kind::Yeman;
        Ok(Url::parse(url)
            .ok()
            .and_then(|parsed| parse_book_id(&parsed, is_yeman))
            .is_some())
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let is_yeman = self.kind == Kind::Yeman;
        let id = Url::parse(url)
            .ok()
            .and_then(|parsed| parse_book_id(&parsed, is_yeman))
            .ok_or(SourceError::NotFound)?;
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

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = format!("{}{}", self.base_url(), chapter.url);
        let reader = self.open_reader(&chapter_url).await?;
        let count = reader.page_count;
        self.readers
            .lock()
            .await
            .insert(chapter_url.clone(), reader);
        Ok((0..count)
            .map(|index| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: format!("{chapter_url}#{index}"),
                image_url: None,
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        let page_url =
            Url::parse(&page.url).map_err(|error| SourceError::Other(error.to_string()))?;
        let chapter_url = page.url.split('#').next().unwrap_or(&page.url).to_owned();
        let index: usize = page_url
            .fragment()
            .ok_or_else(|| SourceError::Other("missing page fragment".into()))?
            .parse()
            .map_err(|error| SourceError::Other(format!("invalid page index: {error}")))?;

        let mut readers = self.readers.lock().await;
        let now = (self.clock)();
        readers.retain(|_, reader| now - reader.opened_at <= READER_TTL_MS);
        if !readers.contains_key(&chapter_url) {
            let fresh = self.open_reader(&chapter_url).await?;
            readers.insert(chapter_url.clone(), fresh);
        }
        let reader = readers
            .get_mut(&chapter_url)
            .ok_or_else(|| SourceError::Other("missing reader session".into()))?;
        if !reader.images.contains_key(&index) {
            let offset = index - (index % 10);
            let segments: Vec<&str> = page_url.path_segments().map_or_default(Iterator::collect);
            let id = segments
                .get(2)
                .copied()
                .unwrap_or_default()
                .strip_suffix(".html")
                .unwrap_or_default();
            let aid = segments.get(1).copied().unwrap_or_default();
            let offset_str = offset.to_string();
            let api_url = page_url
                .join("/api/comic/read/pics")
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let response = self
                .post_form(
                    api_url.as_str(),
                    Some(&chapter_url),
                    &[
                        ("id", id),
                        ("aid", aid),
                        ("offset", &offset_str),
                        ("limit", "10"),
                        ("ctok", &reader.token),
                    ],
                )
                .await?;
            let list: ImageList = parse_json(&response)?;
            for (i, url) in list.into_urls().into_iter().enumerate() {
                reader.images.insert(offset + i, url);
            }
        }
        let raw_image = reader
            .images
            .get(&index)
            .ok_or_else(|| SourceError::Other("missing page image".into()))?
            .clone();
        drop(readers);

        let mut resolved =
            Url::parse(&raw_image).map_err(|error| SourceError::Other(error.to_string()))?;
        resolved.set_fragment(Some(&page.url));
        Ok(resolved.into())
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let initial = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let response = self
            .net
            .send(Request::get(&initial).header("User-Agent", MOBILE_UA))
            .await?;
        let final_response = if response.code == 401
            && let Some(page_url) = Url::parse(&initial)
                .ok()
                .and_then(|parsed| parsed.fragment().map(str::to_owned))
        {
            let refreshed = self
                .image_url(&Page {
                    index: 0,
                    url: page_url,
                    image_url: None,
                    music_key: None,
                })
                .await?;
            self.get(&refreshed).await?
        } else {
            response.success()?
        };
        if let Some(tx) = progress {
            let _sent = tx.send(100).await;
        }
        Ok(final_response.into_fetched())
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url).await?.into_fetched())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        index: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if self.kind == Kind::Manshen
            && index == 0
            && let PrefValue::Text(raw) = value
            && let Ok(parsed) = raw.parse::<usize>()
            && parsed < MANSHEN_MIRRORS.len()
        {
            self.mirror.store(parsed, Ordering::Release);
        }
        Ok(self.build_preferences())
    }
}
