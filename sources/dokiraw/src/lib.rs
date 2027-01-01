#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{Days, Duration, Local, Months, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::{Position, Url};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const DEFAULT_BASE_URL: &str = "https://dokiraw.quest";
const SOURCE_ID: i64 = 3_967_449_247_820_755_680;

const POPULAR_MANGA_SELECTOR: &str = "div[class*='manga-item_item']";
const CHAPTER_BOX_SELECTOR: &str = "div[class*='manga-detail_chapter']";
const GENRE_LINK_SELECTOR: &str = "a[href*='genre']";
const TITLE_SELECTOR: &str = "div[class*='manga-detail_boxInfo'] h1";
const RESULTS_PER_PAGE: usize = 20;
const POPULAR_PER_PAGE: usize = 36;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

const GENRES: &[&str] = &[
    "All",
    "フルカラー",
    "Ecchi",
    "エロい",
    "コメディ",
    "ロマンス",
    "アクション",
    "スポーツ",
    "ファンタジー",
    "SF",
    "異世界",
    "心理的",
    "青年",
];

const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

static DATE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(\d+)").ok());
static CHAPTER_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(\d+(?:\.\d+)?)").ok());

pub struct Dokiraw {
    info: SourceInfo,
    net: Net,
    now: Clock,
    base_url: Mutex<String>,
}

impl Dokiraw {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Dokiraw".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Dokiraw ({})", lang.to_uppercase()),
                base_url: Some(DEFAULT_BASE_URL.to_owned()),
                home_url: Some(DEFAULT_BASE_URL.to_owned()),
            },
            net,
            now,
            base_url: Mutex::new(DEFAULT_BASE_URL.to_owned()),
        }
    }

    fn base_url(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| DEFAULT_BASE_URL.to_owned(), |url| url.clone())
    }

    async fn get_document(&self, url: String) -> Result<(Url, Html), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((base, Html::parse_document(&response.text())))
    }

    async fn listing(&self, url: String, per_page: usize) -> Result<MangasPage, SourceError> {
        let (base, doc) = self.get_document(url).await?;
        let mangas = select(&doc, POPULAR_MANGA_SELECTOR)?
            .into_iter()
            .map(|element| manga_from_element(element, &base))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            has_next_page: mangas.len() == per_page,
            mangas,
        })
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base_url = self.base_url();
        let base = Url::parse(&base_url).map_err(|error| SourceError::Other(error.to_string()))?;
        let base_host = base.host_str().unwrap_or_default();
        let host = url.host_str().unwrap_or_default();
        if host != base_host && !host.ends_with(&format!(".{base_host}")) {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
        if segments.first() != Some(&"manga") {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).filter(|slug| !slug.trim().is_empty()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/manga/{slug}"),
            ..SManga::default()
        };
        let (base, doc) = self
            .get_document(format!("{base_url}{}", manga.url))
            .await?;
        Ok(Some(manga_details(&doc, &base, &manga)?))
    }
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn select<'a>(doc: &'a Html, css: &str) -> Result<Vec<ElementRef<'a>>, SourceError> {
    Ok(doc.select(&parse_selector(css)?).collect())
}

fn first<'a>(doc: &'a Html, css: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    Ok(doc.select(&parse_selector(css)?).next())
}

fn normalize(text: &str) -> String {
    text.split(|character: char| character.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    normalize(&el.text().collect::<String>())
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base
            .join(value)
            .map_or_else(|_| String::new(), String::from),
        _ => String::new(),
    }
}

fn without_domain(url: &str) -> String {
    Url::parse(url).map_or_else(
        |_| url.to_owned(),
        |url| url[Position::BeforePath..].to_owned(),
    )
}

fn encode_query(value: &str) -> String {
    utf8_percent_encode(value, OKHTTP_QUERY_SET).to_string()
}

fn manga_from_element(element: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let anchor = element
        .select(&parse_selector("a[href*='/manga/']")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
    let title = element
        .select(&parse_selector("h3")?)
        .next()
        .map_or_else(String::new, jsoup_text);
    let thumbnail_url = element.select(&parse_selector("img")?).next().map(|img| {
        let data_original = abs_url(base, img, "data-original");
        if data_original.is_empty() {
            abs_url(base, img, "src")
        } else {
            data_original
        }
    });
    Ok(SManga {
        url: without_domain(&abs_url(base, anchor, "href")),
        title: Some(title),
        thumbnail_url,
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..SManga::default()
    })
}

fn genre(doc: &Html) -> Result<Option<String>, SourceError> {
    let link_selector = parse_selector(GENRE_LINK_SELECTOR)?;
    let mut values: Vec<String> = Vec::new();
    for row in select(doc, "tr")? {
        if !jsoup_text(row).contains("ジャンル") {
            continue;
        }
        values.extend(row.select(&link_selector).map(jsoup_text));
    }
    Ok((!values.is_empty()).then(|| values.join(", ")))
}

fn status(doc: &Html) -> Result<i32, SourceError> {
    let divs = select(doc, "div")?;
    if divs.iter().any(|div| jsoup_text(*div).contains("連載中")) {
        Ok(STATUS_ONGOING)
    } else if divs.iter().any(|div| jsoup_text(*div).contains("完結")) {
        Ok(STATUS_COMPLETED)
    } else {
        Ok(STATUS_UNKNOWN)
    }
}

fn manga_details(doc: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
    let title = match first(doc, TITLE_SELECTOR)? {
        Some(heading) => Some(jsoup_text(heading)),
        None => manga.title.clone(),
    };
    let description = select(doc, "div.work-break p")?
        .last()
        .map(|paragraph| jsoup_text(*paragraph));
    let thumbnail_url = match first(doc, "img[src*='cover']")? {
        Some(img) => Some(abs_url(base, img, "src")),
        None => manga.thumbnail_url.clone(),
    };
    Ok(SManga {
        url: manga.url.clone(),
        title,
        thumbnail_url,
        description,
        genre: genre(doc)?,
        status: status(doc)?,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..SManga::default()
    })
}

fn parse_date(date: Option<&str>, now_ms: i64) -> i64 {
    let Some(date) = date else {
        return 0;
    };
    let Some(current) = Local.timestamp_millis_opt(now_ms).single() else {
        return 0;
    };
    if date.contains("昨日") {
        return current
            .checked_sub_days(Days::new(1))
            .map_or(0, |date| date.timestamp_millis());
    }
    let Some(amount) = DATE_RE
        .as_ref()
        .and_then(|re| re.captures(date))
        .and_then(|captures| captures.get(1))
        .and_then(|matched| matched.as_str().parse::<u32>().ok())
    else {
        return 0;
    };
    let shifted = if date.contains('秒') {
        current.checked_sub_signed(Duration::seconds(i64::from(amount)))
    } else if date.contains('分') {
        current.checked_sub_signed(Duration::minutes(i64::from(amount)))
    } else if date.contains('時') {
        current.checked_sub_signed(Duration::hours(i64::from(amount)))
    } else if date.contains('日') {
        current.checked_sub_signed(Duration::days(i64::from(amount)))
    } else if date.contains('週') {
        current.checked_sub_signed(Duration::weeks(i64::from(amount)))
    } else if date.contains('月') {
        current.checked_sub_months(Months::new(amount))
    } else if date.contains('年') {
        current.checked_sub_months(Months::new(amount.saturating_mul(12)))
    } else {
        return 0;
    };
    shifted.map_or(0, |date| date.timestamp_millis())
}

fn web_url(query: &str) -> Option<Url> {
    Url::parse(query)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

fn chapter_from_element(
    element: ElementRef<'_>,
    base: &Url,
    now_ms: i64,
) -> Result<SChapter, SourceError> {
    let container = element
        .select(&parse_selector(CHAPTER_BOX_SELECTOR)?)
        .next()
        .ok_or_else(|| SourceError::Other("missing chapter box".to_owned()))?;
    let spans: Vec<String> = container
        .select(&parse_selector("span")?)
        .map(jsoup_text)
        .collect();
    let name = spans
        .first()
        .cloned()
        .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
    let chapter_number = CHAPTER_RE
        .as_ref()
        .and_then(|re| re.captures(&name))
        .and_then(|captures| captures.get(1))
        .and_then(|matched| matched.as_str().parse::<f32>().ok())
        .unwrap_or(-1.0);
    Ok(SChapter {
        url: without_domain(&abs_url(base, element, "href")),
        name,
        chapter_number,
        scanlator: None,
        date_upload: parse_date(spans.get(1).map(String::as_str), now_ms),
        memo: Map::new(),
        ..Default::default()
    })
}

fn chapters(doc: &Html, base: &Url, now_ms: i64) -> Result<Vec<SChapter>, SourceError> {
    let box_selector = parse_selector(CHAPTER_BOX_SELECTOR)?;
    select(doc, "a")?
        .into_iter()
        .filter(|anchor| anchor.select(&box_selector).next().is_some())
        .map(|anchor| chapter_from_element(anchor, base, now_ms))
        .collect()
}

fn site_url(value: &str) -> Option<String> {
    let url = Url::parse(value.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.origin().ascii_serialization())
}

#[async_trait]
impl Source for Dokiraw {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Search by Genre".to_owned(),
            },
            Filter::Select {
                name: "Genre".to_owned(),
                values: GENRES.iter().map(|genre| (*genre).to_owned()).collect(),
                default: 0,
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let base = self.base_url();
        Ok(vec![Preference::EditTextPreference {
            key: Some("overrideBaseUrl".to_owned()),
            title: Some("Custom Base URL".to_owned()),
            summary: Some(base.clone()),
            visible: true,
            enabled: true,
            current_value: Some(base),
            default: Some(DEFAULT_BASE_URL.to_owned()),
            dialog_title: Some("Custom Base URL".to_owned()),
            dialog_message: Some("Leave blank to use the default URL.".to_owned()),
            text: None,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(text) = value
        {
            let sanitized = if text.trim().is_empty() {
                Some(DEFAULT_BASE_URL.to_owned())
            } else {
                site_url(&text)
            };
            if let Some(sanitized) = sanitized
                && let Ok(mut base) = self.base_url.lock()
            {
                *base = sanitized;
            }
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(
            format!("{}/hot?page={page}", self.base_url()),
            POPULAR_PER_PAGE,
        )
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(
            format!(
                "{}/search/manga?status=-1&sort=15&page={page}",
                self.base_url()
            ),
            RESULTS_PER_PAGE,
        )
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = web_url(query) {
            let mangas = self.get_manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let mut url = format!("{}/search/manga?", self.base_url());
        if !query.trim().is_empty() {
            url.push_str("keyword=");
            url.push_str(&encode_query(query));
            url.push('&');
        }
        if let Some(genre) = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .and_then(|state| GENRES.get(state))
            .filter(|genre| **genre != "All")
        {
            url.push_str("genre=");
            url.push_str(&encode_query(genre));
            url.push('&');
        }
        let _formatted = write!(url, "page={page}");
        self.listing(url, RESULTS_PER_PAGE).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (base, doc) = self
            .get_document(format!("{}{}", self.base_url(), manga.url))
            .await?;
        Ok(MangaUpdate {
            manga: manga_details(&doc, &base, &manga)?,
            chapters: chapters(&doc, &base, (self.now)())?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.base_url();
        let manga_url = manga.map(|manga| format!("{base}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (base, doc) = self
            .get_document(format!("{}{}", self.base_url(), chapter.url))
            .await?;
        Ok(select(&doc, "div.page-chapter img")?
            .into_iter()
            .enumerate()
            .map(|(index, img)| {
                let mut final_url = abs_url(&base, img, "data-cdn");
                if final_url.is_empty() {
                    final_url = abs_url(&base, img, "data-original");
                }
                if final_url.is_empty() {
                    final_url = abs_url(&base, img, "src");
                }
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(final_url),
                    music_key: None,
                }
            })
            .collect())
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_dates_follow_the_clock() {
        let now = 1_796_572_347_002;
        assert_eq!(parse_date(Some(" 4 日前 "), now), now - 4 * 86_400_000);
        assert_eq!(parse_date(Some("2時間前"), now), now - 2 * 3_600_000);
        assert_eq!(parse_date(Some("30秒前"), now), now - 30_000);
        assert_eq!(parse_date(Some("昨日"), now), now - 86_400_000);
        assert_eq!(parse_date(Some("2026-12-06"), now), 0);
        assert_eq!(parse_date(None, now), 0);
    }

    #[test]
    fn domains_are_stripped_from_urls() {
        assert_eq!(
            without_domain("https://dokiraw.site/manga/abc/chapter-1"),
            "/manga/abc/chapter-1"
        );
        assert_eq!(without_domain("/manga/abc"), "/manga/abc");
    }

    #[test]
    fn custom_urls_keep_only_the_origin() {
        assert_eq!(
            site_url("https://example.org:8443/manga/x"),
            Some("https://example.org:8443".to_owned())
        );
        assert_eq!(
            site_url("http://example.org/path"),
            Some("http://example.org".to_owned())
        );
        assert_eq!(site_url("nonsense"), None);
    }

    #[test]
    fn chapter_numbers_come_from_the_name() {
        let number = |name: &str| {
            CHAPTER_RE
                .as_ref()
                .unwrap()
                .captures(name)
                .and_then(|captures| captures.get(1))
                .and_then(|matched| matched.as_str().parse::<f32>().ok())
                .unwrap_or(-1.0)
        };
        assert_eq!(number("第28.3話"), 28.3);
        assert!((number("特別編") + 1.0).abs() < f32::EPSILON);
    }
}
