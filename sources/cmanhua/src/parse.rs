use std::sync::LazyLock;

use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{Page, SChapter, SManga, SourceError, UpdateStrategy};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use url::{Url, form_urlencoded};

static POSTBACK_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"__doPostBack\('([^']+)'").ok());
static CHAPTER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^[^0-9]*?([0-9]+(?:\.[0-9]+)?)\s*:\s*(.*)$").ok());

const DATE_FORMAT: &str = "%d/%m/%Y";

pub(crate) struct Document {
    pub html: Html,
    pub base: Url,
    pub body: String,
    pub url: String,
}

impl Document {
    pub(crate) fn parse(body: String, url: String) -> Result<Self, SourceError> {
        let html = Html::parse_document(&body);
        let base = doc_base(&html, &url)?;
        Ok(Self {
            html,
            base,
            body,
            url,
        })
    }
}

fn doc_base(html: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    let base_sel = sel("base[href]")?;
    if let Some(base_el) = html.select(&base_sel).next()
        && let Some(href) = base_el.value().attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn sel(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn missing(what: &str) -> SourceError {
    SourceError::Other(format!("missing {what}"))
}

fn text_of(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs_attr(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    el.value()
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| base.join(value).ok())
        .map_or_else(String::new, |url| url.to_string())
}

fn first<'a>(doc: &'a Document, css: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    Ok(doc.html.select(&sel(css)?).next())
}

fn status_code(status: Option<&str>) -> i32 {
    match status {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("hiatus") => 6,
        _ => 0,
    }
}

pub(crate) fn details(doc: &Document) -> Result<SManga, SourceError> {
    let title = first(doc, "#MainContent_lblTitle")?
        .map(text_of)
        .ok_or_else(|| missing("title"))?;
    let author = first(doc, "#MainContent_lblAuthor")?.map(text_of);
    let status = status_code(
        first(doc, "#MainContent_lblStatus")?
            .map(|el| text_of(el).to_lowercase())
            .as_deref(),
    );
    let genres: Vec<String> = doc.html.select(&sel(".cd-tag")?).map(text_of).collect();
    let mut description = String::new();
    if let Some(el) = first(doc, "#MainContent_lblDescription")? {
        description.push_str(&text_of(el));
    }
    if let Some(el) = first(doc, "#MainContent_lblOtherName")? {
        let other = text_of(el);
        if !other.trim().is_empty() {
            description.push_str("\n\nAlternative name: ");
            description.push_str(&other);
        }
    }
    let thumbnail_url =
        first(doc, "#MainContent_imgCover")?.map(|img| abs_attr(&doc.base, img, "src"));
    Ok(SManga {
        url: String::new(),
        title: Some(title),
        artist: None,
        author,
        description: Some(description),
        genre: Some(genres.join(", ")),
        genres,
        alt_titles: first(doc, "#MainContent_lblOtherName")?
            .map(text_of)
            .into_iter()
            .collect(),
        status,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) fn listing(doc: &Document) -> Result<Vec<SManga>, SourceError> {
    let item_sel = sel(r#"#browseSection a[href^="/comic/"]"#)?;
    let title_sel = sel(".comic-title")?;
    let img_sel = sel("img")?;
    doc.html
        .select(&item_sel)
        .map(|element| {
            let absolute = abs_attr(&doc.base, element, "href");
            let slug = Url::parse(&absolute)
                .ok()
                .and_then(|url| url.path_segments()?.nth(1).map(str::to_owned))
                .ok_or_else(|| missing("comic slug"))?;
            let title = element
                .select(&title_sel)
                .next()
                .map(text_of)
                .ok_or_else(|| missing("comic title"))?;
            let thumbnail_url = element
                .select(&img_sel)
                .next()
                .map(|img| abs_attr(&doc.base, img, "src"));
            Ok(SManga {
                url: slug,
                title: Some(title),
                artist: None,
                author: None,
                description: None,
                genre: None,
                status: 0,
                thumbnail_url,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: Map::new(),
                ..Default::default()
            })
        })
        .collect()
}

pub(crate) fn next_page_target(doc: &Document) -> Result<Option<String>, SourceError> {
    let pager_sel = sel("a[id^=MainContent_rptPager_lnkPage]")?;
    Ok(doc
        .html
        .select(&pager_sel)
        .find(|link| text_of(*link) == ">")
        .and_then(|link| postback_target(link.value().attr("href").unwrap_or(""))))
}

pub(crate) fn range_targets(doc: &Document) -> Result<Vec<String>, SourceError> {
    let range_sel = sel("#MainContent_ctl12 a[href*=rptChapterRanges]:not(.btn-primary)")?;
    doc.html
        .select(&range_sel)
        .map(|link| {
            postback_target(link.value().attr("href").unwrap_or(""))
                .ok_or_else(|| missing("postback target"))
        })
        .collect()
}

pub(crate) fn chapters(doc: &Document) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = sel("li.cd-chapter-item")?;
    let link_sel = sel("a.cd-chapter-link")?;
    let date_sel = sel("span.small")?;
    doc.html
        .select(&item_sel)
        .map(|element| {
            let link = element
                .select(&link_sel)
                .next()
                .ok_or_else(|| missing("chapter link"))?;
            let link_text = text_of(link);
            let id = Url::parse(&abs_attr(&doc.base, link, "href"))
                .ok()
                .and_then(|url| {
                    url.query_pairs()
                        .find(|(key, _)| key == "id")
                        .map(|(_, value)| value.into_owned())
                })
                .ok_or_else(|| missing("chapter id"))?;
            let (chapter_number, name) =
                match CHAPTER_RE.as_ref().and_then(|re| re.captures(&link_text)) {
                    Some(captures) => {
                        let number = captures.get(1).map_or("", |m| m.as_str());
                        let title = captures.get(2).map_or("", |m| m.as_str());
                        (
                            number.parse::<f32>().unwrap_or(-1.0),
                            format!("Chapter {number}: {title}"),
                        )
                    }
                    None => (-1.0, link_text),
                };
            let date_text = element.select(&date_sel).next().map(text_of);
            Ok(SChapter {
                url: id,
                name,
                date_upload: parse_date(date_text.as_deref()),
                number: (chapter_number >= 0.0).then(|| chapter_number.to_string()),
                chapter_number,
                scanlator: None,
                memo: Map::new(),
                ..Default::default()
            })
        })
        .collect()
}

pub(crate) fn pages(doc: &Document) -> Result<Vec<Page>, SourceError> {
    let image_sel = sel("img.chapter-image")?;
    Ok(doc
        .html
        .select(&image_sel)
        .enumerate()
        .map(|(index, image)| {
            let lazy = abs_attr(&doc.base, image, "data-src");
            let image_url = if lazy.is_empty() {
                abs_attr(&doc.base, image, "src")
            } else {
                lazy
            };
            Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            }
        })
        .collect())
}

pub(crate) fn postback_body(doc: &Document, target: &str) -> Result<(String, String), SourceError> {
    let form = first(doc, "form#ctl01")?.ok_or_else(|| missing("form#ctl01"))?;
    let mut serializer = form_urlencoded::Serializer::new(String::new());
    serializer.append_pair("__EVENTTARGET", target);
    let input_sel = sel("input[name]")?;
    for input in form.select(&input_sel) {
        let name = input.value().attr("name").unwrap_or("");
        let value = input.value().attr("value").unwrap_or("");
        match input.value().attr("type").unwrap_or("") {
            "submit" | "button" | "image" | "file" => {}
            "checkbox" | "radio" => {
                if input.value().attr("checked").is_some() {
                    serializer.append_pair(name, value);
                }
            }
            _ => {
                if name != "__EVENTTARGET" {
                    serializer.append_pair(name, value);
                }
            }
        }
    }
    let select_sel = sel("select[name]")?;
    let option_sel = sel("option")?;
    let selected_sel = sel("option[selected]")?;
    for select in form.select(&select_sel) {
        let option = select
            .select(&selected_sel)
            .next()
            .or_else(|| select.select(&option_sel).next());
        let value = option.and_then(|o| o.value().attr("value")).unwrap_or("");
        serializer.append_pair(select.value().attr("name").unwrap_or(""), value);
    }
    Ok((abs_attr(&doc.base, form, "action"), serializer.finish()))
}

fn postback_target(href: &str) -> Option<String> {
    POSTBACK_RE
        .as_ref()?
        .captures(href)?
        .get(1)
        .map(|m| m.as_str().to_owned())
}

fn parse_date(text: Option<&str>) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    NaiveDate::parse_from_str(text, DATE_FORMAT)
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |time| time.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_numbers_and_names_split_on_the_colon() {
        let captures = CHAPTER_RE
            .as_ref()
            .and_then(|re| re.captures("Chapter 12.5: Title"));
        assert_eq!(
            captures.and_then(|c| c.get(1)).map(|m| m.as_str()),
            Some("12.5")
        );
        assert!(
            CHAPTER_RE
                .as_ref()
                .is_some_and(|re| re.captures("no colon here").is_none())
        );
    }

    #[test]
    fn postback_targets_are_extracted_from_hrefs() {
        assert_eq!(
            postback_target("javascript:__doPostBack('ctl00$MainContent$lnkPage','')"),
            Some("ctl00$MainContent$lnkPage".to_owned())
        );
        assert_eq!(postback_target("/comic/x"), None);
    }

    #[test]
    fn dates_use_day_month_year() {
        let expected = Local
            .with_ymd_and_hms(2024, 3, 9, 0, 0, 0)
            .earliest()
            .map(|time| time.timestamp_millis());
        assert_eq!(expected, Some(parse_date(Some("09/03/2024"))));
        assert_eq!(parse_date(Some("2024-03-09")), 0);
        assert_eq!(parse_date(None), 0);
    }
}
