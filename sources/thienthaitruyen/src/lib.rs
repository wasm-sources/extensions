#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, FixedOffset, Months, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{Element, ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const DEFAULT_BASE_URL: &str = "https://thienthaitruyen17.com";
const SOURCE_ID: i64 = 4_424_472_966_200_672_277;
const NAME: &str = "ThienThaiTruyen";
const OVERRIDE_BASE_URL_PREF: &str = "overrideBaseUrl";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const STATUS_POSITION: i32 = 0;
const SORT_POSITION: i32 = 1;

const STATUSES: &[(&str, &str); 4] = &[
    ("All", "all"),
    ("Hoàn thành", "completed"),
    ("Đang ra", "ongoing"),
    ("Đang chờ xử lý", "pending"),
];

const SORTS: &[(&str, &str); 5] = &[
    ("Cập nhật gần đây", "latest"),
    ("Xếp hạng", "rating"),
    ("Số lượng đánh dấu", "bookmark"),
    ("Tên (A-Z)", "name_asc"),
    ("Tên (Z-A)", "name_desc"),
];

const POPULAR_SORT: usize = 1;

const ENCODE_SET: &[char] = &[' ', '"', '\'', '<', '>', '#', '&', '='];

fn parse_count(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let raw = text.get(start..)?;
    let end = raw
        .find(|c: char| !c.is_ascii_digit() && c != '.' && c != ',')
        .unwrap_or(raw.len());
    let number = raw.get(..end)?;
    let suffix = raw
        .get(end..)?
        .trim_start()
        .split(|c: char| !c.is_alphanumeric())
        .next()?;
    let multiplier = match suffix.to_ascii_uppercase().as_str() {
        "K" => 1e3,
        "M" => 1e6,
        "B" => 1e9,
        _ => return number.replace([',', '.'], "").parse().ok(),
    };
    let value = (number.replace(',', ".").parse::<f64>().ok()? * multiplier).round();
    value.to_string().parse().ok()
}
static SCORE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"([0-9]+(?:[.,][0-9]+)?)\s*/\s*10").ok());
static NUMBER: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[0-9]+").ok());
static DATE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^([0-9]{4})-([0-9]{2})-([0-9]{2})$").ok());

struct Settings {
    custom_base_url: Mutex<String>,
}

impl Settings {
    fn new() -> Self {
        Self {
            custom_base_url: Mutex::new(DEFAULT_BASE_URL.to_owned()),
        }
    }

    fn base_url(&self) -> String {
        self.custom_base_url
            .lock()
            .map_or_else(|_| DEFAULT_BASE_URL.to_owned(), |url| url.clone())
    }

    fn set(&self, position: usize, value: PrefValue) {
        let (0, PrefValue::Text(text)) = (position, value) else {
            return;
        };
        let next = if text.trim().is_empty() {
            Some(DEFAULT_BASE_URL.to_owned())
        } else {
            http_url(&text).map(|url| origin(&url))
        };
        if let Some(url) = next
            && let Ok(mut guard) = self.custom_base_url.lock()
        {
            *guard = url;
        }
    }

    fn preferences(&self) -> Vec<Preference> {
        let current = self.base_url();
        vec![Preference::EditTextPreference {
            key: Some(OVERRIDE_BASE_URL_PREF.to_owned()),
            title: Some("Tên miền tự chọn".to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(DEFAULT_BASE_URL.to_owned()),
            dialog_title: Some("Tên miền tự chọn".to_owned()),
            dialog_message: Some("Bỏ trống để sử dụng giá trị mặc định".to_owned()),
            text: None,
        }]
    }
}

fn http_url(value: &str) -> Option<Url> {
    let url = Url::parse(value.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn origin(url: &Url) -> String {
    let mut out = format!("{}://{}", url.scheme(), url.host_str().unwrap_or_default());
    if let Some(port) = url.port() {
        out.push(':');
        out.push_str(&port.to_string());
    }
    out
}

pub struct ThienThaiTruyen {
    genres: Mutex<Vec<(String, String)>>,
    info: SourceInfo,
    settings: Settings,
    net: Net,
    now: Clock,
}

impl ThienThaiTruyen {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(DEFAULT_BASE_URL.to_owned()),
                home_url: Some(DEFAULT_BASE_URL.to_owned()),
            },
            genres: Mutex::default(),
            settings: Settings::new(),
            net,
            now,
        }
    }

    fn base_url(&self) -> String {
        self.settings.base_url()
    }

    fn cached_genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        self.genres
            .lock()
            .map(|v| v.clone())
            .map_err(|error| SourceError::Other(format!("Genre cache unavailable: {error}")))
    }
    async fn load_genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        let (doc, _) = self
            .get_document(format!("{}/tim-kiem-nang-cao", self.base_url()))
            .await?;
        let mut seen = HashSet::new();
        let values: Vec<_> = doc
            .select(&selector("#genres-filter input[name='genres[]'][value]")?)
            .filter_map(|el| {
                let name = jsoup_text(el.parent().and_then(ElementRef::wrap)?);
                let value = el.attr("value")?;
                (!name.is_empty() && seen.insert(value)).then(|| (name, value.to_owned()))
            })
            .collect();
        self.genres
            .lock()
            .map_err(|error| SourceError::Other(format!("Genre cache unavailable: {error}")))?
            .clone_from(&values);
        Ok(values)
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.base_url(), chapter.url)
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
    }

    async fn get_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_document(url).await?;
        let links = list_links(&document)?;
        let mut mangas = Vec::new();
        for link in links {
            let title = link
                .select(&selector("span.line-clamp-2")?)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
            mangas.push(SManga {
                url: strip_domain(&self.base_url(), &abs_url(&base, link, "href")),
                title: Some(title),
                thumbnail_url: link
                    .select(&selector("img[src]")?)
                    .next()
                    .map(|image| abs_url(&base, image, "src")),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: document
                .select(&selector("a[href*='page=']")?)
                .any(|link| jsoup_text(link).contains("Sau")),
        })
    }

    fn info_value(document: &Html, label: &str) -> Result<Option<String>, SourceError> {
        let candidates = selector("p, h3")?;
        let links = selector("a")?;
        for element in document.select(&candidates) {
            if jsoup_text(element) != label {
                continue;
            }
            let inside_link = element
                .ancestors()
                .filter_map(ElementRef::wrap)
                .any(|ancestor| ancestor.value().name() == "a");
            if inside_link || element.select(&links).next().is_some() {
                continue;
            }
            return Ok(element.next_sibling_element().map(jsoup_text));
        }
        Ok(None)
    }

    fn parse_details(manga: &mut SManga, document: &Html, base: &Url) -> Result<(), SourceError> {
        let title = document
            .select(&selector("h1")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing h1".to_owned()))?;
        manga.title = Some(jsoup_text(title));
        manga.author = Self::info_value(document, "Tác giả")?;
        let mut seen = HashSet::new();
        let genres: Vec<String> = genre_labels(document)?
            .into_iter()
            .filter(|label| seen.insert(label.clone()))
            .collect();
        manga.genre = (!genres.is_empty()).then(|| genres.join(", "));
        manga.original_language = Self::info_value(document, "Loại")?
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .or_else(|| {
                genres
                    .iter()
                    .find_map(|s| ext_common::metadata::comic_type_language(s))
            })
            .map(str::to_owned);
        manga.genres = genres;
        manga.content_rating = Some(ext_common::api::ContentRating::Adults);
        manga.rating = document
            .select(&selector("p.text-sm.text-white")?)
            .map(jsoup_text)
            .filter_map(|v| {
                SCORE
                    .as_ref()?
                    .captures(&v)?
                    .get(1)?
                    .as_str()
                    .replace(',', ".")
                    .parse::<f64>()
                    .ok()
            })
            .find(|v| *v > 0.0 && *v <= 10.0)
            .and_then(|v| ext_common::metadata::rating_from_scale(v, 10.0, None));
        manga.stats.views = Self::info_value(document, "Lượt xem")?
            .as_deref()
            .and_then(parse_count);
        manga.stats.followers = document
            .select(&selector("p")?)
            .map(jsoup_text)
            .find(|s| s.starts_with("Theo dõi bởi"))
            .as_deref()
            .and_then(parse_count);
        manga.extra_info.clear();
        for label in ["Nhóm dịch", "Ngày cập nhật"] {
            if let Some(value) = Self::info_value(document, label)?.filter(|v| !v.trim().is_empty())
            {
                manga.extra_info.push(ext_common::api::ExtraInfo {
                    label: label.into(),
                    value,
                });
            }
        }
        manga.status = match Self::info_value(document, "Trạng thái")?.as_deref() {
            None => 0,
            Some(text) => {
                let text = text.to_lowercase();
                if text.contains("đang ra") {
                    1
                } else if text.contains("hoàn thành") {
                    2
                } else {
                    0
                }
            }
        };
        manga.description = document
            .select(&selector(
                "p.comic-content.desk, p.comic-content.mobile, p.comic-content",
            )?)
            .next()
            .map(jsoup_text);
        manga.thumbnail_url = document
            .select(&selector("img[alt=poster]")?)
            .next()
            .map(|image| abs_url(base, image, "src"));
        manga.initialized = true;
        Ok(())
    }

    fn parse_chapters(&self, document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
        let scanlators: Vec<_> = Self::info_value(document, "Nhóm dịch")?
            .iter()
            .flat_map(|s| s.split(','))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let rows = selector("div.chapter-items > a.flex.justify-between.items-center.w-full")?;
        let now_ms = (self.now)();
        let mut chapters = Vec::new();
        for row in document.select(&rows) {
            let url = abs_url(base, row, "href");
            if url.is_empty() {
                continue;
            }
            let name = row
                .select(&selector("p.text-sm.text-white.font-medium")?)
                .next()
                .map(jsoup_text)
                .filter(|name| !name.is_empty())
                .or_else(|| {
                    let text = jsoup_text(row);
                    (!text.is_empty()).then_some(text)
                });
            let Some(name) = name else {
                continue;
            };
            let date = row
                .select(&selector("p.text-xs span")?)
                .next()
                .map(jsoup_text);
            chapters.push(SChapter {
                url: strip_domain(&self.base_url(), &url),
                name,
                scanlators: scanlators.clone(),
                date_upload: parse_chapter_date(date.as_deref(), now_ms),
                ..SChapter::default()
            });
        }
        Ok(chapters)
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

fn list_links(document: &Html) -> Result<Vec<ElementRef<'_>>, SourceError> {
    let cards = selector("a[href*='/truyen-tranh/']")?;
    let titles = selector("span.line-clamp-2")?;
    let images = selector("img[src]")?;
    if let Some(form) = document.select(&selector("form#filters-container")?).next()
        && let Some(next) = form
            .parent()
            .and_then(ElementRef::wrap)
            .and_then(|parent| parent.next_sibling_element())
    {
        let links: Vec<ElementRef<'_>> = next
            .select(&cards)
            .filter(|link| link.select(&titles).next().is_some())
            .collect();
        if !links.is_empty() {
            return Ok(links);
        }
    }
    Ok(document
        .select(&cards)
        .filter(|link| {
            link.select(&titles).next().is_some() && link.select(&images).next().is_some()
        })
        .collect())
}

fn genre_labels(document: &Html) -> Result<Vec<String>, SourceError> {
    let headings = selector("h3")?;
    let links = selector("a[href*='/the-loai/']")?;
    let mut labels = Vec::new();
    for heading in document.select(&headings) {
        if !own_text(heading).contains("Thể loại") {
            continue;
        }
        let Some(sibling) = heading.next_sibling_element() else {
            continue;
        };
        if sibling.value().name() != "div" {
            continue;
        }
        labels.extend(sibling.select(&links).map(jsoup_text));
    }
    Ok(labels)
}

#[async_trait]
impl Source for ThienThaiTruyen {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let genres = self.cached_genres()?;
        let mut filters = Vec::new();
        if !genres.is_empty() {
            filters.push(Filter::Group {
                name: "Thể loại".into(),
                filters: genres
                    .iter()
                    .map(|(name, _)| Filter::CheckBox {
                        name: name.clone(),
                        default: false,
                    })
                    .collect(),
            });
        }
        filters.push(select_filter("Trạng thái", STATUSES));
        filters.push(select_filter("Sắp xếp theo", SORTS));
        if genres.is_empty() {
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: FILTER_HINT.into(),
            });
            self.load_genres().await?;
        }
        Ok(filters)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.settings.preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.settings.set(position, value);
        self.genres
            .lock()
            .map_err(|error| SourceError::Other(format!("Genre cache unavailable: {error}")))?
            .clear();
        Ok(self.settings.preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_list(search_url(
            &self.base_url(),
            "",
            STATUSES[0].1,
            SORTS
                .get(POPULAR_SORT)
                .ok_or_else(|| SourceError::Other("invalid SORTS index".to_owned()))?
                .1,
            page,
        ))
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_list(search_url(
            &self.base_url(),
            "",
            STATUSES[0].1,
            SORTS[0].1,
            page,
        ))
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut genres = self.cached_genres()?;
        if genres.is_empty() && filters.iter().any(|c| c.position == 0) {
            genres = self.load_genres().await?;
        }
        let offset = i32::from(!genres.is_empty());
        let mut selected = vec![false; genres.len()];
        if !genres.is_empty() {
            for change in filters.iter().filter(|c| c.position == 0) {
                let item = change.group_change.as_ref().ok_or_else(|| {
                    SourceError::Other("Expected group change at position 0".into())
                })?;
                if let Ok(i) = usize::try_from(item.position)
                    && let Some(slot) = selected.get_mut(i)
                {
                    *slot = item.check_box_state.unwrap_or(false);
                }
            }
        }
        let status = selected_value(filters, STATUS_POSITION + offset, STATUSES);
        let sort = selected_value(filters, SORT_POSITION + offset, SORTS);
        let url = search_url(
            &self.base_url(),
            query,
            if status.is_empty() { "all" } else { &status },
            if sort.is_empty() { "latest" } else { &sort },
            page,
        );
        let url = if query.trim().is_empty() && selected.contains(&true) {
            let params = genres
                .iter()
                .zip(selected)
                .filter(|(_, checked)| *checked)
                .map(|((_, value), _)| format!("genres={}", encode_query(value)))
                .collect::<Vec<_>>()
                .join("&");
            url.replacen('?', &format!("?{params}&"), 1)
        } else {
            url
        };
        match self.get_list(url).await {
            Err(_) if !query.trim().is_empty() => {
                self.get_list(format!(
                    "{}/tim-kiem-nang-cao?name={}&status=all&sort=latest&page={page}",
                    self.base_url(),
                    encode_query(query)
                ))
                .await
            }
            result => result,
        }
    }
    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_document(self.manga_url(&manga)).await?;
        Self::parse_details(&mut manga, &document, &base)?;
        let chapters = self.parse_chapters(&document, &base)?;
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
        Ok((
            manga.map(|manga| self.manga_url(manga)),
            chapters
                .iter()
                .map(|chapter| Some(self.chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self.get_document(self.chapter_url(chapter)).await?;
        let images = selector("div.w-full.mx-auto.center img:not([title=banner])")?;
        let fallback = selector("div.center img:not([title=banner])")?;
        let mut elements: Vec<_> = document.select(&images).collect();
        if elements.is_empty() {
            elements = document.select(&fallback).collect();
        }
        Ok(elements
            .into_iter()
            .filter_map(|image| {
                let url = abs_url(&base, image, "src");
                (!url.is_empty() && !url.contains("/banner/")).then_some(url)
            })
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))?;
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

fn select_filter(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn doc_base_url(document: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(base_sel) = Selector::parse("base[href]")
        && let Some(base) = document.select(&base_sel).next()
        && let Some(href) = base.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => resolve_url(base, value),
        _ => String::new(),
    }
}

fn resolve_url(base: &Url, value: &str) -> String {
    if value.starts_with("http://") || value.starts_with("https://") {
        return value.to_owned();
    }
    if let Some(rest) = value.strip_prefix("//") {
        return format!("{}://{rest}", base.scheme());
    }
    let origin = format!(
        "{}://{}",
        base.scheme(),
        base.host_str().unwrap_or_default()
    );
    if value.starts_with('/') {
        return format!("{origin}{value}");
    }
    let path = base.path();
    let directory = path
        .rsplit_once('/')
        .map_or_else(|| "/".to_owned(), |(head, _)| format!("{head}/"));
    format!("{origin}{directory}{value}")
}

fn strip_domain(base_url: &str, url: &str) -> String {
    Url::parse(url).map_or_else(
        |_| url.strip_prefix(base_url).unwrap_or(url).to_owned(),
        |u| u.path().to_owned(),
    )
}

fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let ch = char::from(byte);
        if (0x20..0x7f).contains(&byte) && !ENCODE_SET.contains(&ch) {
            out.push(ch);
        } else {
            out.push('%');
            let _formatted = std::fmt::Write::write_fmt(&mut out, format_args!("{byte:02X}"));
        }
    }
    out
}

fn search_url(base_url: &str, query: &str, status: &str, sort: &str, page: i32) -> String {
    let mut pairs: Vec<(String, String)> = Vec::new();
    if query.trim().is_empty() {
        pairs.push(("status".to_owned(), status.to_owned()));
        pairs.push(("sort".to_owned(), sort.to_owned()));
    } else {
        pairs.push(("name".to_owned(), query.to_owned()));
    }
    pairs.push(("page".to_owned(), page.to_string()));
    let query: Vec<String> = pairs
        .iter()
        .map(|(key, value)| format!("{}={}", encode_query(key), encode_query(value)))
        .collect();
    format!("{base_url}/tim-kiem-nang-cao?{}", query.join("&"))
}

fn selected_value(filters: &[FilterChange], position: i32, options: &[(&str, &str)]) -> String {
    let index = filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    options
        .get(index)
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

fn parse_chapter_date(text: Option<&str>, now_ms: i64) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    if text.trim().is_empty() {
        return 0;
    }
    let relative = parse_relative_date(text, now_ms);
    if relative != 0 {
        return relative;
    }
    parse_iso_date(text)
}

fn parse_relative_date(text: &str, now_ms: i64) -> i64 {
    let Some(amount) = NUMBER
        .as_ref()
        .and_then(|regex| regex.find(text))
        .and_then(|found| found.as_str().parse::<u32>().ok())
    else {
        return 0;
    };
    let Some(now) = DateTime::from_timestamp_millis(now_ms) else {
        return 0;
    };
    let shifted = if text.contains("giây") {
        now.checked_sub_signed(chrono::TimeDelta::seconds(i64::from(amount)))
    } else if text.contains("phút") {
        now.checked_sub_signed(chrono::TimeDelta::minutes(i64::from(amount)))
    } else if text.contains("giờ") {
        now.checked_sub_signed(chrono::TimeDelta::hours(i64::from(amount)))
    } else if text.contains("ngày") {
        now.checked_sub_signed(chrono::TimeDelta::days(i64::from(amount)))
    } else if text.contains("tuần") {
        now.checked_sub_signed(chrono::TimeDelta::weeks(i64::from(amount)))
    } else if text.contains("tháng") {
        now.checked_sub_months(Months::new(amount))
    } else if text.contains("năm") {
        now.checked_sub_months(Months::new(amount.saturating_mul(12)))
    } else {
        return 0;
    };
    shifted.map_or(0, |date| date.timestamp_millis())
}

fn parse_iso_date(text: &str) -> i64 {
    let Some(regex) = DATE.as_ref() else {
        return 0;
    };
    let Some(captures) = regex.captures(text.trim()) else {
        return 0;
    };
    let year = captures.get(1).and_then(|g| g.as_str().parse::<i32>().ok());
    let month = captures.get(2).and_then(|g| g.as_str().parse::<u32>().ok());
    let day = captures.get(3).and_then(|g| g.as_str().parse::<u32>().ok());
    let (Some(year), Some(month), Some(day)) = (year, month, day) else {
        return 0;
    };
    let Some(date) = NaiveDate::from_ymd_opt(year, month, day) else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(7 * 3_600) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|midnight| offset.from_local_datetime(&midnight).single())
        .map_or(0, |instant| instant.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_urls_put_the_page_last() {
        assert_eq!(
            search_url(DEFAULT_BASE_URL, "", "all", "rating", 1),
            "https://thienthaitruyen17.com/tim-kiem-nang-cao?status=all&sort=rating&page=1"
        );
        assert_eq!(
            search_url(DEFAULT_BASE_URL, "love", "all", "latest", 2),
            "https://thienthaitruyen17.com/tim-kiem-nang-cao?name=love&page=2"
        );
    }

    #[test]
    fn relative_dates_use_the_first_number() {
        assert_eq!(
            parse_relative_date("1 năm trước", 1_796_584_495_219),
            DateTime::from_timestamp_millis(1_796_584_495_219)
                .unwrap()
                .checked_sub_months(Months::new(12))
                .unwrap()
                .timestamp_millis()
        );
        assert_eq!(
            parse_relative_date("2 tuần trước", 1_765_048_462_079),
            1_763_838_862_079
        );
        assert_eq!(parse_relative_date("hôm qua", 1_765_048_462_079), 0);
    }

    #[test]
    fn iso_dates_are_the_start_of_the_vietnam_day() {
        assert_eq!(parse_iso_date("2024-02-01"), 1_706_720_400_000);
        assert_eq!(parse_iso_date("2024-02-01 10:00"), 0);
    }

    #[test]
    fn chapter_dates_prefer_relative_text() {
        assert_eq!(
            parse_chapter_date(Some("1 năm trước"), 1_796_584_495_219),
            parse_relative_date("1 năm trước", 1_796_584_495_219)
        );
        assert_eq!(parse_chapter_date(Some(""), 1), 0);
        assert_eq!(parse_chapter_date(None, 1), 0);
    }

    #[test]
    fn custom_urls_are_sanitized_to_their_origin() {
        let settings = Settings::new();
        settings.set(0, PrefValue::Text("https://m.example:8443/a".to_owned()));
        assert_eq!(settings.base_url(), "https://m.example:8443");
        settings.set(0, PrefValue::Text("  ".to_owned()));
        assert_eq!(settings.base_url(), DEFAULT_BASE_URL);
    }
}
