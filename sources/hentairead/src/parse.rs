use std::fmt::Write;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use chrono::{Local, NaiveDateTime, TimeZone};
use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use percent_encoding::percent_decode_str;
use scraper::{ElementRef, Node, Selector};
use serde::Deserialize;
use url::{Position, Url};

use crate::error;

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|err| error(err.to_string()))
}

pub(crate) fn first<'a>(
    root: ElementRef<'a>,
    css: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    Ok(root.select(&selector(css)?).next())
}

fn required<'a>(root: ElementRef<'a>, css: &str) -> Result<ElementRef<'a>, SourceError> {
    first(root, css)?.ok_or_else(|| error(format!("missing {css}")))
}

fn normalized(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn text(el: ElementRef<'_>) -> String {
    normalized(&el.text().collect::<String>())
}

fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|node| match node.value() {
            Node::Text(value) => Some(value.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    normalized(&raw)
}

fn cover(el: ElementRef<'_>, base: &Url) -> String {
    let value = ["data-src", "data-lazy-src", "srcset", "data-cfsrc", "src"]
        .into_iter()
        .find_map(|attr| {
            let value = el.attr(attr)?;
            Some(if attr == "srcset" {
                value
                    .split(' ')
                    .next()
                    .unwrap_or_default()
                    .trim_end_matches(',')
            } else {
                value
            })
        });
    value
        .filter(|value| !value.is_empty())
        .and_then(|value| base.join(value).ok())
        .map_or_default(Into::into)
}

pub(crate) fn listing(root: ElementRef<'_>, base: &Url) -> Result<MangasPage, SourceError> {
    let mut mangas = Vec::new();
    for card in root.select(&selector(".manga-item")?) {
        let link = required(card, "a.manga-item__link")?;
        let url = link
            .attr("href")
            .filter(|href| !href.is_empty())
            .and_then(|href| base.join(href).ok())
            .map_or_default(|url| {
                percent_decode_str(&url[Position::BeforePath..])
                    .decode_utf8_lossy()
                    .into_owned()
            });
        mangas.push(SManga {
            url,
            title: Some(own_text(link)),
            thumbnail_url: first(card, "img")?.map(|img| cover(img, base)),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: first(root, "a[rel=next]")?.is_some(),
    })
}

fn terms(root: ElementRef<'_>, term: &str) -> Result<String, SourceError> {
    let css = selector(&format!("a[href*='/{term}/'] span:first-of-type"))?;
    Ok(root
        .select(&css)
        .map(text)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", "))
}

fn title_case(value: &str) -> String {
    value
        .split(' ')
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |initial| {
                initial.to_uppercase().chain(chars).collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn description(root: ElementRef<'_>) -> Result<String, SourceError> {
    let mut description = String::new();
    for (label, term) in [
        ("Characters", "characters"),
        ("Parodies", "parody"),
        ("Circles", "circle"),
        ("Convention", "convention"),
        ("Scanlators", "scanlator"),
    ] {
        let value = terms(root, term)?;
        if !value.is_empty() {
            let _formatted = writeln!(description, "{label}: {}\n", title_case(&value));
        }
    }
    if let Some(titles) = first(root, ".manga-titles h2")?
        .map(text)
        .filter(|s| !s.is_empty())
    {
        description.push_str("Alternative Titles: \n");
        for title in titles.split('|') {
            let _formatted = writeln!(description, "- {}", title.trim());
        }
        description.push('\n');
    }
    let label = selector(".text-primary")?;
    if let Some(uploaded) = root
        .select(&selector(".text-primary + div")?)
        .find(|el| {
            el.prev_siblings()
                .find_map(ElementRef::wrap)
                .is_some_and(|sibling| {
                    label.matches(&sibling) && text(sibling).to_lowercase().contains("uploaded:")
                })
        })
        .map(text)
        .filter(|s| !s.is_empty())
    {
        let _formatted = writeln!(description, "Uploaded: {uploaded}\n");
    }
    let pages = root
        .select(&selector(".items-center")?)
        .map(text)
        .filter(|s| s.to_lowercase().contains("pages:"))
        .collect::<Vec<_>>()
        .join(" ");
    let _formatted = writeln!(description, "{pages}");
    Ok(description)
}

pub(crate) fn details(root: ElementRef<'_>, url: String) -> Result<SManga, SourceError> {
    let circles = terms(root, "circle")?;
    let artists = terms(root, "artist")?;
    let mut extra_info = Vec::new();
    for (label, term) in [
        ("Characters", "characters"),
        ("Parodies", "parody"),
        ("Circles", "circle"),
        ("Convention", "convention"),
        ("Scanlators", "scanlator"),
    ] {
        let value = terms(root, term)?;
        if !value.is_empty() {
            extra_info.push(ext_common::api::ExtraInfo {
                label: label.to_owned(),
                value: title_case(&value),
            });
        }
    }
    let label_sel = selector(".text-primary")?;
    if let Some(uploaded) = root
        .select(&selector(".text-primary + div")?)
        .find(|el| {
            el.prev_siblings()
                .find_map(ElementRef::wrap)
                .is_some_and(|sibling| {
                    label_sel.matches(&sibling)
                        && text(sibling).to_lowercase().contains("uploaded:")
                })
        })
        .map(text)
        .filter(|s| !s.is_empty())
    {
        extra_info.push(ext_common::api::ExtraInfo {
            label: "Uploaded".to_owned(),
            value: uploaded,
        });
    }
    let alt_titles = first(root, ".manga-titles h2")?
        .map(text)
        .filter(|s| !s.is_empty())
        .map_or_default(|titles| {
            titles
                .split('|')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        });
    Ok(SManga {
        url,
        title: Some(own_text(required(root, "h1")?)),
        thumbnail_url: first(root, "meta[property='og:image']")?
            .map(|el| el.attr("content").unwrap_or_default().to_owned()),
        author: Some(if circles.is_empty() {
            artists.clone()
        } else {
            circles.clone()
        }),
        artist: Some(if artists.is_empty() { circles } else { artists }),
        genre: Some(terms(root, "tag")?),
        description: Some(description(root)?),
        extra_info,
        alt_titles,
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: true,
        ..SManga::default()
    })
}

fn description_field<'a>(description: &'a str, label: &str) -> Option<&'a str> {
    description
        .lines()
        .find_map(|line| line.strip_prefix(label))
}

fn chapter(details: &SManga, url: String, title: &str, number: f32, show: bool) -> SChapter {
    let description = details.description.as_deref().unwrap_or_default();
    let chapter_number = if number.to_bits() == (-1.0_f32).to_bits() {
        1.0
    } else {
        number
    };
    SChapter {
        url,
        name: if show {
            format!("{chapter_number} - {title}")
        } else {
            "Chapter".into()
        },
        chapter_number,
        number: Some(ext_common::metadata::chapter_number_string(f64::from(
            chapter_number,
        ))),
        scanlator: description_field(description, "Scanlators: ").map(str::to_owned),
        date_upload: description_field(description, "Uploaded: ")
            .and_then(|date| NaiveDateTime::parse_from_str(date, "%B %d, %Y %I:%M %P").ok())
            .and_then(|date| Local.from_local_datetime(&date).earliest())
            .map_or(0, |date| date.timestamp_millis()),
        ..SChapter::default()
    }
}

pub(crate) fn chapters(
    root: ElementRef<'_>,
    base: &Url,
    details: &SManga,
    show: bool,
    fetch: bool,
    previous: Vec<SChapter>,
) -> Result<Vec<SChapter>, SourceError> {
    if let Some(collection) = first(root, "div.collection-listing > div")?.filter(|_| show) {
        if !fetch {
            return Ok(previous);
        }
        let mut chapters = Vec::new();
        for item in collection.select(&selector("div.manga-item")?) {
            let number = text(required(item, "div.collection-badge")?)
                .parse::<f32>()
                .map_err(|err| error(err.to_string()))?;
            let link = required(item, "a.manga-item__link")?;
            let url = link
                .attr("href")
                .filter(|href| !href.is_empty())
                .and_then(|href| base.join(href).ok())
                .map_or_else(|| details.url.clone(), Into::into);
            let title = text(link);
            let title = if title.is_empty() {
                text(required(root, "div.manga-titles h1")?)
            } else {
                title
            };
            chapters.push(chapter(details, url, &title, number, show));
        }
        chapters.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
        return Ok(chapters);
    }
    let title = text(required(root, "div.manga-titles h1")?);
    Ok(vec![chapter(
        details,
        details.url.clone(),
        &title,
        1.0,
        show,
    )])
}

#[derive(Deserialize)]
struct ImageBase {
    #[serde(rename = "baseUrl")]
    base_url: String,
}

#[derive(Deserialize)]
struct Reader {
    data: ReaderData,
}
#[derive(Deserialize)]
struct ReaderData {
    chapter: ReaderChapter,
}
#[derive(Deserialize)]
struct ReaderChapter {
    images: Vec<ReaderImage>,
}
#[derive(Deserialize)]
struct ReaderImage {
    src: String,
}

pub(crate) fn pages(root: ElementRef<'_>) -> Result<Vec<Page>, SourceError> {
    let extra = first(root, "#single-chapter-js-extra")?.map(|el| el.text().collect::<String>());
    let base = extra
        .as_deref()
        .and_then(|script| script.split_once("= {"))
        .map(|(_, json)| format!("{{{}", json.split(';').next().unwrap_or_default()))
        .map(|json| serde_json::from_str::<ImageBase>(&json))
        .transpose()
        .map_err(|err| error(err.to_string()))?;
    let before = first(root, "#single-chapter-js-before")?.map(|el| el.text().collect::<String>());
    let encoded = before
        .as_deref()
        .and_then(|script| {
            script
                .split(['\'', '"'])
                .find(|part| part.starts_with("ey"))
        })
        .ok_or_else(|| error("Failed to find page list. Non-English entries are not supported."))?;
    let json = STANDARD
        .decode(encoded)
        .or_else(|_| STANDARD_NO_PAD.decode(encoded))
        .map_err(|err| error(err.to_string()))?;
    let data: Reader = serde_json::from_slice(&json).map_err(|err| error(err.to_string()))?;
    let base = base.as_ref().map_or("null", |base| base.base_url.as_str());
    Ok(data
        .data
        .chapter
        .images
        .into_iter()
        .enumerate()
        .map(|(index, image)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(format!("{base}/{}", image.src)),
            music_key: None,
        })
        .collect())
}
