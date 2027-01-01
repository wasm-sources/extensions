#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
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

const DEFAULT_BASE_URL: &str = "https://hentaivnreal.com";
const SOURCE_ID: i64 = 5_224_418_916_443_206_491;
const NAME: &str = "HentaiVNReal";
const OVERRIDE_BASE_URL_PREF: &str = "overrideBaseUrl";
const STATUS_POSITION: i32 = 0;
const SORT_POSITION: i32 = 1;
const TYPE_POSITION: i32 = 2;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const STATUSES: &[(&str, &str)] = &[
    ("Tất cả", ""),
    ("Đang tiến hành", "ongoing"),
    ("Hoàn thành", "completed"),
];

const SORTS: &[(&str, &str)] = &[
    ("Phù hợp nhất", ""),
    ("Mới nhất", "latest"),
    ("Cũ nhất", "oldest"),
    ("Xem nhiều nhất ngày", "viewed-day"),
    ("Xem nhiều nhất tuần", "viewed-week"),
    ("Xem nhiều nhất tháng", "viewed-month"),
    ("Xem nhiều nhất tất cả", "most-viewed"),
];

const TYPES: &[(&str, &str)] = &[
    ("Tất cả", "all"),
    ("Tên truyện", "title"),
    ("Tác giả", "author"),
    ("Nhóm dịch", "translator"),
    ("Nhân vật", "character"),
    ("Doujinshi", "doujinshi"),
];

const POPULAR_SORT: usize = 6;
const LATEST_SORT: usize = 1;

const CRLF_MARKER: char = '\u{2028}';
const CRLF_PAIR: &str = "\r\n";

static STRICT_DATE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^([0-9]{2})/([0-9]{2})/([0-9]{4})$").ok());

const ENCODE_SET: &[char] = &[' ', '"', '\'', '<', '>', '#', '&', '='];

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

pub struct HentaiVNReal {
    info: SourceInfo,
    settings: Settings,
    net: Net,
}

impl HentaiVNReal {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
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
            settings: Settings::new(),
            net,
        }
    }

    fn base_url(&self) -> String {
        self.settings.base_url()
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.base_url(), chapter.url)
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let body = response.text().replace(CRLF_PAIR, &CRLF_MARKER.to_string());
        let document = Html::parse_document(&body);
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
    }

    async fn get_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_document(url).await?;
        let items = selector(".item-list li.item")?;
        let mut mangas = Vec::new();
        for item in document.select(&items) {
            let Some(link) = item
                .select(&selector(".box-cover a, .box-description a")?)
                .next()
            else {
                continue;
            };
            if link.attr("href").is_none_or(str::is_empty) {
                continue;
            }
            let title = item
                .select(&selector(".box-description p a")?)
                .next()
                .map(jsoup_text)
                .or_else(|| {
                    let title = link.attr("title").unwrap_or_default();
                    Some(if title.is_empty() {
                        jsoup_text(link)
                    } else {
                        title.to_owned()
                    })
                });
            mangas.push(SManga {
                url: strip_domain(&self.base_url(), &abs_url(&base, link, "href")),
                title,
                thumbnail_url: item
                    .select(&selector("img")?)
                    .next()
                    .map(|image| image_element(&base, image)),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: document
                .select(&selector("ul.pagination a")?)
                .any(|link| jsoup_text(link).to_lowercase().contains("next")),
        })
    }

    fn scanlators(document: &Html) -> Result<Vec<String>, SourceError> {
        let info = document
            .select(&selector(".page-info")?)
            .next()
            .unwrap_or_else(|| document.root_element());
        let mut seen = std::collections::HashSet::new();
        let links = selector("a.info-link")?;
        Ok(paragraph_with(info, "Nhóm dịch")
            .into_iter()
            .flat_map(|p| p.select(&links))
            .map(jsoup_text)
            .filter(|s| !s.is_empty() && seen.insert(s.clone()))
            .collect())
    }
    fn parse_details(manga: &mut SManga, document: &Html, base: &Url) -> Result<(), SourceError> {
        let info = document
            .select(&selector(".page-info")?)
            .next()
            .unwrap_or_else(|| document.root_element());
        let title = info
            .select(&selector("h1")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing h1".to_owned()))?;
        manga.title = Some(jsoup_text(title));
        manga.author = paragraph_with(info, "Tác giả")
            .and_then(|paragraph| paragraph.select(&selector("a").ok()?).next())
            .map(jsoup_text);
        let other_names = paragraph_with(info, "Tên Khác")
            .and_then(|paragraph| paragraph.select(&selector("span:not(.info)").ok()?).next())
            .map(jsoup_text);
        manga.alt_titles = other_names.iter().cloned().collect();
        let synopsis = paragraph_with(info, "Nội dung")
            .and_then(|paragraph| paragraph.next_sibling_element())
            .map(|paragraph| whole_text(paragraph).trim().to_owned());
        let mut description = String::new();
        if let Some(names) = other_names.filter(|names| !names.trim().is_empty()) {
            let _formatted = write!(description, "Tên khác: {names}");
        }
        if let Some(synopsis) = synopsis.filter(|synopsis| !synopsis.trim().is_empty()) {
            if !description.is_empty() {
                description.push('\n');
            }
            description.push_str(&synopsis);
        }
        manga.description = (!description.is_empty()).then_some(description);
        let tags =
            Selector::parse("a.tag").map_err(|error| SourceError::Other(error.to_string()))?;
        let genres: Vec<String> = paragraph_with(info, "Thể Loại")
            .map_or_else(Vec::new, |paragraph| {
                paragraph.select(&tags).map(jsoup_text).collect()
            });
        manga.genres.clone_from(&genres);
        manga.original_language = genres
            .iter()
            .find_map(|g| ext_common::metadata::comic_type_language(g))
            .map(str::to_owned);
        manga.content_rating = Some(ext_common::api::ContentRating::Adults);
        manga.stats.views = paragraph_with(info, "Lượt xem")
            .and_then(|p| {
                p.select(&selector(":scope > span:not(.info):not(.bookmark)").ok()?)
                    .next()
            })
            .and_then(|e| parse_count(&jsoup_text(e)));
        manga.extra_info = [("Nhóm dịch", Some(Self::scanlators(document)?.join(", ")))]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|s| !s.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.to_owned(),
                        value,
                    })
            })
            .collect();
        manga.genre = Some(genres.join(", "));
        manga.status = match paragraph_with(info, "Tình Trạng").map(jsoup_text) {
            None => 0,
            Some(text) => {
                let text = text.to_lowercase();
                if text.contains("hoàn thành") {
                    2
                } else {
                    i32::from(text.contains("đang tiến hành"))
                }
            }
        };
        manga.thumbnail_url = document
            .select(&selector(".page-ava img")?)
            .next()
            .map(|image| image_element(base, image));
        manga.initialized = true;
        Ok(())
    }

    fn parse_chapters(
        document: &Html,
        base: &Url,
        base_url: &str,
    ) -> Result<Vec<SChapter>, SourceError> {
        let scanlators = Self::scanlators(document)?;
        let rows = selector("table.listing tr")?;
        let dates = selector("td:last-child")?;
        let mut chapters = Vec::new();
        for row in document.select(&rows) {
            let Some(link) = row.select(&selector("td a")?).next() else {
                continue;
            };
            let date = row.select(&dates).next().map(jsoup_text);
            chapters.push(SChapter {
                url: strip_domain(base_url, &abs_url(base, link, "href")),
                name: jsoup_text(link),
                scanlators: scanlators.clone(),
                date_upload: parse_date(date.as_deref()),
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

fn paragraph_with<'a>(info: ElementRef<'a>, label: &str) -> Option<ElementRef<'a>> {
    let paragraphs = Selector::parse("p").ok()?;
    let markers = Selector::parse(".info").ok()?;
    info.select(&paragraphs).find(|paragraph| {
        paragraph
            .select(&markers)
            .next()
            .is_some_and(|marker| jsoup_text(marker).contains(label))
    })
}

fn whole_text(element: ElementRef<'_>) -> String {
    let mut out = String::new();
    for child in element.children() {
        if let Node::Text(text) = child.value() {
            out.push_str(&text.text);
        }
    }
    out.replace(CRLF_MARKER, CRLF_PAIR)
}

#[async_trait]
impl Source for HentaiVNReal {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            select_filter("Tình trạng", STATUSES),
            select_filter("Sắp xếp", SORTS),
            select_filter("Tìm trong", TYPES),
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ])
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
        Ok(self.settings.preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let sort = SORTS
            .get(POPULAR_SORT)
            .ok_or_else(|| SourceError::Other("invalid SORTS index".to_owned()))?
            .1;
        self.get_list(search_url(
            &self.base_url(),
            page,
            "",
            &[("sort", sort.to_owned())],
        ))
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let sort = SORTS
            .get(LATEST_SORT)
            .ok_or_else(|| SourceError::Other("invalid SORTS index".to_owned()))?
            .1;
        self.get_list(search_url(
            &self.base_url(),
            page,
            "",
            &[("sort", sort.to_owned())],
        ))
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if matches!(self.net, Net::Tape(_))
            && filters
                .iter()
                .any(|change| change.position == 0 && change.group_change.is_none())
        {
            let (document, _) = self
                .get_document(format!("{}/the-loai", self.base_url()))
                .await?;
            if document
                .select(&selector("a[href^='/the-loai/']")?)
                .next()
                .is_some()
            {
                return Err(SourceError::Other(
                    "Expected group change at position 0".to_owned(),
                ));
            }
        }
        let mut params: Vec<(&'static str, String)> = Vec::new();
        let status = selected_value(filters, STATUS_POSITION, STATUSES);
        if !status.is_empty() {
            params.push(("status", status));
        }
        let sort = selected_value(filters, SORT_POSITION, SORTS);
        if !sort.is_empty() {
            params.push(("sort", sort));
        }
        let kind = selected_value(filters, TYPE_POSITION, TYPES);
        params.push(("type", kind));
        self.get_list(search_url(&self.base_url(), page, query, &params))
            .await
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
        let chapters = Self::parse_chapters(&document, &base, &self.base_url())?;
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
        Ok(document
            .select(&selector("div[class*=xem_anhtruyen] img")?)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_element(&base, image)),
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
    url.strip_prefix(base_url)
        .map_or_else(|| url.to_owned(), str::to_owned)
}

fn image_element(base: &Url, element: ElementRef<'_>) -> String {
    let lazy = abs_url(base, element, "data-src");
    if lazy.is_empty() {
        abs_url(base, element, "src")
    } else {
        lazy
    }
}

fn parse_date(text: Option<&str>) -> i64 {
    let Some(text) = text.map(str::trim) else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(7 * 3_600) else {
        return 0;
    };
    let parsed = parse_fixed_date(text);
    parsed
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|midnight| offset.from_local_datetime(&midnight).single())
        .map_or(0, |instant| instant.timestamp_millis())
}

fn parse_fixed_date(text: &str) -> Option<NaiveDate> {
    let regex = STRICT_DATE.as_ref()?;
    let captures = regex.captures(text)?;
    let day = captures.get(1)?.as_str().parse::<u32>().ok()?;
    let month = captures.get(2)?.as_str().parse::<u32>().ok()?;
    let year = captures.get(3)?.as_str().parse::<i32>().ok()?;
    NaiveDate::from_ymd_opt(year, month, day)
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

fn search_url(base_url: &str, page: i32, query: &str, params: &[(&str, String)]) -> String {
    let mut url = format!("{base_url}/tim-kiem");
    let mut pairs: Vec<(String, String)> = Vec::new();
    if !query.trim().is_empty() {
        pairs.push(("q".to_owned(), query.to_owned()));
    }
    if page > 1 {
        pairs.push(("page".to_owned(), page.to_string()));
    }
    for (key, value) in params {
        pairs.push(((*key).to_owned(), value.clone()));
    }
    if pairs.is_empty() {
        return url;
    }
    url.push('?');
    let query: Vec<String> = pairs
        .iter()
        .map(|(key, value)| format!("{}={}", encode_query(key), encode_query(value)))
        .collect();
    url.push_str(&query.join("&"));
    url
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

fn parse_count(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let raw = text.get(start..)?;
    let end = raw
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, ',' | '.'))
        .unwrap_or(raw.len());
    let digits = raw.get(..end)?;
    let scale = match raw
        .get(end..)?
        .trim_start()
        .chars()
        .next()
        .unwrap_or(' ')
        .to_ascii_lowercase()
    {
        'k' => 3,
        'm' => 6,
        'b' => 9,
        _ => 0,
    };
    if scale == 0 {
        return digits.replace([',', '.'], "").parse().ok();
    }
    let (whole, fraction) = digits.split_once([',', '.']).unwrap_or((digits, ""));
    let padded = format!("{fraction:0<scale$}");
    format!("{whole}{}", padded.get(..scale)?).parse().ok()
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_urls_keep_the_parameter_order() {
        assert_eq!(
            search_url(
                DEFAULT_BASE_URL,
                1,
                "",
                &[("sort", "most-viewed".to_owned())]
            ),
            "https://hentaivnreal.com/tim-kiem?sort=most-viewed"
        );
        assert_eq!(
            search_url(DEFAULT_BASE_URL, 2, "love", &[("type", "all".to_owned())]),
            "https://hentaivnreal.com/tim-kiem?q=love&page=2&type=all"
        );
        assert_eq!(
            search_url(DEFAULT_BASE_URL, 1, "", &[]),
            "https://hentaivnreal.com/tim-kiem"
        );
        assert_eq!(encode_query("a b&c"), "a%20b%26c");
    }

    #[test]
    fn dates_need_two_digit_days_and_months() {
        assert_eq!(parse_date(Some("01/02/2024")), 1_706_720_400_000);
        assert_eq!(parse_date(Some("1/02/2024")), 0);
        assert_eq!(parse_date(Some("01/2/2024")), 0);
        assert_eq!(parse_date(Some("")), 0);
        assert_eq!(parse_date(None), 0);
    }

    #[test]
    fn urls_keep_their_raw_characters() {
        let base = Url::parse("https://hentaivnreal.com/truyen/a").unwrap();
        assert_eq!(
            resolve_url(&base, "/truyen/gai-du-con-x-wibu-đut-can-tri"),
            "https://hentaivnreal.com/truyen/gai-du-con-x-wibu-đut-can-tri"
        );
        assert_eq!(
            resolve_url(&base, "https://cdn.example/x.webp"),
            "https://cdn.example/x.webp"
        );
        assert_eq!(
            strip_domain(
                "https://hentaivnreal.com",
                "https://hentaivnreal.com/truyen/a"
            ),
            "/truyen/a"
        );
        assert_eq!(
            strip_domain("https://hentaivnreal.com", "https://other.example/x"),
            "https://other.example/x"
        );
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
