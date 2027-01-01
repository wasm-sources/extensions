use std::collections::HashSet;
use std::sync::LazyLock;

use chrono::{Datelike, Local, NaiveDate, TimeZone};
use ext_common::api::{Filter, MangasPage, Page, SManga, SourceError};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::json;
use url::Url;

use crate::markdown::{element_to_markdown, escape_markdown};

static READER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"MYMANGALIST_READER = (\{.*\});").ok());

#[derive(Clone)]
pub(crate) struct SelectData {
    label: String,
    pub parameter: String,
    pub options: Vec<(String, String)>,
    pub default: usize,
}

impl SelectData {
    pub(crate) fn into_filter(self) -> Filter {
        Filter::Select {
            name: self.label,
            values: self.options.into_iter().map(|(label, _)| label).collect(),
            default: i32::try_from(self.default).unwrap_or_default(),
        }
    }
}

fn error(message: &(impl ToString + ?Sized)) -> SourceError {
    SourceError::Other(message.to_string())
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|cause| error(&cause))
}

fn text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn document_base(document: &Html, response_url: &str) -> Result<Url, SourceError> {
    let base = Url::parse(response_url).map_err(|cause| error(&cause))?;
    Ok(document
        .select(&selector("base[href]")?)
        .find_map(|el| base.join(el.attr("href")?).ok())
        .unwrap_or(base))
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attribute: &str) -> String {
    el.attr(attribute)
        .filter(|value| !value.is_empty())
        .and_then(|value| base.join(value).ok())
        .map_or_else(String::new, Into::into)
}

pub(crate) fn listing(html: &str, response_url: &str) -> Result<MangasPage, SourceError> {
    let document = Html::parse_document(html);
    let base = document_base(&document, response_url)?;
    let title_selector = selector(".card-copy strong")?;
    let image_selector = selector("img")?;
    let mangas = document
        .select(&selector("[data-results-feed] a.cardish")?)
        .map(|card| {
            let href = abs_url(&base, card, "href");
            let url = Url::parse(&href).map_or_else(
                |_| href.clone(),
                |url| url[url::Position::BeforePath..].to_owned(),
            );
            let title = card
                .select(&title_selector)
                .next()
                .map(text)
                .ok_or_else(|| error("Missing card title"))?;
            Ok(SManga {
                url,
                title: Some(title),
                thumbnail_url: card
                    .select(&image_selector)
                    .next()
                    .map(|img| abs_url(&base, img, "src")),
                ..SManga::default()
            })
        })
        .collect::<Result<_, SourceError>>()?;
    let shell = document
        .select(&selector("[data-search-results-shell]")?)
        .next()
        .ok_or_else(|| error("Missing search results shell"))?;
    Ok(MangasPage {
        mangas,
        has_next_page: shell
            .attr("data-next-page-url")
            .is_some_and(|url| !url.is_empty()),
    })
}

pub(crate) fn filters_from_html(html: &str) -> Result<Vec<SelectData>, SourceError> {
    let document = Html::parse_document(html);
    let options = selector("option")?;
    document
        .select(&selector("form select[name]")?)
        .filter(|element| element.attr("name") != Some("content_type"))
        .map(|element| {
            let label = element
                .prev_siblings()
                .find_map(ElementRef::wrap)
                .map(text)
                .ok_or_else(|| error("Missing filter label"))?;
            let default = element
                .select(&options)
                .position(|option| option.attr("selected").is_some())
                .unwrap_or_default();
            Ok(SelectData {
                label,
                parameter: element.attr("name").unwrap_or_default().to_owned(),
                options: element
                    .select(&options)
                    .map(|option| {
                        (
                            text(option),
                            option.attr("value").unwrap_or_default().to_owned(),
                        )
                    })
                    .collect(),
                default,
            })
        })
        .collect()
}

pub(crate) fn manga_details(
    html: &str,
    response_url: &str,
    path: &str,
) -> Result<SManga, SourceError> {
    let document = Html::parse_document(html);
    let base = document_base(&document, response_url)?;
    let title = document
        .select(&selector("h1.page-heading")?)
        .next()
        .map(text)
        .ok_or_else(|| error("Missing manga title"))?;
    let card = selector(".meta-grid .meta-card")?;
    let small = selector("small")?;
    let strong = selector("strong")?;
    let meta = |label: &str| {
        document
            .select(&card)
            .find(|el| el.select(&small).next().is_some_and(|el| text(el) == label))
            .and_then(|el| el.select(&strong).next())
            .map(text)
            .filter(|value| !value.is_empty() && value != "-")
    };
    let status = match meta("Status").as_deref().map(str::to_lowercase).as_deref() {
        Some("ongoing" | "on-going" | "ong") => 1,
        Some("completed" | "complete" | "c") => 2,
        _ => 0,
    };
    let year = meta("Released").filter(|year| year.chars().all(char::is_numeric));
    let kind = meta("Direction");
    let alt_titles = alternative_titles(&document, &title)?;
    let description = description(&document, &base, year.as_deref(), kind.as_deref())?;
    let genre = document
        .select(&selector(".genre-cluster .chip")?)
        .map(text)
        .collect::<Vec<_>>()
        .join(", ");
    let mut memo = serde_json::Map::new();
    if let Some(groups) = document.select(&selector("#chapterGroups")?).next() {
        memo.insert(
            "permalink".to_owned(),
            json!(groups.attr("data-title-permalink").unwrap_or_default()),
        );
    }
    Ok(SManga {
        url: path.to_owned(),
        title: Some(title),
        thumbnail_url: document
            .select(&selector("section.hero img")?)
            .next()
            .map(|el| abs_url(&base, el, "src")),
        alt_titles,
        genres: genre
            .split(", ")
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        genre: (!genre.is_empty()).then_some(genre),
        author: meta("Author"),
        artist: meta("Artist"),
        status,
        description,
        initialized: true,
        memo,
        ..SManga::default()
    })
}

fn alternative_titles(document: &Html, title: &str) -> Result<Vec<String>, SourceError> {
    let lead = document
        .select(&selector("p.page-lead")?)
        .next()
        .map_or_else(String::new, text);
    let mut seen = HashSet::new();
    let titles = lead
        .strip_prefix("Alternative title:")
        .unwrap_or(&lead)
        .split(',')
        .map(str::trim)
        .filter(|name| {
            !name.is_empty()
                && name.to_lowercase() != title.to_lowercase()
                && name.chars().any(|ch| ch != '?')
        })
        .filter(|name| seen.insert(*name))
        .map(str::to_owned)
        .collect();
    Ok(titles)
}
fn description(
    document: &Html,
    base: &Url,
    year: Option<&str>,
    kind: Option<&str>,
) -> Result<Option<String>, SourceError> {
    let facts = [year, kind]
        .into_iter()
        .flatten()
        .map(escape_markdown)
        .collect::<Vec<_>>()
        .join(" · ");
    let overview = document
        .select(&selector("section.panel > h2")?)
        .find(|heading| {
            heading
                .children()
                .filter_map(|child| child.value().as_text().map(|t| t.text.as_ref()))
                .collect::<String>()
                .to_lowercase()
                .contains("story overview")
        })
        .and_then(|heading| heading.parent().and_then(ElementRef::wrap))
        .and_then(|section| section.child_elements().find(|el| el.value().name() == "p"))
        .map_or_else(String::new, |el| element_to_markdown(el, base));
    let description = [facts, overview]
        .into_iter()
        .filter(|part| !part.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    Ok((!description.is_empty()).then_some(description))
}

pub(crate) fn chapter_date(date: Option<&str>) -> i64 {
    date.and_then(parse_date)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|date| Local.from_local_datetime(&date).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

fn parse_date(date: &str) -> Option<NaiveDate> {
    let (month, rest) = date.split_once('/')?;
    let (day, year) = rest.split_once('/')?;
    if month.len() != 2 || day.len() != 2 || year.len() != 4 {
        return None;
    }
    let month = month.parse().ok()?;
    let day = day.parse::<usize>().ok()?;
    let year = year.parse().ok()?;
    if !(1..=31).contains(&day) || year < 1 {
        return None;
    }
    NaiveDate::from_ymd_opt(year, month, 1)?
        .iter_days()
        .take(day)
        .take_while(|date| date.month() == month)
        .last()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reader {
    page_urls: Vec<String>,
}

pub(crate) fn reader_pages(html: &str) -> Result<Vec<Page>, SourceError> {
    let document = Html::parse_document(html);
    let script = document
        .select(&selector("script")?)
        .map(|element| element.text().collect::<String>())
        .find(|script| script.to_ascii_lowercase().contains("mymangalist_reader"))
        .ok_or_else(|| error("Missing reader script"))?;
    let data = READER
        .as_ref()
        .and_then(|regex| regex.captures(&script))
        .and_then(|captures| captures.get(1))
        .ok_or_else(|| error("Missing reader data"))?;
    let reader: Reader = serde_json::from_str(data.as_str()).map_err(|cause| error(&cause))?;
    Ok((0..)
        .zip(reader.page_urls)
        .map(|(index, url)| Page {
            index,
            url: String::new(),
            image_url: Some(url),
            music_key: None,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_date_is_midnight_in_the_local_zone() {
        let expected = Local
            .with_ymd_and_hms(2024, 2, 29, 0, 0, 0)
            .earliest()
            .unwrap();
        assert_eq!(
            chapter_date(Some("02/29/2024")),
            expected.timestamp_millis()
        );
        assert_eq!(
            chapter_date(Some("02/31/2024")),
            expected.timestamp_millis()
        );
        assert_eq!(chapter_date(Some("2/29/2024")), 0);
        assert_eq!(chapter_date(Some("invalid")), 0);
        assert_eq!(chapter_date(None), 0);
    }

    #[test]
    fn reader_extracts_json_without_evaluating_script() {
        let pages = reader_pages(
            r#"<script>window.MYMANGALIST_READER = {"pageUrls":["/a","/b"]};</script>"#,
        )
        .unwrap();
        assert_eq!(pages.get(1).unwrap().index, 1);
        assert_eq!(pages.get(1).unwrap().image_url.as_deref(), Some("/b"));
    }
}
