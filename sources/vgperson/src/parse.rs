use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use scraper::{ElementRef, Html, Node};
use serde_json::Map;
use url::Url;

use crate::html::{abs_url, jsoup_text, parse_selector, text_node_text};

pub(crate) fn get_cover(title: &str) -> Option<String> {
    let file = match title {
        "The Festive Monster's Cheerful Failure" => "kEK10GL.png",
        "Azure and Claude" => "buXnlmh.jpg",
        "Three Days of Happiness" => "kL5dvnp.jpg",
        _ => return None,
    };
    Some(format!("https://i.imgur.com/{file}"))
}

fn make_manga(title: String, url: String) -> SManga {
    SManga {
        thumbnail_url: get_cover(&title),
        url,
        title: Some(title),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

pub(crate) fn parse_manga_list(doc: &Html) -> Result<MangasPage, SourceError> {
    let link_sel = parse_selector(r#"a[href^="?m"]"#)?;
    let mut mangas = Vec::new();
    for element in doc.select(&link_sel) {
        let title = jsoup_text(element);
        let url = element.attr("href").unwrap_or("").to_owned();
        mangas.push(make_manga(title, url));
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

pub(crate) fn parse_details(doc: &Html) -> Result<SManga, SourceError> {
    let title_sel = parse_selector(".title")?;
    let title = doc
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let title = jsoup_text(title);
    let status_sel = parse_selector("div.content .complete")?;
    let status_text = doc
        .select(&status_sel)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(" ");
    let status = match status_text.as_str() {
        "(Complete)" => 2,
        "(Series in Progress)" => 1,
        _ => 0,
    };
    let content_sel = parse_selector(".content")?;
    let content = doc
        .select(&content_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing content".to_owned()))?;
    let description = parse_description(content);
    Ok(SManga {
        thumbnail_url: get_cover(&title),
        url: String::new(),
        title: Some(title),
        artist: None,
        author: None,
        description: Some(description),
        genre: None,
        status,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

fn parse_description(content: ElementRef<'_>) -> String {
    let mut description = String::new();
    for child in content.children().skip(5) {
        if matches!(child.value(), Node::Element(element) if element.name() == "table") {
            break;
        }
        match child.value() {
            Node::Text(text) => description.push_str(&text_node_text(&text.text)),
            Node::Element(element) => {
                if element.name() == "br" {
                    description.push('\n');
                } else if let Some(element) = ElementRef::wrap(child) {
                    description.push_str(&jsoup_text(element));
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    description
}

pub(crate) fn parse_chapters(doc: &Html, home_url: &str) -> Result<Vec<SChapter>, SourceError> {
    let row_sel = parse_selector(".chaptertable tbody tr")?;
    let link_sel = parse_selector("td > a")?;
    let note_sel = parse_selector("td:last-child:not(:first-child)")?;
    let mut chapters = Vec::new();
    for row in doc.select(&row_sel) {
        let Some(link) = row.select(&link_sel).next() else {
            continue;
        };
        let mut name = jsoup_text(link);
        let url = link.attr("href").unwrap_or("").to_owned();
        if let Some(note) = row.select(&note_sel).next() {
            let text = jsoup_text(note);
            name.push_str(" - ");
            name.push_str(
                text.split_once("- ")
                    .map_or(text.as_str(), |(_, tail)| tail),
            );
        }
        let full_url = format!("{home_url}{url}");
        let query = |key: &str| {
            Url::parse(&full_url).ok().and_then(|parsed| {
                parsed
                    .query_pairs()
                    .find(|(name, _)| name == key)
                    .map(|(_, value)| value.into_owned())
            })
        };
        let number = if let Some(value) = query("c") {
            value
                .parse::<f32>()
                .map_err(|error| SourceError::Other(format!("invalid chapter number: {error}")))?
        } else {
            let value = query("b")
                .ok_or_else(|| SourceError::Other("missing chapter number".to_owned()))?;
            let number = value
                .parse::<f32>()
                .map_err(|error| SourceError::Other(format!("invalid chapter number: {error}")))?;
            16.5 + number / 10.0
        };
        chapters.push(SChapter {
            url,
            name,
            chapter_number: number,
            scanlator: Some("vgperson".to_owned()),
            ..SChapter::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

pub(crate) fn parse_page_list(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let img_sel = parse_selector("img")?;
    Ok(doc
        .select(&img_sel)
        .enumerate()
        .map(|(index, img)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_url(base, img, "src")),
            music_key: None,
        })
        .collect())
}

pub(crate) fn manga_url(home_url: &str, manga: &SManga) -> String {
    format!("{home_url}{}", manga.url)
}

pub(crate) fn chapter_url(home_url: &str, chapter: &SChapter) -> String {
    format!("{home_url}{}", chapter.url)
}
