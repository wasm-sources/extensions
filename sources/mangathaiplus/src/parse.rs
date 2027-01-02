use chrono::DateTime;
use ext_common::api::{
    SChapter, SManga, STATUS_COMPLETED, STATUS_ONGOING, STATUS_UNKNOWN, SourceError,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::{Map, Value};
use url::Url;

pub(crate) const MANGA_SLUG: &str = "mangaSlug";

pub(crate) fn parse_selector(query: &str) -> Result<Selector, SourceError> {
    Selector::parse(query).map_err(|error| SourceError::Other(error.to_string()))
}

pub(crate) fn clean_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn own_text(element: ElementRef<'_>) -> String {
    element
        .children()
        .filter_map(|node| {
            if let Node::Text(text) = node.value() {
                Some(text.text.as_ref())
            } else {
                None
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn slug_from_path(raw: &str) -> String {
    let trimmed = raw.strip_suffix('/').unwrap_or(raw);
    trimmed.rsplit('/').next().unwrap_or(trimmed).to_owned()
}

pub(crate) fn abs_url(base: &Url, raw: &str) -> Option<String> {
    base.join(raw.trim()).ok().map(String::from)
}

pub(crate) fn parse_card(card: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link_sel = parse_selector("h3 a")?;
    let img_sel = parse_selector("img")?;
    let link = card
        .select(&link_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing card link".to_owned()))?;
    let href = link
        .attr("href")
        .ok_or_else(|| SourceError::Other("missing card href".to_owned()))?;
    let img = card
        .select(&img_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing card img".to_owned()))?;
    let src = img
        .attr("src")
        .and_then(|value| abs_url(base, value))
        .ok_or_else(|| SourceError::Other("missing card img src".to_owned()))?;
    Ok(SManga {
        url: slug_from_path(href),
        title: Some(clean_text(link)),
        thumbnail_url: Some(src),
        ..Default::default()
    })
}

pub(crate) fn parse_manga_details(
    document: &Html,
    base: &Url,
    slug: &str,
) -> Result<SManga, SourceError> {
    let info_sel = parse_selector(".info-col")?;
    let info = document
        .select(&info_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing .info-col".to_owned()))?;
    let type_sel = parse_selector("a[href^=\"/type/\"]")?;
    let type_link = info
        .select(&type_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing type link".to_owned()))?;
    let h1_sel = parse_selector("h1")?;
    let title = info
        .select(&h1_sel)
        .next()
        .map(own_text)
        .ok_or_else(|| SourceError::Other("missing h1".to_owned()))?;

    let alt_sel = parse_selector(".alt-title")?;
    let alt_titles: Vec<String> = info.select(&alt_sel).next().map_or_default(|el| {
        let text = clean_text(el);
        let stripped = text
            .strip_prefix('(')
            .and_then(|rest| rest.strip_suffix(')'))
            .unwrap_or(&text);
        stripped.split(" / ").map(str::to_owned).collect::<Vec<_>>()
    });

    let cover_sel = parse_selector(".cover-col img")?;
    let thumbnail_url = document
        .select(&cover_sel)
        .next()
        .and_then(|img| img.attr("src"))
        .and_then(|src| abs_url(base, src));

    let artist = parse_byline(info, "นักวาด")?;
    let author = parse_byline(info, "ผู้แต่ง")?;

    let status_sel = parse_selector(".status")?;
    let status = match info.select(&status_sel).next().map(clean_text).as_deref() {
        Some("รอตอนถัดไป") => STATUS_ONGOING,
        Some("จบแล้ว") => STATUS_COMPLETED,
        _ => STATUS_UNKNOWN,
    };

    let type_slug = type_link.attr("href").map_or_default(slug_from_path);
    let original_language = comic_type_language(&type_slug).map(str::to_owned);

    let rating_sel = parse_selector(".rating")?;
    let rating = info
        .select(&rating_sel)
        .next()
        .map(clean_text)
        .and_then(|text| {
            text.strip_prefix('★')
                .unwrap_or(&text)
                .trim()
                .parse::<f64>()
                .ok()
        })
        .and_then(|value| rating_from_scale(value, 10.0, None));

    let synopsis_sel = parse_selector(".synopsis")?;
    let mut desc_builder = MarkdownDescription::default();
    if let Some(synopsis) = info.select(&synopsis_sel).next() {
        desc_builder.description_html(&synopsis.html(), base.as_str(), false);
    }

    let genre_sel = parse_selector(".genre")?;
    let mut genres = vec![clean_text(type_link)];
    genres.extend(info.select(&genre_sel).map(clean_text));

    Ok(SManga {
        url: slug.to_owned(),
        title: Some(title),
        thumbnail_url,
        artist,
        author,
        description: desc_builder.build(),
        status,
        initialized: true,
        alt_titles,
        original_language,
        rating,
        genres,
        ..Default::default()
    })
}

fn parse_byline(info: ElementRef<'_>, label: &str) -> Result<Option<String>, SourceError> {
    let sel = parse_selector(".byline > span")?;
    Ok(info
        .select(&sel)
        .find(|span| clean_text(*span).contains(label))
        .map(own_text)
        .filter(|text| !text.is_empty() && text != "ไม่ระบุ"))
}

pub(crate) fn parse_chapter_list(
    document: &Html,
    slug: &str,
) -> Result<Vec<SChapter>, SourceError> {
    let li_sel = parse_selector("#chapter-list li")?;
    let a_sel = parse_selector("a")?;
    let name_sel = parse_selector(".ch-name")?;
    let time_sel = parse_selector("time")?;
    let mut chapters = Vec::new();
    for li in document.select(&li_sel) {
        let Some(anchor) = li.select(&a_sel).next() else {
            continue;
        };
        let Some(href) = anchor.attr("href") else {
            continue;
        };
        let Some(chapter_name_node) = li.select(&name_sel).next() else {
            continue;
        };
        let parsed_num = li
            .attr("data-number")
            .and_then(|val| val.parse::<f64>().ok())
            .unwrap_or(f64::NAN);
        let date_upload = li
            .select(&time_sel)
            .next()
            .and_then(|t| t.attr("datetime"))
            .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
            .map_or(0, |dt| dt.timestamp_millis());
        let mut memo = Map::new();
        memo.insert(MANGA_SLUG.to_owned(), Value::String(slug.to_owned()));
        chapters.push(SChapter {
            url: slug_from_path(href),
            name: clean_text(chapter_name_node),
            chapter_number: if parsed_num.is_finite() {
                f64_to_f32(parsed_num)
            } else {
                -1.0
            },
            date_upload,
            memo,
            number: Some(chapter_number_string(parsed_num)),
            ..Default::default()
        });
    }
    Ok(chapters)
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "chapter numbers fit within f32 precision"
)]
const fn f64_to_f32(value: f64) -> f32 {
    value as f32
}
