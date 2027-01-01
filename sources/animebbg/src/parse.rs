use std::collections::HashMap;
use std::sync::LazyLock;

use ext_common::api::{MangasPage, SChapter, SManga, SourceError};
use regex::Regex;
use scraper::{Html, Selector};
use serde_json::Map;

use crate::html::{abs_url, closest, jsoup_text, own_text, parse_selector, strip_domain};
use crate::markdown::{Builder, element_to_markdown};

const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

static CHAPTER_NUMBER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\d+(?:\.\d+)?").ok());

fn row_selector() -> Result<Selector, SourceError> {
    parse_selector(".abbgBib-row, .search-comic")
}

pub(crate) fn has_next_page(doc: &Html) -> Result<bool, SourceError> {
    Ok(doc
        .select(&parse_selector("a.pageNav-jump--next")?)
        .next()
        .is_some())
}

pub(crate) fn parse_list(doc: &Html, base: &str) -> Result<MangasPage, SourceError> {
    let link_selector = parse_selector("a.abbgBib-row-link, a.search-comic-link")?;
    let image_selector = parse_selector("img")?;
    let row = row_selector()?;

    let mut mangas = Vec::new();
    for link in doc.select(&link_selector) {
        let thumbnail_url = closest(link, &row)
            .and_then(|row| row.select(&image_selector).next())
            .map(|image| abs_url(base, image, "src"));
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(link)),
            thumbnail_url,
            ..SManga::default()
        });
    }

    Ok(MangasPage {
        mangas,
        has_next_page: has_next_page(doc)?,
    })
}

fn credits(doc: &Html) -> Result<HashMap<String, String>, SourceError> {
    let pair_selector = parse_selector(".abbgFicha-author .abbgCredit-pair")?;
    let label_selector = parse_selector(".u-muted")?;
    let link_selector = parse_selector("a")?;

    let mut credits = HashMap::new();
    for pair in doc.select(&pair_selector) {
        let label = pair
            .select(&label_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing credit label".to_owned()))?;
        let label = jsoup_text(label);
        let label = label
            .strip_prefix('·')
            .unwrap_or(&label)
            .trim()
            .trim_end_matches(':')
            .to_owned();
        let value = pair
            .select(&link_selector)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", ");
        credits.insert(label, value);
    }
    Ok(credits)
}

fn status(doc: &Html) -> Result<i32, SourceError> {
    let selector = parse_selector(".abbgFicha-badges .abbgChip--status")?;
    let classes: Vec<String> = doc.select(&selector).next().map_or_else(Vec::new, |chip| {
        chip.value().classes().map(str::to_owned).collect()
    });
    Ok(
        match classes.iter().find(|class| class.starts_with("is-")) {
            Some(class) if class == "is-ongoing" => STATUS_ONGOING,
            Some(class) if class == "is-completed" => STATUS_COMPLETED,
            Some(class) if class == "is-hiatus" => STATUS_ON_HIATUS,
            Some(class) if class == "is-cancelled" => STATUS_CANCELLED,
            _ => 0,
        },
    )
}

fn rating(doc: &Html) -> Result<Option<f64>, SourceError> {
    let item_selector = parse_selector(".abbgStats-item")?;
    let label_selector = parse_selector(".abbgStats-lbl")?;
    let number_selector = parse_selector(".abbgStats-num")?;
    let item = doc.select(&item_selector).find(|item| {
        item.select(&label_selector)
            .next()
            .is_some_and(|label| jsoup_text(label) == "Valoración")
    });
    let Some(item) = item else {
        return Ok(None);
    };
    let number = item
        .select(&number_selector)
        .next()
        .map(|number| jsoup_text(number).replace(',', "."));
    Ok(number
        .and_then(|number| number.parse::<f64>().ok())
        .filter(|value| *value > 0.0))
}

pub(crate) fn parse_details(
    doc: &Html,
    base: &str,
    manga_url: &str,
) -> Result<SManga, SourceError> {
    let title_selector = parse_selector("h1.abbgFicha-title")?;
    let title = doc
        .select(&title_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;

    let credits = credits(doc)?;
    let author = credits
        .get("Guionista")
        .or_else(|| credits.get("Autor"))
        .cloned();
    let artist = credits.get("Dibujante").cloned();

    let flag_selector = parse_selector(".abbgFicha-badges .abbgFlagWrap")?;
    let chip_selector = parse_selector(".abbgFicha-badges .abbgChip:not(.abbgChip--status)")?;
    let link_selector = parse_selector(".abbgFicha-chips a")?;
    let mut genres: Vec<String> = Vec::new();
    for genre in doc
        .select(&flag_selector)
        .next()
        .and_then(|flag| flag.attr("title"))
        .map(str::to_owned)
        .into_iter()
        .chain(doc.select(&chip_selector).map(jsoup_text))
        .chain(doc.select(&link_selector).map(jsoup_text))
    {
        if !genre.trim().is_empty() && !genres.contains(&genre) {
            genres.push(genre);
        }
    }
    let genre = if genres.is_empty() {
        None
    } else {
        Some(genres.join(", "))
    };

    let synopsis_selector = parse_selector(".abbgFicha-synopsis .bbWrapper")?;
    let alt_selector = parse_selector(".abbgFicha-heroSub span")?;
    let alt_titles: Vec<String> = doc.select(&alt_selector).map(jsoup_text).collect();
    let mut description = Builder::new();
    description.rating(rating(doc)?, 5);
    description.description(
        doc.select(&synopsis_selector)
            .next()
            .map(|synopsis| element_to_markdown(synopsis, base)),
    );
    description.alt_titles(&alt_titles);

    let cover_selector = parse_selector(".abbgFicha-cover img")?;
    let thumbnail_url = doc
        .select(&cover_selector)
        .next()
        .map(|image| abs_url(base, image, "src"));

    Ok(SManga {
        url: manga_url.to_owned(),
        title: Some(jsoup_text(title)),
        author,
        artist,
        genres,
        alt_titles,
        rating: rating(doc)?
            .and_then(|score| ext_common::metadata::rating_from_scale(score, 5.0, None)),
        genre,
        description: description.build(),
        status: status(doc)?,
        thumbnail_url,
        ..SManga::default()
    })
}

pub(crate) fn parse_chapters(doc: &Html, base: &str) -> Result<Vec<SChapter>, SourceError> {
    let row_selector = parse_selector("li.abbgChRow")?;
    let link_selector = parse_selector("a.abbgChRow-link")?;
    let number_selector = parse_selector(".abbgChRow-num")?;
    let title_selector = parse_selector(".abbgChRow-title")?;
    let time_selector = parse_selector("time.abbgChRow-time")?;
    let group_selector = parse_selector(r#".abbgChRow-secondary a[href*="/grupos/"]"#)?;

    let mut chapters = Vec::new();
    for row in doc.select(&row_selector) {
        let link = row
            .select(&link_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        let number = row
            .select(&number_selector)
            .next()
            .map(own_text)
            .ok_or_else(|| SourceError::Other("missing chapter number".to_owned()))?;
        let chapter_title = row
            .select(&title_selector)
            .next()
            .map(own_text)
            .filter(|title| !title.is_empty());
        let name =
            chapter_title.map_or_else(|| number.clone(), |title| format!("{number}: {title}"));
        let token = CHAPTER_NUMBER
            .as_ref()
            .and_then(|regex| regex.find(&number))
            .map(|found| found.as_str());
        let chapter_number = token
            .and_then(|text| text.parse::<f32>().ok())
            .unwrap_or(-1.0);
        let date_upload = row
            .select(&time_selector)
            .next()
            .and_then(|time| time.attr("datetime"))
            .and_then(parse_iso)
            .unwrap_or(0);
        let scanlator = row
            .select(&group_selector)
            .next()
            .map(jsoup_text)
            .filter(|text| !text.is_empty());
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name,
            number: Some(ext_common::metadata::chapter_number_string(
                token.and_then(|text| text.parse().ok()).unwrap_or(f64::NAN),
            )),
            scanlators: scanlator.iter().cloned().collect(),
            chapter_number,
            scanlator,
            date_upload,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn parse_iso(value: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value.trim())
        .ok()
        .map(|moment| moment.timestamp_millis())
}

pub(crate) fn parse_pages(doc: &Html, base: &str) -> Result<Vec<String>, SourceError> {
    let selector = parse_selector("img.abbgReader-img")?;
    Ok(doc
        .select(&selector)
        .map(|image| abs_url(base, image, "src"))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_dates_keep_their_offset() {
        assert_eq!(
            parse_iso("2026-12-05T12:52:44-06:00"),
            Some(1_796_496_764_000)
        );
        assert_eq!(parse_iso("not a date"), None);
    }

    #[test]
    fn chapter_numbers_come_from_the_first_number() {
        let regex = CHAPTER_NUMBER.as_ref().unwrap();
        assert_eq!(
            regex.find("Cap. 50").map(|found| found.as_str()),
            Some("50")
        );
        assert_eq!(
            regex.find("Cap. 12.5").map(|found| found.as_str()),
            Some("12.5")
        );
    }
}
