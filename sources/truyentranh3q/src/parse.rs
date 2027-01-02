use std::collections::HashSet;
use std::sync::LazyLock;

use chrono::{NaiveDate, TimeZone};
use chrono_tz::Asia::Ho_Chi_Minh;
use ext_common::api::{ContentRating, MangaStats, MangasPage, SChapter, SManga, SourceError};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::comic_type_language;
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use url::Url;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

static SERIES_PATH_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^/[^/]+$").ok());

static COUNT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(\d[\d.,]*)\s*(?:([KMB])\b)?").ok());

pub(crate) fn is_series_path(path: &str) -> bool {
    SERIES_PATH_RE
        .as_ref()
        .is_some_and(|regex| regex.is_match(path))
}

pub(crate) fn parse_genres(html: &str) -> Result<Vec<(String, String)>, SourceError> {
    let doc = Html::parse_document(html);
    let mut seen = HashSet::new();
    Ok(doc
        .select(&selector(r#"a[href*="/the-loai/"]"#)?)
        .enumerate()
        .filter_map(|(index, element)| {
            let name = element_text(element);
            (!name.is_empty() && seen.insert(name.clone())).then(|| (name, (index + 1).to_string()))
        })
        .collect())
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|error| SourceError::Other(format!("selector {css}: {error:?}")))
}

fn normalize(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn element_text(element: ElementRef<'_>) -> String {
    normalize(&element.text().collect::<String>())
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    element
        .value()
        .attr(attr)
        .and_then(|value| base.join(value).ok())
        .map_or_else(String::new, |url| url.to_string())
}

fn image_src(base: &Url, img: ElementRef<'_>) -> String {
    let data = abs_url(base, img, "data-src");
    if data.is_empty() {
        abs_url(base, img, "src")
    } else {
        data
    }
}

fn strip_origin(url: &str) -> String {
    Url::parse(url).map_or_else(|_| url.to_owned(), |parsed| parsed.path().to_owned())
}

fn select_all<'a>(scope: ElementRef<'a>, css: &str) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let sel = selector(css)?;
    Ok(scope.select(&sel).collect())
}

fn first<'a>(scope: ElementRef<'a>, css: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    let sel = selector(css)?;
    Ok(scope.select(&sel).next())
}

fn required<'a>(scope: ElementRef<'a>, css: &str) -> Result<ElementRef<'a>, SourceError> {
    first(scope, css)?.ok_or_else(|| SourceError::Other(format!("missing element {css}")))
}

pub(crate) fn parse_listing(html: &str, base: &Url) -> Result<MangasPage, SourceError> {
    let doc = Html::parse_document(html);
    let root = doc.root_element();
    let mut mangas = Vec::new();
    for element in select_all(root, "ul.list_grid.grid > li")? {
        let Some(link) = first(element, ".book_name a")? else {
            continue;
        };
        mangas.push(SManga {
            url: strip_origin(&abs_url(base, link, "href")),
            title: Some(element_text(link)),
            thumbnail_url: first(element, "img")?.map(|img| image_src(base, img)),
            ..SManga::default()
        });
    }
    let has_next_page = select_all(root, ".page_redirect a")?
        .into_iter()
        .any(|anchor| element_text(anchor).contains('›'));
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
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
        reason = "count value is finite and within i64 range"
    )]
    Some(scaled.round() as i64)
}

fn info_text(root: ElementRef<'_>, label: &str) -> Result<Option<String>, SourceError> {
    for paragraph in select_all(root, "p")? {
        if !element_text(paragraph).contains(label) {
            continue;
        }
        let mut next = paragraph.next_sibling();
        while let Some(node) = next {
            if let Some(el) = ElementRef::wrap(node) {
                if el.value().name() == "p" {
                    let text = element_text(el);
                    return Ok((!text.is_empty()).then_some(text));
                }
                break;
            }
            next = node.next_sibling();
        }
    }
    Ok(None)
}

fn description_markdown(root: ElementRef<'_>, base: &Url) -> Result<Option<String>, SourceError> {
    let mut builder = MarkdownDescription::default();
    for container in select_all(root, ".story-detail-info")? {
        if !element_text(container).contains("là website đọc truyện tranh") {
            builder.description_html(&container.inner_html(), base.as_str(), false);
            break;
        }
    }
    Ok(builder.build())
}

fn parse_status(status: Option<&str>) -> i32 {
    match status {
        None => STATUS_UNKNOWN,
        Some(text) => match text.to_lowercase().as_str() {
            "đang cập nhật" => STATUS_ONGOING,
            "hoàn thành" => STATUS_COMPLETED,
            _ => STATUS_UNKNOWN,
        },
    }
}

pub(crate) fn parse_manga_update(
    html: &str,
    base: &Url,
    url: &str,
) -> Result<(SManga, Vec<SChapter>), SourceError> {
    let doc = Html::parse_document(html);
    let root = doc.root_element();
    let title = element_text(required(root, ".book_detail .book_other h1")?);
    let genres = select_all(root, ".book_other ul.list01 a")?
        .into_iter()
        .map(element_text)
        .collect::<Vec<_>>();
    let status_text = first(root, "li.status p.col-xs-9")?.map(element_text);
    let thumbnail_url = first(root, ".book_info .book_avatar img")?.map(|img| image_src(base, img));
    let author = info_text(root, "Tác giả")?.filter(|value| value != "Đang cập nhật");
    let original_language = genres
        .iter()
        .find_map(|genre| comic_type_language(genre))
        .map(str::to_owned);
    let content_rating = genres
        .iter()
        .any(|genre| genre == "Adult")
        .then_some(ContentRating::Adults);
    let stats = MangaStats {
        views: info_text(root, "Lượt xem")?
            .as_deref()
            .and_then(parse_count),
        likes: info_text(root, "Lượt thích")?
            .as_deref()
            .and_then(parse_count),
        followers: info_text(root, "Lượt theo dõi")?
            .as_deref()
            .and_then(parse_count),
    };
    let manga = SManga {
        url: url.to_owned(),
        title: Some(title),
        author,
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        description: description_markdown(root, base)?,
        status: parse_status(status_text.as_deref()),
        thumbnail_url,
        original_language,
        content_rating,
        stats,
        initialized: true,
        ..SManga::default()
    };
    let chapters = parse_chapters(root, base)?;
    Ok((manga, chapters))
}

fn parse_chapters(root: ElementRef<'_>, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters = Vec::new();
    for element in select_all(root, ".list_chapter .works-chapter-item")? {
        let link = required(element, ".name-chap a")?;
        let date = first(element, ".time-chap")?.map(element_text);
        chapters.push(SChapter {
            url: strip_origin(&abs_url(base, link, "href")),
            name: element_text(link),
            chapter_number: -1.0,
            date_upload: parse_date(date.as_deref()),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn parse_date(raw: Option<&str>) -> i64 {
    raw.and_then(|raw| NaiveDate::parse_from_str(raw.trim(), "%d/%m/%Y").ok())
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|midnight| Ho_Chi_Minh.from_local_datetime(&midnight).earliest())
        .map_or(0, |start| start.timestamp_millis())
}

pub(crate) fn parse_chapter_form(html: &str) -> Result<(String, String), SourceError> {
    let doc = Html::parse_document(html);
    let root = doc.root_element();
    let token = required(root, "meta[name=csrf-token]")?
        .value()
        .attr("content")
        .unwrap_or_default()
        .to_owned();
    let id = required(root, ".loadchapter.btn-success")?
        .value()
        .attr("data-id")
        .unwrap_or_default()
        .to_owned();
    Ok((token, id))
}

pub(crate) fn breadcrumb_series_path(
    html: &str,
    base: &Url,
) -> Result<Option<String>, SourceError> {
    let doc = Html::parse_document(html);
    for anchor in select_all(doc.root_element(), ".breadcrumb a")? {
        let href = abs_url(base, anchor, "href");
        let Ok(url) = Url::parse(&href) else {
            continue;
        };
        let path = url.path();
        if is_series_path(path) {
            return Ok(Some(path.to_owned()));
        }
    }
    Ok(None)
}
