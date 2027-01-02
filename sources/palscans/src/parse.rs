use std::sync::LazyLock;

use ext_common::api::{ExtraInfo, MangasPage, SManga, SourceError};
use ext_common::markdown::html_to_markdown;
use ext_common::metadata::{comic_type_language, rating_from_scale};
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

static ARTICLE_SEL: LazyLock<Selector> = LazyLock::new(|| sel("main article"));
static LINK_SEL: LazyLock<Selector> = LazyLock::new(|| sel("div > a[href^=\"/series/\"]"));
static IMG_HTTP_SEL: LazyLock<Selector> = LazyLock::new(|| sel("img[src^=\"http\"]"));
static MAIN_A_SEL: LazyLock<Selector> = LazyLock::new(|| sel("main a[href]"));
static H1_SEL: LazyLock<Selector> = LazyLock::new(|| sel("h1"));
static BADGE_SEL: LazyLock<Selector> = LazyLock::new(|| sel("h1 + div > span"));
static ASIDE_DIV_SEL: LazyLock<Selector> = LazyLock::new(|| sel("aside div"));
static ASIDE_IMG_SEL: LazyLock<Selector> = LazyLock::new(|| sel("aside img[src^=\"http\"]"));
static ASIDE_SPAN_SEL: LazyLock<Selector> = LazyLock::new(|| sel("aside span"));
static DT_SEL: LazyLock<Selector> = LazyLock::new(|| sel("dt"));
static MAIN_P_SEL: LazyLock<Selector> = LazyLock::new(|| sel("main section p"));
static REL_LINK_SEL: LazyLock<Selector> =
    LazyLock::new(|| sel("section[aria-labelledby=\"recommended-title\"] li > a"));
static SPAN_SEL: LazyLock<Selector> = LazyLock::new(|| sel("span"));

fn sel(css: &str) -> Selector {
    #[expect(clippy::unwrap_used, reason = "compile-time constant CSS selector")]
    Selector::parse(css).unwrap()
}

fn text(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn own_text(el: ElementRef<'_>) -> String {
    el.children()
        .filter_map(|child| match child.value() {
            Node::Text(t) => Some(&*t.text),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn next_element(el: ElementRef<'_>) -> Option<ElementRef<'_>> {
    let mut node = el.next_sibling();
    while let Some(sib) = node {
        if let Some(elem) = ElementRef::wrap(sib) {
            return Some(elem);
        }
        node = sib.next_sibling();
    }
    None
}

fn abs(base: &Url, href: &str) -> Option<String> {
    base.join(href).ok().map(String::from)
}

fn series_slug(base: &Url, href: &str) -> Option<String> {
    let url = base.join(href).ok()?;
    url.path_segments()?.nth(1).map(str::to_owned)
}

pub(crate) fn parse_listing(html: &str, base: &Url, page: i32) -> Result<MangasPage, SourceError> {
    let doc = Html::parse_document(html);
    let mut mangas = Vec::new();
    for card in doc.select(&ARTICLE_SEL) {
        let link = card
            .select(&LINK_SEL)
            .next()
            .ok_or_else(|| SourceError::Other("missing series link".to_owned()))?;
        let href = link.value().attr("href").unwrap_or_default();
        let slug = series_slug(base, href)
            .ok_or_else(|| SourceError::Other("missing series slug".to_owned()))?;
        let thumbnail_url = card
            .select(&IMG_HTTP_SEL)
            .next()
            .and_then(|img| img.value().attr("src"))
            .and_then(|src| abs(base, src));
        mangas.push(SManga {
            url: slug,
            title: Some(text(link)),
            thumbnail_url,
            ..Default::default()
        });
    }
    let needle = format!("page={}", page + 1);
    let has_next_page = doc
        .select(&MAIN_A_SEL)
        .any(|a| a.value().attr("href").is_some_and(|h| h.contains(&needle)));
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn parse_details(
    html: &str,
    base: &Url,
    slug: &str,
    labels: (&str, &str, &str),
) -> Result<SManga, SourceError> {
    let doc = Html::parse_document(html);
    let badges: Vec<String> = doc.select(&BADGE_SEL).map(text).collect();
    let series_type = badges.first().cloned();
    let title = doc
        .select(&H1_SEL)
        .next()
        .map(text)
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let alt_titles = parse_alt_titles(&doc);
    let thumbnail_url = doc
        .select(&ASIDE_IMG_SEL)
        .next()
        .and_then(|img| img.value().attr("src"))
        .and_then(|src| abs(base, src));
    let authors = facts(&doc, "Author");
    let artists = facts(&doc, "Artist");
    let description = doc
        .select(&MAIN_P_SEL)
        .find(|p| next_element(*p).is_some_and(|sib| sib.value().name() == "dialog"))
        .map(|p| html_to_markdown(&p.inner_html(), base.as_str(), true))
        .filter(|md| !md.trim().is_empty());
    let status = match badges.get(1).map(String::as_str) {
        Some("Ongoing") => 1,
        Some("Completed") => 2,
        Some("Hiatus") => 6,
        Some("Cancelled") => 5,
        Some("Dropped") => 7,
        _ => 0,
    };
    let votes = doc
        .select(&ASIDE_SPAN_SEL)
        .find(|span| own_text(*span).contains("ratings"))
        .and_then(|span| {
            let t = text(span);
            let first = t.split(' ').next()?;
            parse_count(first)
        });
    let rating = stat(&doc, "ratings")
        .and_then(|s| s.parse::<f64>().ok())
        .and_then(|score| {
            rating_from_scale(score, 10.0, votes.and_then(|v| i32::try_from(v).ok()))
        });
    let followers = stat(&doc, "Bookmarks").and_then(|s| parse_count(&s));
    let (translator_label, scanlation_label, released_label) = labels;
    let mut extra_info = Vec::new();
    push_extra(
        &mut extra_info,
        translator_label,
        &facts(&doc, "Translator"),
    );
    push_extra(&mut extra_info, scanlation_label, &scanlations(&doc));
    push_extra(&mut extra_info, released_label, &facts(&doc, "Released"));
    Ok(SManga {
        url: slug.to_owned(),
        title: Some(title),
        alt_titles,
        thumbnail_url,
        author: (!authors.is_empty()).then(|| authors.join(", ")),
        artist: (!artists.is_empty()).then(|| artists.join(", ")),
        description,
        genres: series_type.clone().into_iter().collect(),
        status,
        original_language: series_type
            .as_deref()
            .and_then(comic_type_language)
            .map(str::to_owned),
        rating,
        stats: ext_common::api::MangaStats {
            followers,
            ..Default::default()
        },
        extra_info,
        ..Default::default()
    })
}

pub(crate) fn parse_related(html: &str, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let doc = Html::parse_document(html);
    let mut out = Vec::new();
    for card in doc.select(&REL_LINK_SEL) {
        let href = card.value().attr("href").unwrap_or_default();
        let slug = series_slug(base, href)
            .ok_or_else(|| SourceError::Other("missing related slug".to_owned()))?;
        let title = card
            .select(&SPAN_SEL)
            .next()
            .map(text)
            .ok_or_else(|| SourceError::Other("missing related title".to_owned()))?;
        let thumbnail_url = card
            .select(&IMG_HTTP_SEL)
            .next()
            .and_then(|img| img.value().attr("src"))
            .and_then(|src| abs(base, src));
        out.push(SManga {
            url: slug,
            title: Some(title),
            thumbnail_url,
            ..Default::default()
        });
    }
    Ok(out)
}

fn parse_alt_titles(doc: &Html) -> Vec<String> {
    let mut out = Vec::new();
    for div in doc.select(&ASIDE_DIV_SEL) {
        if own_text(div).contains("Alternative titles")
            && let Some(ul) = next_element(div)
            && ul.value().name() == "ul"
        {
            for child in ul.children() {
                if let Some(li) = ElementRef::wrap(child)
                    && li.value().name() == "li"
                {
                    let t = text(li);
                    if !t.is_empty() {
                        out.push(t);
                    }
                }
            }
        }
    }
    out
}

fn facts(doc: &Html, label: &str) -> Vec<String> {
    let mut out = Vec::new();
    for dt in doc.select(&DT_SEL) {
        if own_text(dt).contains(label)
            && let Some(dd) = next_element(dt)
            && dd.value().name() == "dd"
        {
            let t = text(dd);
            if !t.is_empty() {
                out.push(t);
            }
        }
    }
    out
}

fn scanlations(doc: &Html) -> Vec<String> {
    let mut out = Vec::new();
    for dt in doc.select(&DT_SEL) {
        if own_text(dt).contains("Scanlation")
            && let Some(dd) = next_element(dt)
            && dd.value().name() == "dd"
        {
            for child in dd.children() {
                if let Some(a) = ElementRef::wrap(child)
                    && a.value().name() == "a"
                {
                    let t = text(a);
                    if !t.is_empty() {
                        out.push(t);
                    }
                }
            }
        }
    }
    out
}

fn stat(doc: &Html, label: &str) -> Option<String> {
    doc.select(&ASIDE_SPAN_SEL)
        .find(|span| {
            next_element(*span)
                .is_some_and(|sib| sib.value().name() == "span" && own_text(sib).contains(label))
        })
        .map(text)
}

fn push_extra(out: &mut Vec<ExtraInfo>, label: &str, values: &[String]) {
    if !values.is_empty() {
        out.push(ExtraInfo {
            label: label.to_owned(),
            value: values.join(", "),
        });
    }
}

fn parse_count(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let raw = text.get(start..)?;
    let end = raw
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, ',' | '.'))
        .unwrap_or(raw.len());
    let digits = raw.get(..end)?;
    let scale = match raw
        .get(end..)?
        .trim_start()
        .chars()
        .next()
        .unwrap_or(' ')
        .to_ascii_lowercase()
    {
        'k' => 3,
        'm' => 6,
        'b' => 9,
        _ => 0,
    };
    if scale == 0 {
        return digits.replace([',', '.'], "").parse().ok();
    }
    let (whole, fraction) = digits.split_once([',', '.']).unwrap_or((digits, ""));
    let padded = format!("{fraction:0<scale$}");
    format!("{whole}{}", padded.get(..scale)?).parse().ok()
}
