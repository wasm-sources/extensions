use std::collections::{HashMap, HashSet};

use ext_common::api::{SChapter, SManga, SourceError, UpdateStrategy};
use ext_common::markdown::MarkdownDescription;
use scraper::{ElementRef, Html};
use serde::Deserialize;
use serde_json::{Map, Value};
use url::Url;

use crate::filters::{FilterData, FilterOption};
use crate::html::{absolute, first_text, jsoup_text, largest_image, own_text, selector};

#[derive(Deserialize)]
pub(crate) struct ChapterDateDto {
    pub id: i64,
    pub date_gmt: String,
}

pub(crate) struct SeriesCard {
    pub slug: String,
    pub name: String,
    pub title: String,
    pub search: String,
    pub genres: Vec<String>,
    pub tags: Vec<String>,
    pub status: String,
    pub authors: Vec<String>,
    pub artists: Vec<String>,
    pub views: i64,
    pub updated: i64,
    pub rating: f64,
    pub ratings: i64,
    pub thumbnail: Option<String>,
}

impl SeriesCard {
    pub(crate) fn into_smanga(self) -> SManga {
        SManga {
            url: self.slug,
            title: Some(self.name),
            thumbnail_url: self.thumbnail,
            author: None,
            artist: None,
            description: None,
            genre: None,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

pub(crate) fn series_cards(document: &Html, base: &Url) -> Result<Vec<SeriesCard>, SourceError> {
    let cards = selector("a.s-card[data-type=manga]")?;
    Ok(document
        .select(&cards)
        .filter_map(|card| series_card(card, base))
        .collect())
}

fn series_card(card: ElementRef<'_>, base: &Url) -> Option<SeriesCard> {
    let href = card.value().attr("href")?;
    let slug = base.join(href).ok()?.path_segments()?.nth(1)?.to_owned();
    let name = first_text(card, ".name").ok()??;
    let cover = selector(".cover img").ok()?;
    let thumbnail = card
        .select(&cover)
        .next()
        .and_then(|image| largest_image(image, base));
    let attr = |key: &str| card.value().attr(key).unwrap_or_default();
    Some(SeriesCard {
        slug,
        name,
        title: attr("data-title").to_owned(),
        search: attr("data-search").to_owned(),
        genres: slug_list(attr("data-genres")),
        tags: slug_list(attr("data-tags")),
        status: attr("data-status").to_owned(),
        authors: slug_list(attr("data-author")),
        artists: slug_list(attr("data-artist")),
        views: attr("data-views").parse().unwrap_or(0),
        updated: attr("data-updated").parse().unwrap_or(0),
        rating: attr("data-rating").parse().unwrap_or(0.0),
        ratings: attr("data-ratings").parse().unwrap_or(0),
        thumbnail,
    })
}

fn slug_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .filter(|slug| !slug.is_empty())
        .map(str::to_owned)
        .collect()
}

pub(crate) fn filter_data(
    document: &Html,
    cards: &[SeriesCard],
) -> Result<FilterData, SourceError> {
    let genre_chips: Vec<ElementRef<'_>> = document
        .select(&selector(".filters [data-chips=genre]")?)
        .collect();
    let genre_button = selector("button[data-genre]")?;
    let genres = genre_chips
        .first()
        .map_or_else(Vec::new, |chip| genre_options(*chip, &genre_button));
    let demographics = genre_chips
        .iter()
        .skip(1)
        .flat_map(|chip| genre_options(*chip, &genre_button))
        .collect();
    let tags = document
        .select(&selector(".filters [data-chips=tag] button[data-tag]")?)
        .map(|button| option(attr(button, "data-label"), attr(button, "data-tag")))
        .collect();
    let statuses = document
        .select(&selector(".filters button[data-status]")?)
        .map(|button| option(attr(button, "data-label"), attr(button, "data-status")))
        .collect();
    let authors = creator_options(document, "#f-author")?;
    let artists = creator_options(document, "#f-artist")?;
    Ok(FilterData {
        genres: keep_used(genres, cards.iter().flat_map(|card| card.genres.iter())),
        demographics: keep_used(
            demographics,
            cards.iter().flat_map(|card| card.genres.iter()),
        ),
        tags: keep_used(tags, cards.iter().flat_map(|card| card.tags.iter())),
        statuses: keep_used(statuses, cards.iter().map(|card| &card.status)),
        authors: keep_used(authors, cards.iter().flat_map(|card| card.authors.iter())),
        artists: keep_used(artists, cards.iter().flat_map(|card| card.artists.iter())),
    })
}

fn genre_options(chip: ElementRef<'_>, button: &scraper::Selector) -> Vec<FilterOption> {
    chip.select(button)
        .map(|button| option(&own_text(button), attr(button, "data-genre")))
        .collect()
}

fn creator_options(document: &Html, id: &str) -> Result<Vec<FilterOption>, SourceError> {
    let css = format!(".filters select{id} option");
    Ok(document
        .select(&selector(&css)?)
        .filter(|option_el| !attr(*option_el, "value").is_empty())
        .map(|option_el| {
            option(
                &strip_count(&jsoup_text(option_el)),
                attr(option_el, "value"),
            )
        })
        .collect())
}

fn attr<'a>(element: ElementRef<'a>, key: &str) -> &'a str {
    element.value().attr(key).unwrap_or_default()
}

fn option(name: &str, slug: &str) -> FilterOption {
    FilterOption {
        name: name.to_owned(),
        slug: slug.to_owned(),
    }
}

fn keep_used<'a>(
    options: Vec<FilterOption>,
    used: impl Iterator<Item = &'a String>,
) -> Vec<FilterOption> {
    let used: HashSet<&str> = used.map(String::as_str).collect();
    options
        .into_iter()
        .filter(|option| used.contains(option.slug.as_str()))
        .collect()
}

fn strip_count(text: &str) -> String {
    let trimmed = text.trim_end();
    let count = trimmed
        .strip_suffix(')')
        .and_then(|head| head.rfind('(').map(|open| (open, &head[open + 1..])));
    match count {
        Some((open, digits))
            if !digits.is_empty() && digits.chars().all(|character| character.is_ascii_digit()) =>
        {
            trimmed[..open].trim_end().to_owned()
        }
        _ => trimmed.to_owned(),
    }
}

pub(crate) fn details(slug: &str, document: &Html, base: &Url) -> Result<SManga, SourceError> {
    let info = document
        .select(&selector(".series-info")?)
        .next()
        .ok_or_else(|| SourceError::Other("series page has no series info".to_owned()))?;
    let title = first_text(info, "h1")?;
    let facts = facts(document)?;
    let thumbnail = document
        .select(&selector(".series-cover img")?)
        .next()
        .and_then(|image| largest_image(image, base));
    let mut genres: Vec<String> = facts.get("Type").cloned().into_iter().collect();
    genres.extend(info.select(&selector(".tag-row a")?).map(jsoup_text));
    let status = match facts.get("Status").map(String::as_str) {
        Some("Ongoing" | "Translating") => 1,
        Some("Completed") => 2,
        _ => 0,
    };
    Ok(SManga {
        url: slug.to_owned(),
        title,
        thumbnail_url: thumbnail,
        author: facts.get("Author").cloned(),
        artist: facts.get("Illustrator").cloned(),
        description: description(info, base)?,
        genre: non_empty(&genres.join(", ")),
        status,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

fn non_empty(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_owned())
}

fn facts(document: &Html) -> Result<HashMap<String, String>, SourceError> {
    let rows = selector(".series-side dl.facts > div")?;
    let term = selector("dt")?;
    let definition = selector("dd")?;
    let mut facts: HashMap<String, String> = HashMap::new();
    for row in document.select(&rows) {
        let (Some(label), Some(value)) = (row.select(&term).next(), row.select(&definition).next())
        else {
            continue;
        };
        facts.insert(jsoup_text(label), jsoup_text(value));
    }
    facts.retain(|_, value| value != "—");
    Ok(facts)
}

fn description(info: ElementRef<'_>, base: &Url) -> Result<Option<String>, SourceError> {
    let rating = rating_line(info)?;
    let mut markdown = MarkdownDescription::default();
    if let Some(synopsis) = info.select(&selector("#synopsis .text")?).next() {
        markdown.description_html(&synopsis.html(), base.as_str(), false);
    }
    let alt_titles: Vec<String> = info
        .select(&selector(".aka div span")?)
        .map(jsoup_text)
        .collect();
    markdown.alt_titles(&alt_titles, "Alternative Names");
    let body = markdown.build();
    let sections: Vec<String> = rating.into_iter().chain(body).collect();
    Ok((!sections.is_empty()).then(|| sections.join("\n\n")))
}

fn rating_line(info: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    let average = first_text(info, "#rate-avg")?
        .and_then(|text| text.parse::<f64>().ok())
        .filter(|rating| rating.is_finite());
    let votes = first_text(info, "#rate-count")?
        .map(|text| text.trim_matches(|c| c == '(' || c == ')').to_owned())
        .and_then(|text| text.parse::<i64>().ok());
    Ok(average.map(|rating| match votes {
        Some(votes) => format!(
            "{} {} ({votes})",
            rating_stars(rating, 5.0),
            rating_number(rating)
        ),
        None => format!("{} {}", rating_stars(rating, 5.0), rating_number(rating)),
    }))
}

fn rating_number(rating: f64) -> String {
    let text = format!("{rating:.2}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn rating_stars(rating: f64, max: f64) -> String {
    let scaled = (rating * 10.0 / max - 0.5).ceil();
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "the value is clamped to 0..=10 right after"
    )]
    let halves = (scaled as i32).clamp(0, 10);
    let full = usize::try_from(halves / 2).unwrap_or(0);
    let half = usize::try_from(halves % 2).unwrap_or(0);
    let empty = usize::try_from(5 - (halves + 1) / 2).unwrap_or(0);
    format!(
        "{}{}{}",
        "★".repeat(full),
        "✬".repeat(half),
        "☆".repeat(empty)
    )
}

pub(crate) struct ChapterRow {
    pub id: String,
    pub name: String,
    pub chapter_number: f32,
}

pub(crate) fn series_page(
    slug: &str,
    body: &str,
    base: &Url,
    with_chapters: bool,
) -> Result<(SManga, Option<Vec<ChapterRow>>), SourceError> {
    let document = Html::parse_document(body);
    let details = details(slug, &document, base)?;
    let rows = with_chapters.then(|| chapter_rows(&document)).transpose()?;
    Ok((details, rows))
}

fn chapter_rows(document: &Html) -> Result<Vec<ChapterRow>, SourceError> {
    document
        .select(&selector("#vols li[data-id]")?)
        .map(chapter_row)
        .collect()
}

pub(crate) fn chapter_ids(rows: &[ChapterRow]) -> Vec<String> {
    rows.iter().map(|row| row.id.clone()).collect()
}

pub(crate) fn chapters(
    slug: &str,
    rows: Vec<ChapterRow>,
    dates: &HashMap<String, i64>,
) -> Vec<SChapter> {
    let mut chapters: Vec<SChapter> = rows
        .into_iter()
        .map(|row| {
            let mut memo = Map::new();
            memo.insert("seriesSlug".to_owned(), Value::String(slug.to_owned()));
            SChapter {
                date_upload: dates.get(&row.id).copied().unwrap_or(0),
                url: row.id,
                name: row.name,
                chapter_number: row.chapter_number,
                scanlator: None,
                memo,
                ..Default::default()
            }
        })
        .collect();
    chapters.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
    chapters
}

fn chapter_row(row: ElementRef<'_>) -> Result<ChapterRow, SourceError> {
    let title = first_text(row, ".ttl")?
        .ok_or_else(|| SourceError::Other("chapter row has no title".to_owned()))?;
    let name: Vec<String> = volume_name(row)?.into_iter().chain([title]).collect();
    let chapter_number = attr(row, "data-text")
        .rsplit(' ')
        .next()
        .and_then(|number| number.parse::<f32>().ok())
        .unwrap_or(-1.0);
    Ok(ChapterRow {
        id: attr(row, "data-id").to_owned(),
        name: name.join(" - "),
        chapter_number,
    })
}

fn volume_name(row: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    let Some(parent) = row.parent().and_then(ElementRef::wrap) else {
        return Ok(None);
    };
    if parent.value().id() == Some("vol-all") {
        return Ok(None);
    }
    let mut current = Some(parent);
    while let Some(element) = current {
        if element.value().classes().any(|class| class == "volume") {
            let name = selector(".vol-head .name")?;
            let volume = element.select(&name).next().map(own_text);
            return Ok(volume);
        }
        current = element.parent().and_then(ElementRef::wrap);
    }
    Ok(None)
}

pub(crate) fn page_images(document: &Html, base: &Url) -> Result<Vec<String>, SourceError> {
    Ok(document
        .select(&selector("#r-content img[data-src]")?)
        .filter_map(|image| absolute(base, attr(image, "data-src")))
        .collect())
}

pub(crate) fn chapter_date_map(dates: Vec<ChapterDateDto>) -> HashMap<String, i64> {
    dates
        .into_iter()
        .map(|date| (date.id.to_string(), parse_gmt(&date.date_gmt)))
        .collect()
}

fn parse_gmt(text: &str) -> i64 {
    chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S")
        .map_or(0, |date| date.and_utc().timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_count_removes_only_a_trailing_count() {
        assert_eq!(strip_count("Haruki (12)"), "Haruki");
        assert_eq!(strip_count("Haruki (x)"), "Haruki (x)");
        assert_eq!(strip_count("Haruki"), "Haruki");
    }

    #[test]
    fn rating_line_formats_stars_number_and_votes() {
        assert_eq!(rating_number(4.5), "4.5");
        assert_eq!(rating_number(4.0), "4");
        assert_eq!(rating_stars(5.0, 5.0), "★★★★★");
    }

    #[test]
    fn gmt_dates_parse_to_milliseconds() {
        assert_eq!(parse_gmt("1970-01-01T00:00:01"), 1000);
        assert_eq!(parse_gmt("not a date"), 0);
    }
}
