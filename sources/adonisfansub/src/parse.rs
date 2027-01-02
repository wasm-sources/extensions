use chrono::DateTime;
use ext_common::api::{
    ExtraInfo, MangaStats, MangasPage, Page, SChapter, SManga, STATUS_COMPLETED, STATUS_DROPPED,
    STATUS_ON_HIATUS, STATUS_ONGOING, STATUS_UNKNOWN, SourceError, UpdateStrategy,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use scraper::{ElementRef, Html};
use serde_json::Map;
use url::Url;

use crate::html::{abs_url, attr_non_empty, jsoup_text, own_text, parse_selector, select_first};

pub(crate) fn parse_catalog(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_selector = parse_selector(".am-grid--catalog article")?;
    let mut mangas = Vec::new();
    for element in document.select(&card_selector) {
        mangas.push(manga_from_element(element, base)?);
    }
    let has_next_page = select_first(document, ".am-pagination a.next")?.is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn manga_from_element(element: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link_selector = parse_selector("h3 a")?;
    let img_selector = parse_selector("img")?;
    let link = element
        .select(&link_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
    let href = abs_url(base, link, "href");
    let url = Url::parse(&href).map_or_else(|_| href.clone(), |parsed| parsed.path().to_owned());
    let thumbnail_url = element
        .select(&img_selector)
        .next()
        .and_then(|img| attr_non_empty(img, "data-am-fallback"));
    Ok(SManga {
        url,
        title: Some(jsoup_text(link)),
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) fn parse_details(
    manga_url: &str,
    document: &Html,
    base: &Url,
) -> Result<SManga, SourceError> {
    let title = select_first(document, "h1")?
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let kind = select_first(document, ".am-series__cover .am-type-badge")?.map(jsoup_text);
    let alt_titles = select_first(document, ".am-series__alt-text")?
        .map(own_text)
        .filter(|text| !text.is_empty())
        .map_or_else(Vec::new, |text| {
            text.split(", ").map(str::to_owned).collect::<Vec<_>>()
        });
    let thumbnail_url = select_first(document, ".am-series__cover img")?
        .and_then(|img| attr_non_empty(img, "data-am-fallback"));
    let banner = select_first(document, ".am-series-banner__img")?
        .and_then(|img| attr_non_empty(img, "data-am-fallback"));
    let artist = join_texts(document, ".am-info-tile a[href*='?cizer=']")?;
    let author = join_texts(document, ".am-info-tile a[href*='?yazar=']")?;
    let status = parse_status(
        select_first(document, ".am-status-indicator")?
            .map(jsoup_text)
            .as_deref(),
    );
    let original_language = kind
        .as_deref()
        .and_then(comic_type_language)
        .map(str::to_owned);
    let rating = select_first(document, ".am-stat-card__item--score dd")?
        .and_then(|el| jsoup_text(el).parse::<f64>().ok())
        .and_then(|score| rating_from_scale(score, 10.0, None));
    let mut description = MarkdownDescription::default();
    if let Some(body) = select_first(document, ".am-synopsis__body")? {
        description.description_html(&body.inner_html(), base.as_str(), false);
    }
    let genre_selector = parse_selector(".am-series__genres a")?;
    let mut genres = Vec::new();
    if let Some(kind_text) = kind.filter(|text| !text.is_empty()) {
        genres.push(kind_text);
    }
    genres.extend(document.select(&genre_selector).map(jsoup_text));
    let extra_info =
        find_info_dd(document, ".am-info-tile", "Yayın Yılı")?.map_or_else(Vec::new, |value| {
            vec![ExtraInfo {
                label: "Yayın Yılı".to_owned(),
                value,
            }]
        });
    let views =
        find_info_dd(document, ".am-stat-card__item", "Okuma")?.and_then(|text| parse_count(&text));
    let followers = select_first(document, "[data-am-bookmark-count]")?
        .and_then(|el| parse_count(&jsoup_text(el)));
    Ok(SManga {
        url: manga_url.to_owned(),
        title: Some(jsoup_text(title)),
        alt_titles,
        thumbnail_url,
        banner,
        artist,
        author,
        status,
        original_language,
        rating,
        description: description.build(),
        genres,
        extra_info,
        stats: MangaStats {
            views,
            followers,
            ..Default::default()
        },
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) fn parse_chapters(document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let row_selector = parse_selector("li.am-chapter-row")?;
    let num_selector = parse_selector(".am-chapter-row__num")?;
    let sub_selector = parse_selector(".am-chapter-row__sub")?;
    let link_selector = parse_selector("a")?;
    let time_selector = parse_selector("time")?;
    let mut chapters = Vec::new();
    for row in document.select(&row_selector) {
        let label = row
            .select(&num_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter num".to_owned()))
            .map(jsoup_text)?;
        let link = row
            .select(&link_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        let href = abs_url(base, link, "href");
        let url =
            Url::parse(&href).map_or_else(|_| href.clone(), |parsed| parsed.path().to_owned());
        let name = match row.select(&sub_selector).next().map(jsoup_text) {
            Some(sub) if !sub.is_empty() => format!("{label}: {sub}"),
            _ => label.clone(),
        };
        let parsed_num = label
            .rsplit(' ')
            .next()
            .and_then(|part| part.parse::<f64>().ok());
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is f32 matching upstream double-to-float conversion"
        )]
        let chapter_number = parsed_num.map_or(-1.0_f32, |value| value as f32);
        let number = parsed_num.map(chapter_number_string);
        let date_upload = row
            .select(&time_selector)
            .next()
            .and_then(|el| el.attr("datetime"))
            .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
            .map_or(0, |dt| dt.timestamp_millis());
        chapters.push(SChapter {
            url,
            name,
            chapter_number,
            number,
            date_upload,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn parse_pages(document: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let img_selector = parse_selector(".am-page img")?;
    let mut pages = Vec::new();
    for (index, img) in document.select(&img_selector).enumerate() {
        let idx = i32::try_from(index)
            .map_err(|error| SourceError::Other(format!("page index overflow: {error}")))?;
        pages.push(Page {
            index: idx,
            url: String::new(),
            image_url: Some(abs_url(base, img, "src")),
            music_key: None,
        });
    }
    Ok(pages)
}

pub(crate) fn parse_genres(document: &Html) -> Result<Vec<(String, String)>, SourceError> {
    let chip_selector = parse_selector(".am-gchip")?;
    let input_selector = parse_selector("input")?;
    let mut genres = Vec::new();
    for chip in document.select(&chip_selector) {
        if let Some(input) = chip.select(&input_selector).next()
            && let Some(value) = input.attr("value")
        {
            genres.push((jsoup_text(chip), value.to_owned()));
        }
    }
    Ok(genres)
}

fn join_texts(document: &Html, css: &str) -> Result<Option<String>, SourceError> {
    let selector = parse_selector(css)?;
    let items: Vec<String> = document.select(&selector).map(jsoup_text).collect();
    if items.is_empty() {
        Ok(None)
    } else {
        Ok(Some(items.join(", ")))
    }
}

fn find_info_dd(
    document: &Html,
    container_css: &str,
    needle: &str,
) -> Result<Option<String>, SourceError> {
    let container_selector = parse_selector(container_css)?;
    let dd_selector = parse_selector("dd")?;
    for item in document.select(&container_selector) {
        if jsoup_text(item).contains(needle)
            && let Some(dd) = item.select(&dd_selector).next()
        {
            let text = jsoup_text(dd);
            if !text.is_empty() {
                return Ok(Some(text));
            }
        }
    }
    Ok(None)
}

fn parse_status(status: Option<&str>) -> i32 {
    match status {
        Some("Devam Ediyor") => STATUS_ONGOING,
        Some("Tamamlandı") => STATUS_COMPLETED,
        Some("Ara Verdi") => STATUS_ON_HIATUS,
        Some("Bırakıldı") => STATUS_DROPPED,
        _ => STATUS_UNKNOWN,
    }
}

fn parse_count(text: &str) -> Option<i64> {
    let cleaned = text.trim().replace(' ', "");
    if cleaned.is_empty() {
        return None;
    }
    let lower = cleaned.to_ascii_lowercase();
    let (num_str, mult) = if let Some(prefix) = lower.strip_suffix('b') {
        (prefix.replace(',', "."), 1_000_000_000.0)
    } else if let Some(prefix) = lower.strip_suffix('m') {
        (prefix.replace(',', "."), 1_000_000.0)
    } else if let Some(prefix) = lower.strip_suffix('k') {
        (prefix.replace(',', "."), 1_000.0)
    } else {
        (lower.replace(',', ""), 1.0)
    };
    let value = num_str.parse::<f64>().ok()?;
    if !value.is_finite() {
        return None;
    }
    let scaled = (value * mult).round();
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "scaled count is finite and rounded to integer"
    )]
    Some(scaled as i64)
}
