use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{ExtraInfo, Page, SChapter, SManga, SourceError};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{chapter_number_string, comic_type_language};
use regex::Regex;
use scraper::{ElementRef, Html};
use url::Url;

use crate::html::{abs_url, jsoup_text, parse_selector, strip_domain};

const INFO_FIELDS: [&str; 4] = ["Аниме/манга", "Цикл/Группа", "Переводчик", "Переводчики"];
const ALT_TITLES_LABEL: &str = "Другие названия";
const CHAPTER_PATTERN: &str = r"(?i)(глава\s|часть\s)([0-9]+\.?[0-9]*)";
const PAGES_MARKER: &str = "fullimg\":[";

pub(crate) fn cards(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let card_sel = parse_selector("div.content_row")?;
    let img_sel = parse_selector("img")?;
    let link_sel = parse_selector("h2 > a")?;
    doc.select(&card_sel)
        .map(|card| {
            let link = card
                .select(&link_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
            let title = card
                .value()
                .attr("title")
                .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
            Ok(SManga {
                url: strip_domain(&abs_url(base, link, "href")),
                title: Some(title.to_owned()),
                thumbnail_url: card
                    .select(&img_sel)
                    .next()
                    .map(|img| abs_url(base, img, "src")),
                ..SManga::default()
            })
        })
        .collect()
}

pub(crate) fn has_link_containing(doc: &Html, labels: &[&str]) -> Result<bool, SourceError> {
    let sel = parse_selector("a")?;
    Ok(doc.select(&sel).any(|anchor| {
        let text = jsoup_text(anchor);
        labels.iter().any(|label| text.contains(label))
    }))
}

pub(crate) fn manga_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let info = info_rows(doc)?;
    let title_sel = parse_selector("title")?;
    let page_title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing page title".to_owned()))?;
    let title = page_title.split(" »").next().unwrap_or_default().to_owned();
    let tag_sel = parse_selector(".sidetags ul a:last-child")?;
    let kind = clean_text(info.get("Тип").copied());
    let original_language = kind
        .as_deref()
        .and_then(comic_type_language)
        .map(str::to_owned);
    let mut genres: Vec<String> = kind.into_iter().collect();
    genres.extend(doc.select(&tag_sel).map(jsoup_text));
    let thumb_sel = parse_selector("img#cover")?;
    let mut markdown = MarkdownDescription::default();
    if let Some(html) = description_html(doc)? {
        markdown.description_html(&html, base.as_str(), false);
    }
    let raw_alt_titles: Vec<String> = clean_text(info.get(ALT_TITLES_LABEL).copied())
        .into_iter()
        .collect();
    markdown.alt_titles(&raw_alt_titles, ALT_TITLES_LABEL);
    for label in [
        "Аниме/манга",
        "Цикл/Группа",
        "Статус (Томов)",
        "Переводчик",
        "Переводчики",
        "Язык",
    ] {
        markdown.field(label, clean_text(info.get(label).copied()).as_deref());
    }
    let title_trimmed = title.trim();
    let alt_titles: Vec<String> = raw_alt_titles
        .into_iter()
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case(title_trimmed))
        .collect();
    let extra_info: Vec<ExtraInfo> = INFO_FIELDS
        .iter()
        .filter_map(|label| {
            clean_text(info.get(*label).copied()).map(|value| ExtraInfo {
                label: (*label).to_owned(),
                value,
            })
        })
        .collect();
    let genre = genres.join(", ");
    Ok(SManga {
        title: Some(title),
        author: clean_text(info.get("Автор").copied()),
        genre: (!genre.is_empty()).then_some(genre),
        original_language,
        description: markdown.build(),
        alt_titles,
        extra_info,
        status: parse_status(
            info.get("Загружено")
                .map(|cell| jsoup_text(*cell))
                .as_deref(),
        ),
        initialized: true,
        thumbnail_url: doc
            .select(&thumb_sel)
            .next()
            .map(|img| abs_url(base, img, "src")),
        ..SManga::default()
    })
}

fn info_rows(doc: &Html) -> Result<std::collections::HashMap<String, ElementRef<'_>>, SourceError> {
    let row_sel = parse_selector("#info_wrap .row, #info_wrap tr")?;
    let label_sel = parse_selector(".item")?;
    let value_sel = parse_selector(".item2")?;
    let mut info = std::collections::HashMap::new();
    for row in doc.select(&row_sel) {
        let (Some(label), Some(value)) =
            (row.select(&label_sel).next(), row.select(&value_sel).next())
        else {
            continue;
        };
        info.insert(jsoup_text(label), value);
    }
    Ok(info)
}

fn clean_text(cell: Option<ElementRef<'_>>) -> Option<String> {
    let text = jsoup_text(cell?).replace('\u{FEFF}', "");
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn description_html(doc: &Html) -> Result<Option<String>, SourceError> {
    let desc_sel = parse_selector("div#description")?;
    let Some(element) = doc.select(&desc_sel).next() else {
        return Ok(None);
    };
    let mut fragment = Html::parse_fragment(&element.html());
    let request_sel = parse_selector(r#"div:has(> a[href^="/description"])"#)?;
    let targets: Vec<_> = fragment
        .select(&request_sel)
        .map(|node| node.id())
        .collect();
    for id in targets {
        if let Some(mut node) = fragment.tree.get_mut(id) {
            node.detach();
        }
    }
    Ok(Some(fragment.root_element().html()))
}

pub(crate) fn parse_status(text: Option<&str>) -> i32 {
    match text {
        Some(text) if text.contains("перевод завершен") => 2,
        Some(text) if text.contains("перевод продолжается") => 1,
        _ => 0,
    }
}

pub(crate) fn chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let row_sel = parse_selector("table.table_cha tr")?;
    doc.select(&row_sel)
        .filter(|row| sibling_index(*row) > 1)
        .map(|row| chapter_from(row, base))
        .collect()
}

fn sibling_index(row: ElementRef<'_>) -> usize {
    row.prev_siblings()
        .filter(|node| node.value().is_element())
        .count()
}

fn chapter_from(row: ElementRef<'_>, base: &Url) -> Result<SChapter, SourceError> {
    let anchor_sel = parse_selector("a")?;
    let date_sel = parse_selector("div.date")?;
    let anchor = row
        .select(&anchor_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
    let name = jsoup_text(anchor);
    let date = row.select(&date_sel).next().map(jsoup_text);
    let parsed = chapter_number(&name);
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "SChapter.chapter_number is f32 for pre-1.7 compatibility"
    )]
    let chapter_number = parsed.map_or(-1.0, |value| value as f32);
    let number = Some(chapter_number_string(parsed.unwrap_or(f64::NAN)));
    Ok(SChapter {
        url: strip_domain(&abs_url(base, anchor, "href")),
        chapter_number,
        number,
        date_upload: parse_date(date.as_deref()),
        name,
        ..SChapter::default()
    })
}

fn chapter_number(name: &str) -> Option<f64> {
    let Ok(regex) = Regex::new(CHAPTER_PATTERN) else {
        return None;
    };
    regex
        .captures(name)
        .and_then(|captures| captures.get(2))
        .and_then(|number| number.as_str().parse::<f64>().ok())
}

fn parse_date(text: Option<&str>) -> i64 {
    text.and_then(|text| NaiveDate::parse_from_str(text, "%Y-%m-%d").ok())
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|midnight| Local.from_local_datetime(&midnight).earliest())
        .map_or(0, |local| local.timestamp_millis())
}

pub(crate) fn pages(body: &str) -> Result<Vec<Page>, SourceError> {
    let begin = body
        .find(PAGES_MARKER)
        .map(|index| index + PAGES_MARKER.len())
        .ok_or_else(|| SourceError::Other("missing page list".to_owned()))?;
    let end = body[begin..]
        .find(",]")
        .map(|index| index + begin)
        .ok_or_else(|| SourceError::Other("unterminated page list".to_owned()))?;
    let urls = body[begin..end].replace('"', "");
    Ok(urls
        .split(',')
        .enumerate()
        .map(|(index, url)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(url.to_owned()),
            music_key: None,
        })
        .collect())
}
