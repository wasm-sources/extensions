#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const DEFAULT_BASE_URL: &str = "https://truyenhentai18.net";
const SOURCE_ID: i64 = 6_484_094_278_517_548_634;
const OVERRIDE_BASE_URL_PREF: &str = "overrideBaseUrl";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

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
static SCORE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"([0-9]+(?:[.,][0-9]+)?)\s*/\s*5\s*-\s*\(\s*([0-9.,]+)\s*bình chọn\)").ok()
});
fn parse_rating(document: &Html) -> Option<ext_common::api::MangaRating> {
    let html = document.html();
    let captures = SCORE.as_ref()?.captures(&html)?;
    let score = captures
        .get(1)?
        .as_str()
        .replace(',', ".")
        .parse::<f64>()
        .ok()?;
    let votes = i32::try_from(parse_count(captures.get(2)?.as_str())?).ok()?;
    if score <= 0.0 || votes <= 0 {
        return None;
    }
    ext_common::metadata::rating_from_scale(score, 5.0, Some(votes))
}

static DATE_NUMBER_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\d+").ok());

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

pub struct TruyenHentai18 {
    info: SourceInfo,
    settings: Settings,
    net: Net,
    now: Clock,
}

impl TruyenHentai18 {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Truyện Hentai 18+".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Truyện Hentai 18+ ({})", lang.to_uppercase()),
                base_url: Some(DEFAULT_BASE_URL.to_owned()),
                home_url: Some(DEFAULT_BASE_URL.to_owned()),
            },
            settings: Settings::new(),
            net,
            now,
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

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
    }

    async fn get_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_document(url).await?;
        parse_manga_list(&document, &base)
    }

    async fn genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        let (document, base) = self.get_document(&format!("{}/", self.base_url())).await?;
        let dropdown = selector("#categoryDropdown")?;
        let menu = document
            .select(&dropdown)
            .next()
            .and_then(|element| element.next_siblings().find_map(ElementRef::wrap));
        let Some(menu) = menu else {
            return Ok(Vec::new());
        };
        let links = selector("a[href*='/category/']")?;
        let mut genres: Vec<(String, String)> = Vec::new();
        for link in menu.select(&links) {
            let name = jsoup_text(link);
            if name.is_empty() {
                continue;
            }
            let href = abs_url(&base, link, "href");
            let Ok(url) = Url::parse(&href) else {
                continue;
            };
            let segments: Vec<String> = url
                .path_segments()
                .map_or_else(Vec::new, |segments| segments.map(str::to_owned).collect());
            let Some(category_index) = segments.iter().position(|segment| segment == "category")
            else {
                continue;
            };
            let Some(slug) = segments
                .get(category_index + 1)
                .filter(|slug| !slug.is_empty())
            else {
                continue;
            };
            if genres.iter().any(|(_, existing)| existing == slug) {
                continue;
            }
            genres.push((name, slug.clone()));
        }
        if genres.is_empty() {
            Ok(genres)
        } else {
            let mut all = vec![("Tất cả".to_owned(), String::new())];
            all.extend(genres);
            Ok(all)
        }
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split(is_html_space)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_html_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{c}')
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
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| percent_decode(parsed.path()),
    )
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex_val),
                bytes.get(index + 2).copied().and_then(hex_val),
            )
        {
            out.push((high << 4) | low);
            index += 3;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_owned())
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn image_url(base: &Url, image: ElementRef<'_>) -> String {
    if image.attr("data-src").is_some() {
        abs_url(base, image, "data-src")
    } else {
        abs_url(base, image, "src")
    }
}

fn parse_manga_list(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cards = selector("div.col-6.col-md-4.col-lg-2.mb-3")?;
    let link_sel = selector("a")?;
    let title_sel = selector("h2")?;
    let image_sel = selector("img")?;
    let mut mangas = Vec::new();
    for card in document.select(&cards) {
        let link = card
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing card link".to_owned()))?;
        let title = card
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(title),
            thumbnail_url: card
                .select(&image_sel)
                .next()
                .map(|image| image_url(base, image)),
            ..SManga::default()
        });
    }
    let next = selector("ul.pagination li a")?;
    Ok(MangasPage {
        mangas,
        has_next_page: document
            .select(&next)
            .any(|link| jsoup_text(link).contains('»')),
    })
}

fn apply_details(manga: &mut SManga, document: &Html, base: &Url) -> Result<(), SourceError> {
    let title = document
        .select(&selector("h1")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing h1".to_owned()))?;
    let mut seen = std::collections::HashSet::new();
    manga.alt_titles = document
        .select(&selector("h1.manga-title + p")?)
        .next()
        .map(jsoup_text)
        .iter()
        .flat_map(|s| s.split(','))
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && s.to_lowercase() != title.to_lowercase()
                && seen.insert((*s).to_owned())
        })
        .map(str::to_owned)
        .collect();
    manga.original_language = match document
        .select(&selector("a[href*='/country/']")?)
        .next()
        .map(jsoup_text)
        .as_deref()
    {
        Some("Nhật Bản") => Some("ja"),
        Some("Hàn Quốc") => Some("ko"),
        Some("Trung Quốc") => Some("zh"),
        _ => None,
    }
    .map(str::to_owned);
    manga.content_rating = Some(ext_common::api::ContentRating::Adults);
    manga.rating = parse_rating(document);
    manga.stats.views = document
        .select(&selector(".meta-item span")?)
        .map(jsoup_text)
        .find(|s| s.contains("Lượt xem:"))
        .as_deref()
        .and_then(parse_count);
    manga.stats.likes = document
        .select(&selector("em")?)
        .map(jsoup_text)
        .find(|s| s.contains("người đã yêu thích"))
        .as_deref()
        .and_then(parse_count);
    manga.title = Some(title);

    let cover = match document.select(&selector("img.manga-cover")?).next() {
        Some(image) => Some(abs_url(base, image, "src")),
        None => document
            .select(&selector(".card img.img-fluid")?)
            .next()
            .map(|image| abs_url(base, image, "src")),
    };
    manga.thumbnail_url = cover;

    let badges: Vec<String> = document
        .select(&selector("a.badge.bg-primary")?)
        .map(jsoup_text)
        .collect();
    manga.genre = None;
    seen.clear();
    manga.genres = badges
        .into_iter()
        .filter(|s| !s.is_empty() && seen.insert(s.clone()))
        .collect();

    let mut status = 0;
    let mut author = None;
    for element in document.select(&selector(".list-group-item, div")?) {
        let text = jsoup_text(element);
        let normalized = text.to_lowercase();
        if normalized.contains("trạng thái:") {
            status = 2 * i32::from(normalized.contains("hoàn thành"))
                + i32::from(
                    !normalized.contains("hoàn thành") && normalized.contains("đang tiến hành"),
                );
        } else if normalized.contains("tác giả:") {
            author = Some(
                text.split_once(':')
                    .map_or_else(|| text.clone(), |(_, after)| after.trim().to_owned()),
            );
        }
    }
    manga.status = status;
    manga.author = author;

    let descriptions: Vec<String> = document
        .select(&selector(".description")?)
        .map(description_text)
        .filter(|s| !s.is_empty())
        .collect();
    manga.description = (!descriptions.is_empty()).then(|| descriptions.join("\n"));
    Ok(())
}

fn description_text(description: ElementRef<'_>) -> String {
    let mut out = String::new();
    let mut stack: Vec<_> = description.children().collect();
    stack.reverse();
    while let Some(node) = stack.pop() {
        match node.value() {
            scraper::Node::Text(text) => out.push_str(text),
            scraper::Node::Element(el)
                if el.name().eq_ignore_ascii_case("h5")
                    || el.classes().any(|c| c == "section-title") => {}
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Element(_)
            | scraper::Node::ProcessingInstruction(_) => {
                let children: Vec<_> = node.children().collect();
                stack.extend(children.into_iter().rev());
            }
        }
    }
    out.trim().to_owned()
}

fn parse_chapters(document: &Html, base: &Url, now: i64) -> Result<Vec<SChapter>, SourceError> {
    let items = selector("div.chapter-item")?;
    let link_sel = selector("a.fw-bold")?;
    let date_sel = selector("div.chapter-date")?;
    let mut chapters = Vec::new();
    for item in document.select(&items) {
        let link = item
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name: jsoup_text(link),
            chapter_number: -1.0,
            scanlator: None,
            stats: ext_common::api::ChapterStats {
                views: item
                    .select(&date_sel)
                    .next()
                    .map(jsoup_text)
                    .and_then(|s| s.split('•').next().and_then(parse_count)),
                likes: None,
            },
            date_upload: parse_relative_date(
                item.select(&date_sel).next().map(jsoup_text).as_deref(),
                now,
            ),
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn parse_relative_date(value: Option<&str>, now: i64) -> i64 {
    let Some(value) = value else {
        return 0;
    };
    let date_text = value
        .rsplit('•')
        .next()
        .unwrap_or(value)
        .trim()
        .to_lowercase();
    if !date_text.contains("trước") {
        return 0;
    }
    let Some(amount) = DATE_NUMBER_RE
        .as_ref()
        .and_then(|re| re.find(&date_text))
        .and_then(|found| found.as_str().parse::<i64>().ok())
    else {
        return 0;
    };
    let days = |days: i64| amount.saturating_mul(days).saturating_mul(86_400_000);
    let duration = if date_text.contains("giây") {
        amount.saturating_mul(1000)
    } else if date_text.contains("phút") {
        amount.saturating_mul(60_000)
    } else if date_text.contains("giờ") || date_text.contains("tiếng") {
        amount.saturating_mul(3_600_000)
    } else if date_text.contains("ngày") {
        days(1)
    } else if date_text.contains("tuần") {
        days(7)
    } else if date_text.contains("tháng") {
        days(30)
    } else if date_text.contains("năm") {
        days(365)
    } else {
        return 0;
    };
    now.saturating_sub(duration)
}

fn paged_url(base_url: &str, path: &str, page: i32) -> String {
    if page > 1 {
        format!("{base_url}{path}/page/{page}")
    } else {
        format!("{base_url}{path}")
    }
}

fn search_url(base_url: &str, page: i32, query: &str, genre: &str) -> String {
    if query.trim().is_empty() && !genre.is_empty() {
        return paged_url(base_url, &format!("/category/{genre}"), page);
    }
    let encoded = encode_query(query);
    if page > 1 {
        format!("{base_url}/page/{page}?s={encoded}")
    } else {
        format!("{base_url}/?s={encoded}")
    }
}

fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b':'
                    | b'@'
                    | b'/'
                    | b'?'
            );
        if keep {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[async_trait]
impl Source for TruyenHentai18 {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: FILTER_HINT.to_owned(),
        }])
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
        let url = paged_url(&self.base_url(), "/xem-nhieu-nhat", page);
        self.get_list(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = paged_url(&self.base_url(), "/moi-cap-nhat", page);
        self.get_list(&url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let state = filters
            .iter()
            .filter(|change| change.position == 1)
            .find_map(|change| {
                change
                    .select_state
                    .and_then(|state| usize::try_from(state).ok())
            })
            .unwrap_or(0);
        let genre = if query.trim().is_empty() && state > 0 {
            self.genres()
                .await?
                .get(state)
                .map_or_else(String::new, |(_, slug)| slug.clone())
        } else {
            String::new()
        };
        let url = search_url(&self.base_url(), page, query, &genre);
        self.get_list(&url).await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let (document, base) = self.get_document(&self.manga_url(&manga)).await?;
        if fetch_details {
            apply_details(&mut manga, &document, &base)?;
            manga.initialized = true;
        }
        let chapters = if fetch_chapters {
            parse_chapters(&document, &base, (self.now)())?
        } else {
            chapters
        };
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
        let (document, base) = self.get_document(&self.chapter_url(chapter)).await?;
        let images = selector("div#viewer.chapter-container img")?;
        Ok(document
            .select(&images)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url(&base, image)),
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
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_572_731_000;

    #[test]
    fn relative_dates_use_the_clock_and_vietnamese_units() {
        let day = 86_400_000;
        assert_eq!(
            parse_relative_date(Some("9 tháng trước"), NOW),
            NOW - 270 * day
        );
        assert_eq!(
            parse_relative_date(Some("2605491 lượt xem • 3 ngày trước"), NOW),
            NOW - 3 * day
        );
        assert_eq!(
            parse_relative_date(Some("5 phút trước"), NOW),
            NOW - 5 * 60_000
        );
        assert_eq!(
            parse_relative_date(Some("2 tuần trước"), NOW),
            NOW - 14 * day
        );
        assert_eq!(
            parse_relative_date(Some("1 năm trước"), NOW),
            NOW - 365 * day
        );
        assert_eq!(parse_relative_date(Some("9 tháng"), NOW), 0);
        assert_eq!(parse_relative_date(None, NOW), 0);
    }

    #[test]
    fn strip_domain_decodes_the_path() {
        assert_eq!(
            strip_domain("https://example.test/%e3%83%9d%e3%83%8b.html"),
            "/ポニ.html"
        );
        assert_eq!(strip_domain("/already/relative"), "/already/relative");
    }

    #[test]
    fn list_urls_only_add_a_page_after_the_first() {
        assert_eq!(
            paged_url("https://example.test", "/xem-nhieu-nhat", 1),
            "https://example.test/xem-nhieu-nhat"
        );
        assert_eq!(
            paged_url("https://example.test", "/xem-nhieu-nhat", 3),
            "https://example.test/xem-nhieu-nhat/page/3"
        );
    }

    #[test]
    fn search_urls_follow_the_query_and_genre_rules() {
        assert_eq!(
            search_url("https://example.test", 1, "love", ""),
            "https://example.test/?s=love"
        );
        assert_eq!(
            search_url("https://example.test", 2, "love", ""),
            "https://example.test/page/2?s=love"
        );
        assert_eq!(
            search_url("https://example.test", 1, "", "adult"),
            "https://example.test/category/adult"
        );
        assert_eq!(
            search_url("https://example.test", 1, "", ""),
            "https://example.test/?s="
        );
    }
}
