use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use percent_encoding::percent_decode_str;
use scraper::{ElementRef, Html, Selector};
use url::{Position, Url};

use crate::markdown::MarkdownDescription;

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn document_base(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let url = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid URL: {error}")))?;
    let base = doc
        .select(&selector("base[href]")?)
        .filter_map(|element| element.attr("href"))
        .find_map(|href| url.join(href).ok());
    Ok(base.unwrap_or(url))
}

pub(crate) fn text(element: ElementRef<'_>) -> String {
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
        .filter_map(|child| match child.value() {
            scraper::Node::Text(text) => Some(text.text.as_ref()),
            scraper::Node::Element(node) if node.name() == "br" => Some(" "),
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Element(_)
            | scraper::Node::ProcessingInstruction(_) => None,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn attr_or_null(element: ElementRef<'_>, attribute: &str) -> Option<String> {
    element
        .attr(attribute)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn absolute(base: &Url, value: Option<&str>) -> String {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return String::new();
    };
    if Url::parse(value).is_ok() {
        return value.to_owned();
    }
    base.join(value)
        .map_or_else(|_| value.to_owned(), Into::into)
}

fn without_domain(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    let raw = element.attr(attribute).unwrap_or_default();
    let absolute = absolute(base, Some(raw));
    Url::parse(&absolute).map_or(absolute, |url| {
        percent_decode_str(&url[Position::BeforePath..])
            .decode_utf8_lossy()
            .into_owned()
    })
}

fn largest_image(element: ElementRef<'_>, base: &Url) -> Option<String> {
    if let Some(srcset) = attr_or_null(element, "srcset")
        && let Some(last) = srcset.split(", ").last()
    {
        let first = last.split(' ').next().unwrap_or(last);
        if !first.is_empty() {
            return Some(first.to_owned());
        }
    }
    let src = absolute(base, element.attr("src"));
    (!src.is_empty()).then_some(src)
}

pub(crate) enum ReadPage {
    Series(String),
    Details(Box<SManga>),
}

pub(crate) fn parse_read_page(
    body: &str,
    response_url: &str,
    path: &str,
) -> Result<ReadPage, SourceError> {
    let doc = Html::parse_document(body);
    let base = document_base(&doc, response_url)?;
    let data_comic_url = selector("[data-comic-url]")?;
    if let Some(series) = doc
        .select(&data_comic_url)
        .next()
        .and_then(|element| element.attr("data-comic-url"))
    {
        return Ok(ReadPage::Series(series.to_owned()));
    }
    let mut details = parse_details(&doc, &base, path)?;
    details.initialized = true;
    Ok(ReadPage::Details(Box::new(details)))
}

pub(crate) fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cards = selector("#comics-grid article.hx-card")?;
    let link_selector = selector("h3.hx-card-title a")?;
    let image_selector = selector("img")?;
    let mut mangas = Vec::new();
    for card in doc.select(&cards) {
        let link = card
            .select(&link_selector)
            .next()
            .ok_or_else(|| SourceError::Other("card has no title link".to_owned()))?;
        mangas.push(SManga {
            url: without_domain(base, link, "href"),
            title: Some(text(link)),
            thumbnail_url: card
                .select(&image_selector)
                .next()
                .and_then(|image| largest_image(image, base)),
            ..SManga::default()
        });
    }
    let has_next_page = doc.select(&selector("a[rel=next]")?).next().is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn parse_details(doc: &Html, base: &Url, path: &str) -> Result<SManga, SourceError> {
    let info = doc
        .select(&selector(".hx-detail-info")?)
        .next()
        .ok_or_else(|| SourceError::Other("detail info is missing".to_owned()))?;
    let title = info
        .select(&selector("h1")?)
        .next()
        .map(text)
        .ok_or_else(|| SourceError::Other("detail title is missing".to_owned()))?;
    let poster_selector = selector(".hx-detail-poster img")?;
    let thumbnail = doc
        .select(&selector("[data-share-image]")?)
        .next()
        .and_then(|element| attr_or_null(element, "data-share-image"))
        .or_else(|| {
            doc.select(&poster_selector)
                .next()
                .and_then(|image| largest_image(image, base))
        });
    let author = join_texts(info, "a.hx-pill-artist")?;
    let mut genre: Vec<String> = Vec::new();
    for value in texts(info, ".hx-pills a[href^=\"/category/\"]")? {
        if !genre.contains(&value) {
            genre.push(value);
        }
    }
    for value in texts(info, ".hx-genres a.hx-genre")? {
        if !genre.contains(&value) {
            genre.push(value);
        }
    }
    let status = info
        .select(&selector(".hx-pill-status, .hx-pill-done")?)
        .next()
        .map(text)
        .map(|status| status.to_lowercase())
        .as_deref()
        .map_or(0, |status| match status {
            "ongoing" => 1,
            "completed" => 2,
            _ => 0,
        });
    let alt_titles: Vec<String> = info
        .select(&selector(".hx-detail-alt")?)
        .next()
        .map(own_text)
        .map_or_default(|alt| {
            unescape(&alt)
                .replace(" | ", " / ")
                .split(" / ")
                .map(str::to_owned)
                .collect()
        });
    let rating = info
        .select(&selector("[data-rate-avg]")?)
        .next()
        .map(text)
        .and_then(|value| value.parse::<f64>().ok());
    let votes = info
        .select(&selector("[data-rate-count]")?)
        .next()
        .map(text)
        .and_then(|value| value.replace(',', "").parse::<i64>().ok());
    let synopsis = info.select(&selector(".hx-synopsis-text")?).next();
    let description = MarkdownDescription::builder()
        .rating(rating, 5, votes)
        .description(synopsis)
        .alt_titles(alt_titles.iter().map(String::as_str))
        .build();
    let update_strategy = if status == 2 {
        UpdateStrategy::OnlyFetchOnce
    } else {
        UpdateStrategy::AlwaysUpdate
    };
    Ok(SManga {
        url: path.to_owned(),
        title: Some(title),
        thumbnail_url: thumbnail,
        author: author.clone(),
        artist: author,
        genre: (!genre.is_empty()).then(|| genre.join(", ")),
        status,
        update_strategy,
        description,

        alt_titles,
        rating: rating.and_then(|score| {
            ext_common::metadata::rating_from_scale(
                score,
                5.0,
                votes.and_then(|v| i32::try_from(v).ok()),
            )
        }),
        ..SManga::default()
    })
}

fn texts(element: ElementRef<'_>, css: &str) -> Result<Vec<String>, SourceError> {
    Ok(element.select(&selector(css)?).map(text).collect())
}

fn join_texts(element: ElementRef<'_>, css: &str) -> Result<Option<String>, SourceError> {
    let values = texts(element, css)?;
    Ok((!values.is_empty()).then(|| values.join(", ")))
}

pub(crate) fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let links = selector("#chapter-list a.hx-ep")?;
    let name_selector = selector(".hx-ep-name")?;
    let date_selector = selector("time.hx-ep-date")?;
    doc.select(&links)
        .map(|element| {
            let name = element
                .select(&name_selector)
                .next()
                .map(text)
                .ok_or_else(|| SourceError::Other("chapter name is missing".to_owned()))?;
            let date = element
                .select(&date_selector)
                .next()
                .and_then(|date| attr_or_null(date, "datetime"));
            Ok(SChapter {
                url: without_domain(base, element, "href"),
                name,
                date_upload: parse_date(date.as_deref()),
                ..SChapter::default()
            })
        })
        .collect()
}

pub(crate) fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let images = selector(".hx-pages img[data-page]")?;
    Ok(doc
        .select(&images)
        .enumerate()
        .map(|(index, image)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(absolute(base, image.attr("src"))),
            music_key: None,
        })
        .collect())
}

fn parse_date(raw: Option<&str>) -> i64 {
    raw.and_then(|value| chrono::NaiveDate::parse_from_str(value.trim(), "%Y-%m-%d").ok())
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map_or(0, |date| date.and_utc().timestamp_millis())
}

pub(crate) fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(position) = rest.find('&') {
        out.push_str(&rest[..position]);
        let after = &rest[position + 1..];
        let Some(end) = after.find(';') else {
            out.push_str(&rest[position..]);
            return out;
        };
        let entity = &after[..end];
        if let Some(decoded) = decode_entity(entity) {
            out.push_str(&decoded);
            rest = &after[end + 1..];
        } else {
            out.push('&');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn decode_entity(entity: &str) -> Option<String> {
    if let Some(number) = entity.strip_prefix('#') {
        let code = if let Some(hex) = number.strip_prefix(['x', 'X']) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            number.parse::<u32>().ok()?
        };
        return char::from_u32(code).map(String::from);
    }
    let character = match entity {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "hellip" => '…',
        "mdash" => '—',
        "ndash" => '–',
        "lsquo" => '\u{2018}',
        "rsquo" => '\u{2019}',
        "ldquo" => '\u{201c}',
        "rdquo" => '\u{201d}',
        "laquo" => '«',
        "raquo" => '»',
        _ => return None,
    };
    Some(character.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_dates_are_midnight_utc() {
        assert_eq!(parse_date(Some("2026-11-29")), 1_795_910_400_000);
        assert_eq!(parse_date(Some("garbage")), 0);
    }

    #[test]
    fn largest_srcset_candidate_wins() {
        let doc = Html::parse_fragment(
            r#"<img src="https://m.example/s.jpg" srcset="https://m.example/a.jpg 300w, https://m.example/b.jpg 600w">"#,
        );
        let image = doc.select(&Selector::parse("img").unwrap()).next().unwrap();
        let base = Url::parse("https://hentai18.net/").unwrap();
        assert_eq!(
            largest_image(image, &base).as_deref(),
            Some("https://m.example/b.jpg")
        );
    }

    #[test]
    fn unescapes_double_escaped_titles() {
        assert_eq!(unescape("Maiden&#039;s &amp; More"), "Maiden's & More");
    }
}
