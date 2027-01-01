#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

const BASE: &str = "https://arabshentai.com";
const NAME: &str = "هنتاي العرب";
const LANG: &str = "ar";
const ID: i64 = 3_472_625_749_271_868_375;

pub struct ArabsHentai {
    info: SourceInfo,
    net: Net,
    dispatches: Mutex<VecDeque<Instant>>,
    filters_opened: std::sync::atomic::AtomicBool,
    visible_genres: std::sync::Mutex<Option<Vec<String>>>,
}

impl ArabsHentai {
    #[must_use]
    pub fn new(net: Net) -> Self {
        Self {
            info: SourceInfo {
                id: ID,
                name: NAME.to_owned(),
                lang: LANG.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{NAME} ({})", LANG.to_ascii_uppercase()),
                base_url: Some(BASE.to_owned()),
                home_url: Some(BASE.to_owned()),
            },
            net,
            dispatches: Mutex::default(),
            filters_opened: std::sync::atomic::AtomicBool::new(false),
            visible_genres: std::sync::Mutex::new(None),
        }
    }

    async fn send(&self, url: &str) -> Result<Response, SourceError> {
        if matches!(self.net, Net::Host(_)) {
            self.wait_for_slot()?;
        }
        self.net
            .send(Request::get(url).header("Referer", format!("{BASE}/")))
            .await
    }

    fn wait_for_slot(&self) -> Result<(), SourceError> {
        let period = Duration::from_secs(1);
        loop {
            let wait = {
                let mut dispatches = self
                    .dispatches
                    .lock()
                    .map_err(|_error| error("rate limiter unavailable"))?;
                let now = Instant::now();
                while dispatches
                    .front()
                    .is_some_and(|first| now.duration_since(*first) >= period)
                {
                    dispatches.pop_front();
                }
                if dispatches.len() < 2 {
                    dispatches.push_back(now);
                    return Ok(());
                }
                dispatches
                    .front()
                    .map(|first| period.saturating_sub(now.duration_since(*first)))
            };
            if let Some(wait) = wait {
                std::thread::sleep(wait);
            }
        }
    }

    async fn document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.send(url).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = parse_url(&response.url)?;
        let base = first(doc.root_element(), "base[href]")
            .and_then(|node| node.attr("href"))
            .and_then(|href| base.join(href).ok())
            .unwrap_or(base);
        Ok((doc, base))
    }

    async fn download(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.send(url).await?.success()?.into_fetched())
    }
}

fn error(message: impl Into<String>) -> SourceError {
    SourceError::Other(message.into())
}

fn parse_url(url: &str) -> Result<Url, SourceError> {
    Url::parse(url).map_err(|err| error(err.to_string()))
}

fn elements<'a>(root: ElementRef<'a>, css: &str) -> Vec<ElementRef<'a>> {
    Selector::parse(css).map_or_else(|_| Vec::new(), |selector| root.select(&selector).collect())
}

fn first<'a>(root: ElementRef<'a>, css: &str) -> Option<ElementRef<'a>> {
    root.select(&Selector::parse(css).ok()?).next()
}

fn text(node: ElementRef<'_>) -> String {
    node.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn absolute(node: ElementRef<'_>, key: &str, base: &Url) -> String {
    resolve(base, node.attr(key).unwrap_or_default())
}

fn resolve(base: &Url, raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }
    base.join(raw).map_or_else(|_| String::new(), Into::into)
}

fn relative(raw: &str) -> String {
    let path = parse_url(raw).map_or_else(
        |_| raw.to_owned(),
        |url| url[url::Position::BeforePath..].to_owned(),
    );
    percent_encoding::percent_decode_str(&path)
        .decode_utf8_lossy()
        .into_owned()
}

fn make_pages(images: impl IntoIterator<Item = String>) -> Vec<Page> {
    images
        .into_iter()
        .enumerate()
        .map(|(index, url)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            image_url: Some(url),
            ..Page::default()
        })
        .collect()
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE}{}", manga.url)
}

fn chapter_url(chapter: &SChapter) -> String {
    format!("{BASE}{}/", chapter.url)
}

fn select(name: &str, options: &[&str]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options.iter().map(|value| (*value).to_owned()).collect(),
        default: 0,
    }
}

mod markdown;

const STATUSES: &[(&str, &str)] = &[
    ("مستمرة", "on-going"),
    ("مكتملة", "end"),
    ("ملغية", "canceled"),
    ("متوقفة حالياً", "on-hold"),
];

impl ArabsHentai {
    async fn genres(&self) -> Result<Vec<String>, SourceError> {
        let url = format!("{BASE}/%d8%aa%d8%b5%d9%86%d9%8a%d9%81%d8%a7%d8%aa/");
        let (doc, _) = self.document(&url).await?;
        Ok(elements(
            doc.root_element(),
            "#archive-content ul.genre-list li.item-genre .genre-data a",
        )
        .into_iter()
        .map(own_text)
        .collect())
    }

    async fn listing(&self, page: i32, order: &str) -> Result<MangasPage, SourceError> {
        let path = if page > 1 {
            format!("/manga/page/{page}/")
        } else {
            "/manga/".to_owned()
        };
        let (doc, base) = self
            .document(&format!("{BASE}{path}?orderby={order}"))
            .await?;
        Ok(parse_listing(
            doc.root_element(),
            &base,
            "#archive-content .wp-manga",
            ".data h3 a",
            "a .poster img",
            ".pagination a.arrow_pag i#nextpagination",
        ))
    }
}

fn own_text(node: ElementRef<'_>) -> String {
    node.children()
        .filter_map(|child| child.value().as_text())
        .flat_map(|text| text.split_whitespace())
        .collect::<Vec<_>>()
        .join(" ")
}

fn image(node: ElementRef<'_>, base: &Url) -> String {
    let raw = [
        "srcset",
        "data-cfsrc",
        "data-src",
        "data-lazy-src",
        "bv-data-src",
        "src",
    ]
    .into_iter()
    .find_map(|key| {
        node.attr(key).map(|value| {
            if key == "srcset" {
                value.split_whitespace().next().unwrap_or_default()
            } else {
                value
            }
        })
    })
    .unwrap_or_default();
    resolve(base, raw)
}

fn parse_listing(
    root: ElementRef<'_>,
    base: &Url,
    cards: &str,
    links: &str,
    images: &str,
    next: &str,
) -> MangasPage {
    let mangas = elements(root, cards)
        .into_iter()
        .filter_map(|card| {
            if first(card, ".tvshows").is_some() {
                return None;
            }
            let link = first(card, links)?;
            let title = first(card, ".details .title").unwrap_or(link);
            Some(SManga {
                url: relative(&absolute(link, "href", base)),
                title: Some(text(title)),
                thumbnail_url: first(card, images).map(|node| image(node, base)),
                ..SManga::default()
            })
        })
        .collect();
    MangasPage {
        mangas,
        has_next_page: first(root, next).is_some(),
    }
}

fn group<'a>(name: &str, names: impl Iterator<Item = &'a str>) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: names
            .map(|name| Filter::CheckBox {
                name: name.to_owned(),
                default: false,
            })
            .collect(),
    }
}

fn search_url(
    page: i32,
    query: &str,
    changes: &[FilterChange],
    genres: Option<&[String]>,
) -> Result<Url, SourceError> {
    let mut url = parse_url(&format!("{BASE}/page/{page}/"))?;
    let mut op = "";
    let mut genre_states = vec![false; genres.map_or(0, <[String]>::len)];
    let mut status_states = [false; STATUSES.len()];
    let op_position = i32::from(genres.is_some());
    for change in changes {
        match change.position {
            position if position == op_position => {
                op = match change.select_state {
                    Some(0) => "",
                    Some(1) => "1",
                    _ => {
                        return Err(error(format!(
                            "Expected select change at position {position}"
                        )));
                    }
                };
            }
            position if position == op_position + 1 => apply_group(change, &mut status_states)?,
            0 if genres.is_some() => apply_group(change, &mut genre_states)?,
            _ => {}
        }
    }
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("s", query);
        for (genre, checked) in genres.into_iter().flatten().zip(genre_states) {
            if checked {
                pairs.append_pair("genre[]", genre);
            }
        }
        pairs.append_pair("op", op);
        for ((_, status), checked) in STATUSES.iter().zip(status_states) {
            if checked {
                pairs.append_pair("status[]", status);
            }
        }
    }
    Ok(url)
}

fn apply_group(change: &FilterChange, states: &mut [bool]) -> Result<(), SourceError> {
    let inner = change.group_change.as_deref().ok_or_else(|| {
        error(format!(
            "Expected group change at position {}",
            change.position
        ))
    })?;
    let checked = inner
        .check_box_state
        .ok_or_else(|| error("Expected checkbox change"))?;
    let state = usize::try_from(inner.position)
        .ok()
        .and_then(|index| states.get_mut(index))
        .ok_or_else(|| error("Invalid checkbox position"))?;
    *state = checked;
    Ok(())
}

fn field<'a>(info: ElementRef<'a>, label: &str) -> Option<ElementRef<'a>> {
    elements(info, ".custom_fields b")
        .into_iter()
        .find(|node| own_text(*node).contains(label))?
        .next_siblings()
        .find_map(ElementRef::wrap)
        .filter(|node| node.value().name() == "span")
}

fn names(info: ElementRef<'_>, label: &str) -> Option<String> {
    let value = elements(field(info, label)?, "a")
        .into_iter()
        .map(text)
        .collect::<Vec<_>>()
        .join(", ");
    (!value.is_empty()).then_some(value)
}

fn description(info: ElementRef<'_>) -> Option<String> {
    let body = first(info, ".wp-content").map(|node| markdown::to_markdown(node, None));
    let aliases = field(info, "أسماء أُخرى").map_or_default(text);
    let mut seen = std::collections::HashSet::new();
    let titles = aliases
        .split(',')
        .map(str::trim)
        .filter(|title| !title.is_empty() && seen.insert(*title))
        .map(markdown::escape_markdown)
        .collect::<Vec<_>>();
    let aliases =
        (!titles.is_empty()).then(|| format!("**أسماء أُخرى:**\n- {}", titles.join("\n- ")));
    let value = body
        .into_iter()
        .chain(aliases)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    (!value.is_empty()).then_some(value)
}

fn parse_details(
    content: ElementRef<'_>,
    info: Option<ElementRef<'_>>,
    base: &Url,
    mut manga: SManga,
) -> SManga {
    if let Some(title) = first(content, ".sheader .data h1") {
        manga.title = Some(text(title));
    }
    manga.thumbnail_url = first(content, ".sheader .poster img").map(|node| image(node, base));
    if let Some(info) = info {
        manga.alt_titles = field(info, "أسماء أُخرى")
            .map(text)
            .map_or_else(Vec::new, |s| s.split(',').map(str::to_owned).collect());
        manga.description = description(info);
        manga.author = names(info, "الكاتب");
        manga.artist = names(info, "الرسام");
        let status = field(info, "حالة المانجا").map_or_default(text);
        manga.status = [("مستمر", 1), ("مكتمل", 2), ("متوقف", 6), ("ملغية", 5)]
            .into_iter()
            .find_map(|(name, value)| status.contains(name).then_some(value))
            .unwrap_or_default();
    }
    let mut seen = std::collections::HashSet::new();
    let genre = info
        .and_then(|info| field(info, "نوع العمل"))
        .into_iter()
        .flat_map(|node| elements(node, "a"))
        .chain(elements(content, ".data .sgeneros a"))
        .map(text)
        .filter(|genre| seen.insert(genre.clone()))
        .collect::<Vec<_>>()
        .join(", ");
    manga.genre = (!genre.is_empty()).then_some(genre);
    manga.genres = manga.effective_genres();
    manga.initialized = true;
    manga
}

fn date_upload(node: ElementRef<'_>) -> i64 {
    use chrono::{Local, NaiveDate, TimeZone};
    NaiveDate::parse_from_str(&text(node), "%Y-%m-%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|date| Local.from_local_datetime(&date).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

fn parse_chapters(
    root: ElementRef<'_>,
    base: &Url,
    scanlator: Option<&str>,
) -> Result<Vec<SChapter>, SourceError> {
    let mut seen = std::collections::HashSet::new();
    let mut chapters = Vec::new();
    for link in elements(
        root,
        "#chapter-list:not(.oneshot-reader) a[href*='/manga/'], .oneshot-reader .image-item a[href$='style=paged']",
    ) {
        let url = absolute(link, "href", base);
        let (url, name, date_upload) = if url.contains("style=paged") {
            (
                url.rsplit_once('?').map_or(url.as_str(), |(path, _)| path),
                "ونشوت".to_owned(),
                0,
            )
        } else {
            let name = first(link, ".chapternum")
                .map(text)
                .ok_or_else(|| error("missing chapter name"))?;
            (
                url.as_str(),
                name,
                first(link, ".chapterdate").map_or(0, date_upload),
            )
        };
        let url = relative(url);
        if seen.insert(url.clone()) {
            chapters.push(SChapter {
                url,
                name,
                date_upload,
                scanlators: scanlator.into_iter().map(str::to_owned).collect(),
                scanlator: scanlator.map(str::to_owned),
                ..SChapter::default()
            });
        }
    }
    Ok(chapters)
}

#[async_trait]
impl Source for ArabsHentai {
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(page, "new-manga").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(page, "new_chapter").await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        use std::sync::atomic::Ordering;
        let mut genres = self
            .visible_genres
            .lock()
            .map_err(|_error| error("genre cache unavailable"))?
            .clone();
        if self.filters_opened.swap(true, Ordering::Relaxed)
            && genres.is_none()
            && let Ok(fetched) = self.genres().await
        {
            *self
                .visible_genres
                .lock()
                .map_err(|_error| error("genre cache unavailable"))? = Some(fetched.clone());
            genres = Some(fetched);
        }
        let mut filters = Vec::new();
        if let Some(genres) = &genres {
            filters.push(group("التصنيفات", genres.iter().map(String::as_str)));
        }
        filters.push(select(
            "شرط التصنيفات",
            &[
                "يحتوي على إحدى التصنيفات المدرجة",
                "يحتوي على جميع التصنيفات المدرجة",
            ],
        ));
        filters.push(group("الحالة", STATUSES.iter().map(|(name, _)| *name)));
        if genres.is_none() {
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: "اضغط على 'إعادة تعيين' لتحميل الفلاتر".to_owned(),
            });
        }
        Ok(filters)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        use std::sync::atomic::Ordering;
        let mut genres = self
            .visible_genres
            .lock()
            .map_err(|_error| error("genre cache unavailable"))?
            .clone();
        if !filters.is_empty() && !self.filters_opened.load(Ordering::Relaxed) {
            genres = self.genres().await.ok();
        }
        let url = search_url(page, query, filters, genres.as_deref())?;
        let (doc, base) = self.document(url.as_str()).await?;
        Ok(parse_listing(
            doc.root_element(),
            &base,
            ".search-page .result-item article",
            ".details .title a",
            ".image .thumbnail a img",
            ".pagination span.current + a",
        ))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = parse_url(&manga_url(&manga))?;
        let (doc, base) = self.document(url.as_str()).await?;
        let root = doc.root_element();
        let content = first(root, ".content").ok_or_else(|| error("تعذر قراءة تفاصيل المانجا"))?;
        let info = first(content, "#manga-info");
        let scanlator = info.and_then(|info| names(info, "اسم المترجم"));
        Ok(MangaUpdate {
            manga: parse_details(content, info, &base, manga),
            chapters: parse_chapters(root, &base, scanlator.as_deref())?,
            related: None,
        })
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = parse_url(&chapter_url(chapter))?;
        let (doc, base) = self.document(url.as_str()).await?;
        Ok(make_pages(
            elements(
                doc.root_element(),
                ".chapter_image img.wp-manga-chapter-img",
            )
            .into_iter()
            .map(|img| absolute(img, "src", &base)),
        ))
    }

    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(manga_url),
            chapters
                .iter()
                .map(|chapter| Some(chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| error("missing image URL"))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let result = self.download(&self.image_url(page).await?).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(result)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.download(url).await
    }
}
