#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Months, TimeDelta, TimeZone, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://kaliscans.org";
const SOURCE_ID: i64 = 1_879_005_209_022_234_038;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const STATUS_FILTER_POSITION: i32 = 0;
const SORT_FILTER_POSITION: i32 = 1;
const GENRE_FILTER_POSITION: i32 = 2;
const ONGOING_STATUS: i32 = 1;
const COMPLETED_STATUS: i32 = 2;
const ON_HIATUS_STATUS: i32 = 6;

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("All", "all"),
    ("On-going", "ongoing"),
    ("Completed", "completed"),
];
const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Views", "views"),
    ("Updated", "updated_at"),
    ("Name A-Z", "name"),
];

static RELATIVE_DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\d+) (second|minute|hour|day|week|month|year)s? ago").ok());
static MULTIPLE_NEWLINES_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n{3,}").ok());

#[derive(Clone)]
struct Genre {
    name: String,
    value: String,
}

#[derive(Deserialize)]
struct LinkedData {
    #[serde(rename = "bestRating")]
    best_rating: Option<f64>,
    #[serde(rename = "@type")]
    kind: Option<String>,
    #[serde(rename = "ratingValue")]
    rating_value: Option<f64>,
}

pub struct KaliScansOrg {
    info: SourceInfo,
    net: Net,
    now: Clock,
    genres: Mutex<Option<Vec<Genre>>>,
}

impl KaliScansOrg {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "KaliScans.org (unoriginal)".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("KaliScans.org (unoriginal) ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            genres: Mutex::new(None),
        }
    }

    async fn document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/series/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/series/{}", chapter.url)
    }

    fn site_host() -> Option<String> {
        Url::parse(BASE_URL)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
    }

    fn cached_genres(&self) -> Option<Vec<Genre>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_genres(&self) -> Result<Vec<Genre>, SourceError> {
        if let Some(cached) = self.cached_genres() {
            return Ok(cached);
        }
        let (doc, _base) = self.document(&format!("{BASE_URL}/search")).await?;
        let inputs = parse_selector("#search-form-large input[name='genre[]']")?;
        let label_text = parse_selector(".radio__label")?;
        let mut genres = Vec::new();
        for input in doc.select(&inputs) {
            let name = input
                .ancestors()
                .filter_map(ElementRef::wrap)
                .find(|ancestor| ancestor.value().name() == "label")
                .and_then(|label| label.select(&label_text).next())
                .map_or_default(|text| jsoup_text(text));
            genres.push(Genre {
                name,
                value: input.attr("value").unwrap_or_default().to_owned(),
            });
        }
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Ok(genres)
    }

    async fn list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.document(url).await?;
        let items = parse_selector("div.book-item")?;
        let links = parse_selector("h3 a[href]")?;
        let thumbs = parse_selector(".thumb img")?;
        let mut mangas = Vec::new();
        for item in doc.select(&items) {
            let link = item
                .select(&links)
                .next()
                .ok_or_else(|| SourceError::Other("Missing manga link".to_owned()))?;
            let url = Url::parse(&abs_url(&base, link, "href"))
                .map_err(|error| SourceError::Other(format!("invalid manga url: {error}")))?;
            let slug = url
                .path_segments()
                .and_then(|mut segments| {
                    segments.next();
                    segments.next().map(str::to_owned)
                })
                .ok_or_else(|| SourceError::Other("Missing manga slug".to_owned()))?;
            mangas.push(SManga {
                url: slug,
                title: Some(jsoup_text(link)),
                thumbnail_url: item
                    .select(&thumbs)
                    .next()
                    .and_then(|image| attr_or_null(&base, image, "data-src")),
                update_strategy: UpdateStrategy::AlwaysUpdate,
                ..SManga::default()
            });
        }
        let active_next = parse_selector(".paginator a.active ~ a.btn")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&active_next).next().is_some(),
        })
    }

    fn listing_url(path: &str, page: i32) -> String {
        format!("{BASE_URL}/{path}?page={page}")
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str().map(str::to_owned) != Self::site_host() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.first().copied() != Some("series") {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).copied().filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: slug.to_owned(),
            ..SManga::default()
        };
        Ok(Some(self.update(&manga, &[]).await?.manga))
    }

    async fn update(
        &self,
        manga: &SManga,
        chapters: &[SChapter],
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.document(&Self::manga_url(manga)).await?;
        let known: HashMap<&str, i64> = chapters
            .iter()
            .filter(|chapter| chapter.date_upload > 0)
            .map(|chapter| (chapter.url.as_str(), chapter.date_upload))
            .collect();
        let mut list = chapter_list(&doc, &base, &manga.url, (self.now)())?;
        for chapter in &mut list {
            if let Some(date) = known.get(chapter.url.as_str()) {
                chapter.date_upload = *date;
            }
        }
        Ok(MangaUpdate {
            manga: manga_details(&doc, &base, manga)?,
            chapters: list,
            related: None,
        })
    }
}

fn chapter_list(
    doc: &Html,
    base: &Url,
    slug: &str,
    now: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let anchors = parse_selector("#chapter-list li a")?;
    let titles = parse_selector(".chapter-title")?;
    let updates = parse_selector(".chapter-update")?;
    let mut seen = HashSet::new();
    let mut chapters: Vec<SChapter> = Vec::new();
    for anchor in doc.select(&anchors) {
        let href = Url::parse(&abs_url(base, anchor, "href"))
            .map_err(|error| SourceError::Other(format!("invalid chapter url: {error}")))?;
        let id = href
            .path_segments()
            .and_then(|mut segments| {
                segments.next();
                segments.next();
                segments.next().map(str::to_owned)
            })
            .ok_or_else(|| SourceError::Other("Missing chapter id".to_owned()))?;
        let name = anchor
            .select(&titles)
            .next()
            .ok_or_else(|| SourceError::Other("Missing chapter title".to_owned()))?;
        let date = anchor
            .select(&updates)
            .next()
            .map_or(0, |element| parse_relative_date(&jsoup_text(element), now));
        let chapter = SChapter {
            url: format!("{slug}/{id}"),
            name: jsoup_text(name),
            date_upload: date,
            ..SChapter::default()
        };
        if seen.insert(chapter.url.clone()) {
            chapters.push(chapter);
        }
    }
    chapters.sort_by(|left, right| chapter_number(right).total_cmp(&chapter_number(left)));
    Ok(chapters)
}

fn manga_details(doc: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
    let info = doc
        .select(&parse_selector(".book-info")?)
        .next()
        .ok_or_else(|| SourceError::Other("Missing manga info".to_owned()))?;
    let mut details = manga.clone();
    details.title = Some(jsoup_text(
        info.select(&parse_selector(".name h1")?)
            .next()
            .ok_or_else(|| SourceError::Other("Missing manga title".to_owned()))?,
    ));
    details.thumbnail_url = info
        .select(&parse_selector("#cover img")?)
        .next()
        .and_then(|image| attr_or_null(base, image, "data-src"));
    details.author = marked_meta(info, &parse_selector("span")?, "Authors")
        .first()
        .map(|span| jsoup_text(*span))
        .filter(|text| !text.is_empty());
    let genres: Vec<String> = marked_meta(info, &parse_selector("a")?, "Genres")
        .iter()
        .map(|anchor| {
            jsoup_text(*anchor)
                .trim_end_matches([',', ' '])
                .trim()
                .to_owned()
        })
        .filter(|text| !text.is_empty())
        .collect();
    if !genres.is_empty() {
        details.genres.clone_from(&genres);
        details.genre = Some(genres.join(", "));
    }
    details.status = marked_meta(info, &parse_selector("span")?, "Status")
        .first()
        .map_or(0, |span| match jsoup_text(*span).to_lowercase().as_str() {
            "ongoing" | "publishing" => ONGOING_STATUS,
            "completed" => COMPLETED_STATUS,
            "hiatus" => ON_HIATUS_STATUS,
            _ => 0,
        });
    details.description = description(doc, info, &mut details)?;
    details.initialized = true;
    Ok(details)
}

fn marked_meta<'a>(info: ElementRef<'a>, children: &Selector, marker: &str) -> Vec<ElementRef<'a>> {
    let Ok(paragraphs) = parse_selector(".meta p") else {
        return Vec::new();
    };
    let Ok(strongs) = parse_selector("strong") else {
        return Vec::new();
    };
    for paragraph in info.select(&paragraphs) {
        let has_marker = paragraph.select(&strongs).any(|strong| {
            jsoup_text(strong)
                .to_lowercase()
                .contains(&marker.to_lowercase())
        });
        if has_marker {
            return paragraph.select(children).collect();
        }
    }
    Vec::new()
}

fn description(
    doc: &Html,
    info: ElementRef<'_>,
    details: &mut SManga,
) -> Result<Option<String>, SourceError> {
    let title = details.title.as_deref();
    let mut facts = Vec::new();
    for script in doc.select(&parse_selector(r#"script[type="application/ld+json"]"#)?) {
        let raw = script.text().collect::<String>();
        let linked: LinkedData = serde_json::from_str(&raw)
            .map_err(|error| SourceError::Other(format!("invalid linked data: {error}")))?;
        if linked.kind.as_deref() == Some("AggregateRating")
            && let Some(rating) = linked.rating_value
        {
            details.rating = ext_common::metadata::rating_from_scale(
                rating,
                linked.best_rating.unwrap_or(5.0),
                None,
            );
            facts.push(format!("**Rating:** {}", kotlin_double(rating)));
            break;
        }
    }
    if let Some(views) = marked_meta(info, &parse_selector("span")?, "Views").first() {
        let views = jsoup_text(*views);
        if !views.is_empty() {
            details.stats.views = parse_count(&views);
            facts.push(format!("**Views:** {views}"));
        }
    }
    let mut out = String::new();
    if !facts.is_empty() {
        out.push_str(&facts.join(" · "));
        out.push_str("\n\n");
    }
    if let Some(content) = doc.select(&parse_selector(".summary .content")?).next() {
        let raw = whole_text_with_breaks(content);
        let joined = raw.lines().map(str::trim).collect::<Vec<_>>().join("\n");
        let collapsed = MULTIPLE_NEWLINES_RE.as_ref().map_or_else(
            || joined.clone(),
            |regex| regex.replace_all(&joined, "\n\n").into_owned(),
        );
        let synopsis = collapsed.trim();
        if !synopsis.is_empty() {
            out.push_str(synopsis);
            out.push_str("\n\n");
        }
    }
    if let Some(alternatives) = info.select(&parse_selector(".name h2")?).next() {
        let names: Vec<String> = jsoup_text(alternatives)
            .split(';')
            .map(|name| name.trim().to_owned())
            .filter(|name| {
                !name.is_empty()
                    && title.is_none_or(|title| title.to_lowercase() != name.to_lowercase())
            })
            .collect();
        if !names.is_empty() {
            details.alt_titles.clone_from(&names);
            out.push_str("**Alternative titles:** ");
            out.push_str(&names.join(" · "));
        }
    }
    let trimmed = out.trim();
    Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
}

fn kotlin_double(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.1}")
    } else {
        value.to_string()
    }
}

fn whole_text_with_breaks(element: ElementRef<'_>) -> String {
    let mut out = String::new();
    for child in element.children() {
        match child.value() {
            Node::Text(text) => out.push_str(text.text.as_ref()),
            Node::Element(inner) if inner.name() == "br" => out.push('\n'),
            Node::Element(_) => {
                if let Some(inner) = ElementRef::wrap(child) {
                    out.push_str(&whole_text_with_breaks(inner));
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    out
}

fn parse_relative_date(text: &str, now: i64) -> i64 {
    let Some(captures) = RELATIVE_DATE_RE
        .as_ref()
        .and_then(|regex| regex.captures(text))
    else {
        return 0;
    };
    let Some(amount) = captures
        .get(1)
        .and_then(|value| value.as_str().parse::<i64>().ok())
    else {
        return 0;
    };
    let unit = captures.get(2).map_or("", |value| value.as_str());
    let Some(base) = Utc.timestamp_millis_opt(now).single() else {
        return 0;
    };
    let shifted = match unit {
        "second" => base.checked_sub_signed(TimeDelta::try_seconds(amount).unwrap_or_default()),
        "minute" => base.checked_sub_signed(TimeDelta::try_minutes(amount).unwrap_or_default()),
        "hour" => base.checked_sub_signed(TimeDelta::try_hours(amount).unwrap_or_default()),
        "day" => base.checked_sub_signed(TimeDelta::try_days(amount).unwrap_or_default()),
        "week" => base.checked_sub_signed(TimeDelta::try_weeks(amount).unwrap_or_default()),
        "month" => months_before(base, amount),
        _ => months_before(base, amount.saturating_mul(12)),
    };
    shifted.map_or(0, |date| date.timestamp_millis())
}

fn months_before(base: DateTime<Utc>, months: i64) -> Option<DateTime<Utc>> {
    let months = u32::try_from(months).ok()?;
    base.checked_sub_months(Months::new(months))
}

fn query_encode(raw: &str) -> String {
    let mut out = String::new();
    for byte in raw.bytes() {
        let character = char::from(byte);
        if byte.is_ascii_alphanumeric() || "-._~!$&'()*+,;=:@/?".contains(character) {
            out.push(character);
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn selected(filters: &[FilterChange], position: i32, options: &[(&str, &str)]) -> String {
    let state = filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    options
        .get(state)
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

fn checked_genres(filters: &[FilterChange], genres: &[Genre]) -> Vec<String> {
    let mut out = Vec::new();
    for change in filters
        .iter()
        .filter(|change| change.position == GENRE_FILTER_POSITION)
    {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        if inner.check_box_state != Some(true) {
            continue;
        }
        if let Ok(position) = usize::try_from(inner.position)
            && let Some(genre) = genres.get(position)
        {
            out.push(genre.value.clone());
        }
    }
    out
}

fn chapter_number(chapter: &SChapter) -> f32 {
    chapter
        .url
        .rsplit('/')
        .next()
        .map_or(f32::NEG_INFINITY, |tail| {
            tail.replace('-', ".")
                .parse::<f32>()
                .unwrap_or(f32::NEG_INFINITY)
        })
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw = element.text().collect::<String>();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(selector) = Selector::parse("base[href]")
        && let Some(element) = doc.select(&selector).next()
        && let Some(href) = element.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    match element.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(String::from),
        _ => String::new(),
    }
}

fn attr_or_null(base: &Url, element: ElementRef<'_>, attribute: &str) -> Option<String> {
    let value = element.attr(attribute)?;
    if value.trim().is_empty() {
        return None;
    }
    let resolved = abs_url(base, element, attribute);
    (!resolved.is_empty()).then_some(resolved)
}

fn http_url(query: &str) -> Option<Url> {
    let trimmed = query.trim();
    if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
        return None;
    }
    Url::parse(trimmed).ok()
}

#[async_trait]
impl Source for KaliScansOrg {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut filters = vec![
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUS_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Order by".to_owned(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ];
        if let Some(genres) = self.cached_genres().filter(|genres| !genres.is_empty()) {
            filters.push(Filter::Group {
                name: "Genres".to_owned(),
                filters: genres
                    .into_iter()
                    .map(|genre| Filter::CheckBox {
                        name: genre.name,
                        default: false,
                    })
                    .collect(),
            });
            return Ok(filters);
        }
        let _preload = self.load_genres().await;
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
        Ok(filters)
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(&Self::listing_url("popular", page)).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(&Self::listing_url("latest", page)).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = http_url(query) {
            return Ok(match self.get_manga_by_url(&url).await? {
                Some(manga) => MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                },
                None => MangasPage::default(),
            });
        }
        let status = selected(filters, STATUS_FILTER_POSITION, STATUS_OPTIONS);
        let sort = selected(filters, SORT_FILTER_POSITION, SORT_OPTIONS);
        let genres = checked_genres(filters, &self.cached_genres().unwrap_or_default());
        if query.trim().is_empty() && genres.is_empty() && status == "all" {
            let path = match sort.as_str() {
                "updated_at" => "latest",
                "name" => "az-list",
                _ => "popular",
            };
            return self.list(&Self::listing_url(path, page)).await;
        }
        let mut url = format!("{BASE_URL}/search?q={}", query_encode(query.trim()));
        for genre in &genres {
            url.push_str("&genre[]=");
            url.push_str(&query_encode(genre));
        }
        let _formatted = write!(
            url,
            "&status={}&sort={}&page={page}",
            query_encode(&status),
            query_encode(&sort)
        );
        self.list(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.update(&manga, &chapters).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.document(&Self::chapter_url(chapter)).await?;
        let selector = parse_selector("#chapter-images img")?;
        Ok(doc
            .select(&selector)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "src")),
                music_key: None,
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
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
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

    fn genre(name: &str, value: &str) -> Genre {
        Genre {
            name: name.to_owned(),
            value: value.to_owned(),
        }
    }

    #[test]
    fn reads_relative_dates_against_the_injected_clock() {
        let now = 1_796_577_683_156;
        assert_eq!(parse_relative_date("4 months ago", now), 1_786_036_883_156);
        assert_eq!(parse_relative_date("2 days ago", now), now - 172_800_000);
        assert_eq!(parse_relative_date("1 week ago", now), now - 604_800_000);
        assert_eq!(parse_relative_date("3 years ago", now), 1_701_883_283_156);
        assert_eq!(parse_relative_date("yesterday", now), 0);
        assert_eq!(parse_relative_date("", now), 0);
    }

    #[test]
    fn encodes_queries_like_okhttp() {
        assert_eq!(query_encode("a b"), "a%20b");
        assert_eq!(query_encode("love"), "love");
        assert_eq!(query_encode("+18"), "+18");
        assert_eq!(query_encode("a&b"), "a&b");
        assert_eq!(query_encode("ä"), "%C3%A4");
    }

    #[test]
    fn reads_status_and_genre_filter_changes() {
        let filters = [
            FilterChange {
                position: 0,
                select_state: Some(1),
                ..FilterChange::default()
            },
            FilterChange {
                position: 2,
                group_change: Some(Box::new(FilterChange {
                    position: 1,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
        ];
        let genres = [genre("+18", "18"), genre("Ação", "acao")];
        assert_eq!(
            selected(&filters, STATUS_FILTER_POSITION, STATUS_OPTIONS),
            "ongoing"
        );
        assert_eq!(selected(&[], SORT_FILTER_POSITION, SORT_OPTIONS), "views");
        assert_eq!(checked_genres(&filters, &genres), vec!["acao".to_owned()]);
    }

    #[test]
    fn sorts_chapters_by_their_url_number() {
        let chapter = |url: &str| SChapter {
            url: url.to_owned(),
            ..SChapter::default()
        };
        assert!(chapter_number(&chapter("m/525-1")) > chapter_number(&chapter("m/524-6")));
        assert_eq!(chapter_number(&chapter("m/289-95")), 289.95);
        assert_eq!(chapter_number(&chapter("m/latest")), f32::NEG_INFINITY);
    }

    #[test]
    fn collects_text_across_breaks_and_nested_elements() {
        let doc = Html::parse_document("<div class='content'>a<br><b>b</b>c</div>");
        let element = doc
            .select(&parse_selector(".content").unwrap())
            .next()
            .unwrap();
        assert_eq!(whole_text_with_breaks(element), "a\nbc");
    }

    #[test]
    fn formats_ratings_like_kotlin_doubles() {
        assert_eq!(kotlin_double(4.0), "4.0");
        assert_eq!(kotlin_double(4.25), "4.25");
    }
}
