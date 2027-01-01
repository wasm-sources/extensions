#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaStats, MangaUpdate, MangasPage, Page, PrefValue,
    Preference, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::rating_from_scale;
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const DEFAULT_BASE_URL: &str = "https://luvaholic.website";
const SOURCE_ID: i64 = 1_369_379_704_953_903_278;
const PREF_BASE_URL: &str = "overrideBaseUrl";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const STATUS_COMPLETED: i32 = 2;
const STATUS_ONGOING: i32 = 1;
const STATUS_ON_HIATUS: i32 = 6;
const STATUS_CANCELLED: i32 = 5;
const STATUS_DROPPED: i32 = 7;

static ONCLICK_HREF: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"location\.href='([^']+)'").ok());
static COUNT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(\d[\d.,]*)\s*(?:([KMB])\b)?").ok());

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn next_element(el: ElementRef<'_>) -> Option<ElementRef<'_>> {
    let mut node = el.next_sibling();
    while let Some(current) = node {
        if let Some(element) = ElementRef::wrap(current) {
            return Some(element);
        }
        node = current.next_sibling();
    }
    None
}

fn query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex_value),
                bytes.get(index + 2).copied().and_then(hex_value),
            )
        {
            out.push((high << 4) | low);
            index += 3;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn strip_domain(raw_url: &str) -> String {
    let path = raw_url.split_once("://").map_or_else(
        || raw_url.to_owned(),
        |(_, rest)| {
            rest.find('/')
                .map_or_else(|| "/".to_owned(), |index| rest[index..].to_owned())
        },
    );
    let (path, rest) = path
        .find(['?', '#'])
        .map_or((path.as_str(), ""), |index| path.split_at(index));
    format!("{}{rest}", percent_decode(path))
}

fn sanitized_base_url(value: &str, default: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return default.to_owned();
    }
    let Ok(url) = Url::parse(trimmed) else {
        return default.to_owned();
    };
    if !matches!(url.scheme(), "http" | "https") {
        return default.to_owned();
    }
    let Some(host) = url.host_str() else {
        return default.to_owned();
    };
    let mut out = format!("{}://{host}", url.scheme());
    if let Some(port) = url.port() {
        let _formatted = write!(out, ":{port}");
    }
    out
}

fn thumbnail_from_img(base: &Url, img: ElementRef<'_>, configured_base: &str) -> String {
    let src: String = img
        .value()
        .attr("src")
        .map(str::trim)
        .filter(|src| !src.is_empty())
        .and_then(|src| base.join(src).ok())
        .map_or_default(Into::into);
    if !src.is_empty() {
        return src;
    }
    let Some(srcset) = img.value().attr("srcset") else {
        return String::new();
    };
    let Some(candidate) = srcset
        .split(',')
        .next_back()
        .map(str::trim)
        .and_then(|entry| entry.split(' ').next())
    else {
        return String::new();
    };
    if candidate.starts_with("http") {
        candidate.to_owned()
    } else {
        format!("{configured_base}{candidate}")
    }
}

fn parse_count(raw: &str) -> Option<i64> {
    let captures = COUNT_RE.as_ref()?.captures(raw)?;
    let number = captures.get(1)?.as_str();
    let suffix = captures.get(2).map(|m| m.as_str().to_ascii_uppercase());
    let multiplier = match suffix.as_deref() {
        Some("K") => 1_000.0,
        Some("M") => 1_000_000.0,
        Some("B") => 1_000_000_000.0,
        _ => {
            let digits: String = number.chars().filter(char::is_ascii_digit).collect();
            return digits.parse::<i64>().ok();
        }
    };
    let scaled = number.replace(',', ".").parse::<f64>().ok()? * multiplier;
    if !scaled.is_finite() {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "count value is finite"
    )]
    Some(scaled.round() as i64)
}

fn parse_status(value: &str) -> i32 {
    let lowered = value.to_lowercase();
    if lowered.contains("hoàn thành") {
        STATUS_COMPLETED
    } else if lowered.contains("đang") {
        STATUS_ONGOING
    } else if lowered.contains("tạm") {
        STATUS_ON_HIATUS
    } else if lowered.contains("drop") || lowered.contains("ngừng") {
        STATUS_DROPPED
    } else if lowered.contains("hủy") {
        STATUS_CANCELLED
    } else {
        SManga::default().status
    }
}

fn manga_from_card(element: ElementRef<'_>, base: &Url, configured_base: &str) -> Option<SManga> {
    let card = if element.value().attr("onclick").is_some() {
        element
    } else {
        element.select(&parse_selector("[onclick]").ok()?).next()?
    };
    let onclick = card.value().attr("onclick").unwrap_or_default();
    let url = ONCLICK_HREF
        .as_ref()
        .and_then(|regex| regex.captures(onclick))
        .and_then(|captures| captures.get(1).map(|href| href.as_str().to_owned()))
        .or_else(|| {
            let link = card.select(&parse_selector("a[href]").ok()?).next()?;
            let href = link.value().attr("href")?;
            base.join(href).ok().map(Into::into)
        })?;
    let title = card
        .select(&parse_selector("h3").ok()?)
        .next()
        .map(jsoup_text)
        .map(|text| text.trim().to_owned())?;
    let thumbnail = card
        .select(&parse_selector("img").ok()?)
        .next()
        .map(|img| thumbnail_from_img(base, img, configured_base));
    Some(SManga {
        url: strip_domain(&url),
        title: Some(title),
        thumbnail_url: thumbnail,
        ..SManga::default()
    })
}

fn parse_manga_page(
    document: &Html,
    base: &Url,
    configured_base: &str,
) -> Result<MangasPage, SourceError> {
    let card_selector = parse_selector(".row-cols-2 .col, .row .col")?;
    let mangas: Vec<SManga> = document
        .select(&card_selector)
        .filter_map(|element| manga_from_card(element, base, configured_base))
        .collect();
    let next_selector = parse_selector("ul.page-numbers a.next")?;
    Ok(MangasPage {
        mangas,
        has_next_page: document.select(&next_selector).next().is_some(),
    })
}

fn parse_details(
    document: &Html,
    base: &Url,
    configured_base: &str,
) -> Result<SManga, SourceError> {
    let title = document
        .select(&parse_selector("main h1")?)
        .next()
        .map_or_default(jsoup_text)
        .trim()
        .to_owned();
    let thumbnail = document
        .select(&parse_selector(
            "main .ratio img.wp-post-image, main img.wp-post-image",
        )?)
        .next()
        .map(|img| thumbnail_from_img(base, img, configured_base));
    let mut manga = SManga {
        title: Some(title),
        thumbnail_url: thumbnail,
        ..SManga::default()
    };
    let block_selector = parse_selector("main .row.g-3 > [class*=col-]")?;
    for block in document.select(&block_selector) {
        let label = block
            .select(&parse_selector(".small")?)
            .next()
            .map_or_default(jsoup_text);
        let label = label.trim();
        let value = block
            .select(&parse_selector("a, strong")?)
            .next()
            .map_or_default(jsoup_text);
        let value = value.trim().to_owned();
        if label.contains("Tác giả") {
            manga.author = Some(value);
        } else if label.contains("Họa sĩ") || label.contains("Artist") {
            manga.artist = Some(value);
        } else if label.contains("Tình trạng") {
            manga.status = parse_status(&value);
        } else if label.contains("Lượt xem") {
            manga.stats = MangaStats {
                views: parse_count(&value),
                likes: None,
                followers: None,
            };
        }
    }
    let genre_selector = parse_selector("main a.badge[href*=\"/category/\"]")?;
    manga.genre = Some(
        document
            .select(&genre_selector)
            .map(jsoup_text)
            .map(|name| name.trim().to_owned())
            .collect::<Vec<_>>()
            .join(", "),
    );
    let heading_selector = parse_selector("main h3")?;
    let desc_container = document
        .select(&heading_selector)
        .find(|heading| {
            jsoup_text(*heading)
                .to_lowercase()
                .contains("tóm tắt nội dung")
        })
        .and_then(|heading| next_element(heading))
        .filter(|element| element.value().name() == "div");
    let mut desc = MarkdownDescription::default();
    if let Some(container) = desc_container {
        desc.description_html(&container.inner_html(), base.as_str(), false);
    }
    manga.description = desc.build();
    let votes = document
        .select(&parse_selector(".rating-count")?)
        .next()
        .and_then(|el| jsoup_text(el).parse::<i32>().ok())
        .filter(|&count| count > 0);
    if let Some(votes) = votes {
        let score = document
            .select(&parse_selector(".td-rating-box")?)
            .next()
            .and_then(|el| el.attr("data-score"))
            .and_then(|raw| raw.parse::<f64>().ok());
        manga.rating = score.and_then(|value| rating_from_scale(value, 5.0, Some(votes)));
    }
    Ok(manga)
}

fn parse_chapters(document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let item_selector = parse_selector("#chapter-list-container a.chap-item")?;
    let span_selector = parse_selector("span")?;
    let mut chapters: Vec<SChapter> = document
        .select(&item_selector)
        .map(|element| {
            let name = element
                .select(&span_selector)
                .next()
                .map_or_else(|| jsoup_text(element), jsoup_text);
            let url = element
                .value()
                .attr("href")
                .and_then(|href| base.join(href).ok())
                .map_or_default(|url| strip_domain(url.as_str()));
            SChapter {
                url,
                name: name.trim().to_owned(),
                ..SChapter::default()
            }
        })
        .collect();
    chapters.reverse();
    Ok(chapters)
}

pub struct Luvaholic {
    info: SourceInfo,
    net: Net,
    base_url: Mutex<String>,
}

impl Luvaholic {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Luvaholic".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Luvaholic ({})", lang.to_uppercase()),
                base_url: Some(DEFAULT_BASE_URL.to_owned()),
                home_url: Some(DEFAULT_BASE_URL.to_owned()),
            },
            net,
            base_url: Mutex::new(DEFAULT_BASE_URL.to_owned()),
        }
    }

    fn base_url(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| DEFAULT_BASE_URL.to_owned(), |guard| guard.clone())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.base_url();
        vec![Preference::EditTextPreference {
            key: Some(PREF_BASE_URL.to_owned()),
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

    fn root_url(&self) -> String {
        format!("{}/", self.base_url())
    }

    fn latest_url(&self, page: i32) -> String {
        let base = self.base_url();
        if page > 1 {
            format!("{base}/kho-truyen/page/{page}?sort=new")
        } else {
            format!("{base}/kho-truyen?sort=new")
        }
    }

    fn search_url(&self, page: i32, query: &str) -> String {
        format!(
            "{}/?s={}&paged={}",
            self.base_url(),
            query_encode(query),
            page
        )
    }

    fn filtered_url(
        &self,
        page: i32,
        genre: Option<&str>,
        status: Option<&str>,
        sort: &str,
    ) -> String {
        let base = self.base_url();
        let mut url = if let Some(genre) = genre {
            format!("{base}/category/{genre}/")
        } else {
            format!("{base}/kho-truyen")
        };
        if page > 1 {
            let _formatted = write!(url, "/page/{page}");
        }
        let _formatted = write!(url, "?sort={sort}");
        if let Some(status) = status {
            let _formatted = write!(url, "&filter={status}");
        }
        url
    }

    async fn fetch_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let document = Html::parse_document(&response.text());
        let verification_selector = parse_selector("script")?;
        let verification = document
            .select(&verification_selector)
            .any(|script| jsoup_text(script).contains("wsidchk"));
        if verification {
            return Err(SourceError::Other(
                "Luvaholic asks for a browser check: open the site in a browser first".to_owned(),
            ));
        }
        Ok((document, base))
    }

    async fn fetch_manga_page(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (document, base) = self.fetch_document(url).await?;
        parse_manga_page(&document, &base, &self.base_url())
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.base_url(), chapter.url)
    }

    async fn needs_parent(&self, url: &Url) -> Result<bool, SourceError> {
        let (document, _) = self.fetch_document(url.as_str()).await?;
        Ok(document
            .select(&parse_selector("#chapter-list-container")?)
            .next()
            .is_none())
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base_host = Url::parse(&self.base_url())
            .ok()
            .and_then(|base| base.host_str().map(str::to_owned));
        if base_host.as_deref() != url.host_str() {
            return Ok(None);
        }
        let segments: Vec<String> = url
            .path_segments()
            .map_or_default(|segments| segments.map(str::to_owned).collect());
        let segments: Vec<&String> = segments
            .iter()
            .filter(|segment| !segment.is_empty())
            .collect();
        if segments.is_empty() {
            return Ok(None);
        }
        let manga_url = if self.needs_parent(url).await? && segments.len() > 1 {
            format!(
                "{}/{}/",
                self.base_url(),
                *segments
                    .get(segments.len() - 2)
                    .ok_or(SourceError::NotFound)?
            )
        } else {
            url.to_string()
        };
        let (document, base) = self.fetch_document(&manga_url).await?;
        let mut manga = parse_details(&document, &base, &self.base_url())?;
        manga.url = strip_domain(&manga_url);
        Ok(Some(manga))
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

fn query_is_url(query: &str) -> Option<Url> {
    Url::parse(query)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

#[async_trait]
impl Source for Luvaholic {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Thể loại".to_owned(),
                values: vec!["Tất cả".to_owned()],
                default: 0,
            },
            Filter::Select {
                name: "Tình trạng".to_owned(),
                values: vec!["Tất cả".to_owned(), "Hoàn thành".to_owned()],
                default: 0,
            },
            Filter::Select {
                name: "Sắp xếp".to_owned(),
                values: vec!["Mới nhất".to_owned(), "Cũ nhất".to_owned()],
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(text) = value
        {
            let sanitized = sanitized_base_url(&text, DEFAULT_BASE_URL);
            if let Ok(mut guard) = self.base_url.lock() {
                *guard = sanitized;
            }
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let url = self.root_url();
        let (document, base) = self.fetch_document(&url).await?;
        let card_selector = parse_selector(".td-hot-slider .comic-card")?;
        let mangas: Vec<SManga> = document
            .select(&card_selector)
            .filter_map(|element| manga_from_card(element, &base, &self.base_url()))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_manga_page(&self.latest_url(page)).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = query_is_url(query) {
            let mangas: Vec<SManga> = self.manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        if !query.trim().is_empty() {
            return self.fetch_manga_page(&self.search_url(page, query)).await;
        }
        let mut status_state = 0;
        let mut sort_state = 0;
        for change in filters {
            match change.position {
                1 => status_state = change.select_state.unwrap_or_default(),
                2 => sort_state = change.select_state.unwrap_or_default(),
                _ => {}
            }
        }
        let status = (status_state == 1).then_some("full");
        let sort = if sort_state == 1 { "old" } else { "new" };
        self.fetch_manga_page(&self.filtered_url(page, None, status, sort))
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = self.manga_url(&manga);
        let (document, base) = self.fetch_document(&url).await?;
        let mut details = parse_details(&document, &base, &self.base_url())?;
        details.initialized = true;
        details.url.clone_from(&manga.url);
        let chapters = parse_chapters(&document, &base)?;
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
        Ok((
            manga.map(|manga| self.manga_url(manga)),
            chapters
                .iter()
                .map(|chapter| Some(self.chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self.fetch_document(&self.chapter_url(chapter)).await?;
        let image_selector = parse_selector(".td-chap-images img, #chapter-content-text img")?;
        let mut pages = Vec::new();
        for (index, image) in document.select(&image_selector).enumerate() {
            let src: String = image
                .value()
                .attr("src")
                .map(str::trim)
                .filter(|src| !src.is_empty())
                .and_then(|src| base.join(src).ok())
                .map_or_default(Into::into);
            let src: String = if src.is_empty() {
                image
                    .value()
                    .attr("data-src")
                    .map(str::trim)
                    .filter(|src| !src.is_empty())
                    .and_then(|src| base.join(src).ok())
                    .map_or_default(Into::into)
            } else {
                src
            };
            if src.is_empty() {
                continue;
            }
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(src),
                music_key: None,
            });
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_the_domain_from_links() {
        assert_eq!(
            strip_domain("https://luvaholic.website/ba-chi/?a=1"),
            "/ba-chi/?a=1"
        );
        assert_eq!(strip_domain("/kho-truyen"), "/kho-truyen");
    }

    #[test]
    fn sanitizes_custom_base_urls() {
        assert_eq!(
            sanitized_base_url("https://example.com:8443/abc?x=1", DEFAULT_BASE_URL),
            "https://example.com:8443"
        );
        assert_eq!(sanitized_base_url("  ", DEFAULT_BASE_URL), DEFAULT_BASE_URL);
        assert_eq!(
            sanitized_base_url("ftp://example.com", DEFAULT_BASE_URL),
            DEFAULT_BASE_URL
        );
    }

    #[test]
    fn builds_catalog_urls() {
        let source = Luvaholic::new("vi", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(
            source.latest_url(2),
            "https://luvaholic.website/kho-truyen/page/2?sort=new"
        );
        assert_eq!(
            source.filtered_url(1, None, Some("full"), "new"),
            "https://luvaholic.website/kho-truyen?sort=new&filter=full"
        );
        assert_eq!(
            source.search_url(1, "hai mươi"),
            "https://luvaholic.website/?s=hai%20m%C6%B0%C6%A1i&paged=1"
        );
    }

    #[test]
    fn maps_status_text_to_codes() {
        assert_eq!(parse_status("Hoàn thành"), STATUS_COMPLETED);
        assert_eq!(parse_status("Đang cập nhật"), STATUS_ONGOING);
        assert_eq!(parse_status("Tạm hoãn"), STATUS_ON_HIATUS);
        assert_eq!(parse_status("Bị hủy"), STATUS_CANCELLED);
        assert_eq!(parse_status("Khác"), 0);
    }
}
