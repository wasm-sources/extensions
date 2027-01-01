use ext_common::api::{MangasPage, SChapter, SManga, SourceError, UpdateStrategy};
use scraper::{ElementRef, Html, Node};
use serde_json::Map;
use url::Url;

use crate::dto::GenreDto;
use crate::html::{abs_url, jsoup_text, parse_selector, strip_domain, text_node_text};

const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "details",
    "div",
    "dl",
    "dd",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
];

fn render_children(el: ElementRef<'_>, base: &Url) -> String {
    let mut out = String::new();
    for child in el.children() {
        match child.value() {
            Node::Text(text) => out.push_str(&text_node_text(&text.text)),
            Node::Element(_) => {
                if let Some(element) = ElementRef::wrap(child) {
                    render_element(element, base, &mut out);
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    out
}

fn render_element(element: ElementRef<'_>, base: &Url, out: &mut String) {
    let name = element.value().name();
    match name {
        "br" => out.push('\n'),
        "b" | "strong" | "i" | "em" => {
            let marker = if name.starts_with('b') { "**" } else { "*" };
            let inner = render_children(element, base);
            let text = inner.trim();
            if text.is_empty() || text.contains('\n') {
                out.push_str(&inner);
            } else {
                out.push_str(marker);
                out.push_str(text);
                out.push_str(marker);
            }
        }
        "a" => {
            let inner = render_children(element, base);
            let text = inner.trim();
            let url = abs_url(base, element, "href");
            if text.is_empty() || !url.starts_with("http") || text.contains('\n') {
                out.push_str(&inner);
            } else {
                out.push('[');
                out.push_str(text);
                out.push_str("](");
                out.push_str(&url);
                out.push(')');
            }
        }
        _ if BLOCK_TAGS.contains(&name) => {
            out.push_str("\n\n");
            out.push_str(&render_children(element, base));
            out.push_str("\n\n");
        }
        _ => out.push_str(&render_children(element, base)),
    }
}

pub(crate) fn element_to_markdown(el: ElementRef<'_>, base: &Url) -> String {
    let raw = render_children(el, base);
    let mut text = String::new();
    let mut newlines = 0;
    for ch in raw.chars() {
        if ch == '\n' {
            newlines += 1;
            if newlines <= 2 {
                text.push(ch);
            }
        } else {
            newlines = 0;
            text.push(ch);
        }
    }
    let mut lines: Vec<String> = text
        .split('\n')
        .map(|line| {
            let words: Vec<&str> = line.split_whitespace().collect();
            words.join(" ")
        })
        .collect();
    while lines.first().is_some_and(String::is_empty) {
        lines.remove(0);
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n").trim().to_owned()
}

pub(crate) fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_sel = parse_selector(".hx-grid a.hx-card")?;
    let title_sel = parse_selector(".hx-title")?;
    let image_sel = parse_selector("img")?;
    let mut mangas = Vec::new();
    for card in doc.select(&card_sel) {
        let title = card
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
        let thumbnail_url = card
            .select(&image_sel)
            .next()
            .map(|img| abs_url(base, img, "src"));
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, card, "href")),
            title: Some(jsoup_text(title)),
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
        });
    }
    let next_sel = parse_selector("a[rel=next]")?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

pub(crate) fn parse_details(
    doc: &Html,
    base: &Url,
    mut manga: SManga,
) -> Result<SManga, SourceError> {
    let title_sel = parse_selector("h1.wt-title")?;
    let title = doc
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing series title".to_owned()))?;
    manga.title = Some(jsoup_text(title).trim_start_matches("18+ ").to_owned());
    let cover_sel = parse_selector(".wt-cover img")?;
    manga.thumbnail_url = doc
        .select(&cover_sel)
        .next()
        .map(|img| abs_url(base, img, "src"));
    let desc_sel = parse_selector("p.wt-desc")?;
    manga.description = doc
        .select(&desc_sel)
        .next()
        .map(|desc| element_to_markdown(desc, base));
    Ok(manga)
}

pub(crate) fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let chapter_sel = parse_selector(".wt-chapters a.wt-ch")?;
    let name_sel = parse_selector(".wt-ch-t")?;
    let mut chapters = Vec::new();
    for element in doc.select(&chapter_sel) {
        let name = element
            .select(&name_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, element, "href")),
            name: jsoup_text(name),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn parse_genres(doc: &Html, base: &Url) -> Result<Vec<GenreDto>, SourceError> {
    let card_sel = parse_selector("a.tag-card")?;
    let name_sel = parse_selector("span")?;
    let mut genres = Vec::new();
    for card in doc.select(&card_sel) {
        let name = card
            .select(&name_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing genre name".to_owned()))?;
        let href = abs_url(base, card, "href");
        let slug = Url::parse(&href).ok().and_then(|url| {
            url.query_pairs()
                .find(|(key, _)| key == "genre")
                .map(|(_, value)| value.into_owned())
        });
        if let Some(slug) = slug {
            genres.push(GenreDto {
                name: jsoup_text(name),
                slug,
            });
        }
    }
    Ok(genres)
}
