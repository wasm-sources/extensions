use chrono::{FixedOffset, NaiveDateTime, TimeZone};
use ext_common::api::{Page, SChapter, SManga, SourceError, UpdateStrategy};
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::Map;
use url::Url;

use crate::dto::MangaDto;

const JAKARTA_OFFSET_SECONDS: i32 = 7 * 3600;
const DATE_FORMAT: &str = "%Y-%m-%d %H:%M:%S";
const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Clone)]
pub(crate) struct Genre {
    pub name: String,
    pub value: String,
}

pub(crate) fn doc_base(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    let base_sel = sel("base[href]")?;
    if let Some(base_el) = doc.select(&base_sel).next()
        && let Some(href) = base_el.value().attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

pub(crate) fn to_manga(dto: &MangaDto) -> SManga {
    SManga {
        url: dto.slug.clone(),
        title: Some(dto.title.clone()),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: STATUS_UNKNOWN,
        thumbnail_url: dto.cover.clone(),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

pub(crate) fn parse_details(doc: &Html, base: &Url, slug: &str) -> Result<SManga, SourceError> {
    let title = first_el(doc, "h1")?
        .map(text_of)
        .ok_or_else(|| SourceError::Other("missing h1".to_owned()))?;
    let thumbnail_url = first_el(doc, ".detail-poster img")?.map(|img| abs_attr(base, img, "src"));
    let author = stat_value(doc, "Author")?;
    let artist = stat_value(doc, "Artist")?;
    let mut genres = texts(doc, ".detail-rating-line a")?;
    genres.extend(stat_value(doc, "Type")?);
    let status = status_code(
        stat_value(doc, "Status")?
            .map(|status| status.to_lowercase())
            .as_deref(),
    );
    Ok(SManga {
        url: slug.to_owned(),
        title: Some(title),
        artist,
        author,
        description: Some(description(doc)?),
        genre: Some(genres.join(", ")),
        status,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let rows = sel("a.chapter-row")?;
    let name_sel = sel("strong")?;
    let time_sel = sel("time")?;
    let mut chapters = Vec::new();
    for row in doc.select(&rows) {
        let name = row
            .select(&name_sel)
            .next()
            .map(text_of)
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        let datetime = row
            .select(&time_sel)
            .next()
            .and_then(|time| time.value().attr("datetime"));
        chapters.push(SChapter {
            url: path_without_domain(&abs_attr(base, row, "href")),
            name,
            date_upload: jakarta_millis(datetime),
            chapter_number: -1.0,
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let img_sel = sel("img[data-reader-image]")?;
    Ok(doc
        .select(&img_sel)
        .enumerate()
        .map(|(index, img)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_attr(base, img, "src")),
            music_key: None,
        })
        .collect())
}

pub(crate) fn parse_genres(doc: &Html) -> Result<Vec<Genre>, SourceError> {
    let option_sel = sel("select[data-genre-select] option")?;
    Ok(doc
        .select(&option_sel)
        .filter_map(|option| {
            let value = option.value().attr("value")?;
            (!value.is_empty()).then(|| Genre {
                name: strip_count_suffix(&text_of(option)).to_owned(),
                value: value.to_owned(),
            })
        })
        .collect())
}

pub(crate) fn jakarta_millis(value: Option<&str>) -> i64 {
    let Some(value) = value else {
        return 0;
    };
    let Ok(naive) = NaiveDateTime::parse_from_str(value, DATE_FORMAT) else {
        return 0;
    };
    FixedOffset::east_opt(JAKARTA_OFFSET_SECONDS)
        .and_then(|offset| offset.from_local_datetime(&naive).single())
        .map_or(0, |time| time.timestamp_millis())
}

pub(crate) fn strip_count_suffix(text: &str) -> &str {
    let Some(inner) = text.strip_suffix(')') else {
        return text;
    };
    let Some(open) = inner.rfind('(') else {
        return text;
    };
    let digits = &inner[open + 1..];
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return text;
    }
    inner[..open].trim_end()
}

pub(crate) fn path_without_domain(absolute: &str) -> String {
    let Ok(url) = Url::parse(absolute) else {
        return absolute.to_owned();
    };
    let mut out = url.path().to_owned();
    if let Some(query) = url.query() {
        out.push('?');
        out.push_str(query);
    }
    if let Some(fragment) = url.fragment() {
        out.push('#');
        out.push_str(fragment);
    }
    out
}

fn description(doc: &Html) -> Result<String, SourceError> {
    let mut out = String::new();
    if let Some(synopsis) = first_el(doc, ".synopsis-box p")? {
        out.push_str(&text_of(synopsis));
    }
    if let Some(alt) = first_el(doc, ".detail-alt-title")? {
        let own = own_text(alt);
        if !own.is_empty() {
            out.push_str("\n\nAlternative Name: ");
            out.push_str(&own);
        }
    }
    Ok(out.trim().to_owned())
}

fn stat_value(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let div_sel = sel(".detail-stat-grid div")?;
    for div in doc.select(&div_sel) {
        let children = || div.children().filter_map(ElementRef::wrap);
        let labelled = children().any(|child| {
            child.value().name() == "span"
                && own_text(child)
                    .to_lowercase()
                    .contains(&label.to_lowercase())
        });
        if !labelled {
            continue;
        }
        if let Some(strong) = children().find(|child| child.value().name() == "strong") {
            return Ok(non_empty(text_of(strong)));
        }
    }
    Ok(None)
}

fn status_code(status: Option<&str>) -> i32 {
    match status {
        Some("ongoing") => STATUS_ONGOING,
        Some("completed") => STATUS_COMPLETED,
        Some("hiatus") => STATUS_ON_HIATUS,
        _ => STATUS_UNKNOWN,
    }
}

fn sel(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn first_el<'a>(doc: &'a Html, css: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    Ok(doc.select(&sel(css)?).next())
}

fn texts(doc: &Html, css: &str) -> Result<Vec<String>, SourceError> {
    Ok(doc.select(&sel(css)?).map(text_of).collect())
}

fn non_empty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

fn normalize(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn text_of(el: ElementRef<'_>) -> String {
    normalize(&el.text().collect::<String>())
}

fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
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
    normalize(&raw)
}

fn abs_attr(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    el.value()
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| base.join(value).ok())
        .map_or_else(String::new, |url| url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jakarta_dates_are_seven_hours_ahead_of_utc() {
        assert_eq!(
            jakarta_millis(Some("2024-01-02 07:00:00")),
            1_704_153_600_000
        );
        assert_eq!(jakarta_millis(Some("2024-01-02")), 0);
        assert_eq!(jakarta_millis(None), 0);
    }

    #[test]
    fn genre_count_suffix_is_removed() {
        assert_eq!(strip_count_suffix("Action (12)"), "Action");
        assert_eq!(strip_count_suffix("Mature (x)"), "Mature (x)");
        assert_eq!(strip_count_suffix("Plain"), "Plain");
    }

    #[test]
    fn chapter_urls_keep_path_query_and_fragment() {
        assert_eq!(
            path_without_domain("https://omicaso.org/baca/slug-1/?x=1#top"),
            "/baca/slug-1/?x=1#top"
        );
        assert_eq!(path_without_domain(""), "");
    }
}
