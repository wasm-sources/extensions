use std::sync::LazyLock;

use chrono::DateTime;
use ext_common::api::{ExtraInfo, MangaStats, MangasPage, Page, SChapter, SManga, SourceError};
use ext_common::markdown::html_to_markdown;
use ext_common::metadata::comic_type_language;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

static CARD_SEL: LazyLock<Selector> = LazyLock::new(|| sel("main article.card"));
static CARD_LINK_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".card__title a"));
static IMG_SEL: LazyLock<Selector> = LazyLock::new(|| sel("img"));
static NEXT_SEL: LazyLock<Selector> = LazyLock::new(|| sel("nav.pager a[rel=\"next\"]"));
static SLUG_SEL: LazyLock<Selector> = LazyLock::new(|| sel("[data-manga-slug]"));
static INFO_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".book__info"));
static CREDIT_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".book__credit"));
static CHIPS_SEL: LazyLock<Selector> = LazyLock::new(|| sel("nav.chips a"));
static H1_SEL: LazyLock<Selector> = LazyLock::new(|| sel("h1"));
static ALT_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".book__alt"));
static COVER_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".book__cover img"));
static SYNOPSIS_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".synopsis .clamp"));
static DT_SEL: LazyLock<Selector> = LazyLock::new(|| sel("dt"));
static CHAPTER_ROW_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".chapterlist li"));
static CHAPTER_NAME_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".chapterlist__name"));
static TIME_SEL: LazyLock<Selector> = LazyLock::new(|| sel("time"));
static RELATED_CARD_SEL: LazyLock<Selector> =
    LazyLock::new(|| sel("section[aria-labelledby=\"related-title\"] article.card"));
static PAGE_IMG_SEL: LazyLock<Selector> = LazyLock::new(|| sel("figure.rpage img"));
static GENRE_OPT_SEL: LazyLock<Selector> = LazyLock::new(|| sel("select[name=\"genre\"] option"));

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

fn abs(base: &Url, raw: &str) -> Option<String> {
    base.join(raw).ok().map(String::from)
}

fn manga_from_card(card: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link = card
        .select(&CARD_LINK_SEL)
        .next()
        .ok_or_else(|| SourceError::Other("missing card link".to_owned()))?;
    let href = link.value().attr("href").unwrap_or_default();
    let slug = href.rsplit('/').next().unwrap_or_default().to_owned();
    let thumbnail_url = card
        .select(&IMG_SEL)
        .next()
        .and_then(|img| img.value().attr("src"))
        .and_then(|src| abs(base, src));
    Ok(SManga {
        url: slug,
        title: Some(text(link)),
        thumbnail_url,
        ..Default::default()
    })
}

pub(crate) fn parse_listing(html: &str, base: &Url) -> Result<MangasPage, SourceError> {
    let doc = Html::parse_document(html);
    let mangas = doc
        .select(&CARD_SEL)
        .map(|card| manga_from_card(card, base))
        .collect::<Result<Vec<_>, _>>()?;
    let has_next_page = !mangas.is_empty() && doc.select(&NEXT_SEL).next().is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn parse_reader_slug(html: &str) -> Result<String, SourceError> {
    let doc = Html::parse_document(html);
    doc.select(&SLUG_SEL)
        .next()
        .and_then(|el| el.value().attr("data-manga-slug"))
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other("missing data-manga-slug".to_owned()))
}

pub(crate) fn parse_details(html: &str, base: &Url, slug: &str) -> Result<SManga, SourceError> {
    let doc = Html::parse_document(html);
    let info = doc
        .select(&INFO_SEL)
        .next()
        .ok_or_else(|| SourceError::Other("missing .book__info".to_owned()))?;
    let credit_text = info
        .select(&CREDIT_SEL)
        .next()
        .map(text)
        .ok_or_else(|| SourceError::Other("missing .book__credit".to_owned()))?;
    let credit: Vec<&str> = credit_text.split(" \u{b7} ").collect();
    let genres: Vec<String> = info.select(&CHIPS_SEL).map(text).collect();
    let title = info
        .select(&H1_SEL)
        .next()
        .map(text)
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let alt_titles = info
        .select(&ALT_SEL)
        .next()
        .map(text)
        .filter(|s| !s.is_empty())
        .map_or_default(|s| s.split("; ").map(str::to_owned).collect());
    let thumbnail_url = doc
        .select(&COVER_SEL)
        .next()
        .and_then(|img| img.value().attr("src"))
        .and_then(|src| abs(base, src));
    let author = credit
        .iter()
        .find_map(|part| part.strip_prefix("By "))
        .map(str::to_owned);
    let status = match credit.first().copied() {
        Some("Ongoing") => 1,
        Some("Completed") => 2,
        Some("Hiatus") => 6,
        _ => 0,
    };
    let original_language = genres
        .iter()
        .find_map(|g| comic_type_language(g))
        .map(str::to_owned);
    let description = doc
        .select(&SYNOPSIS_SEL)
        .next()
        .map(|el| html_to_markdown(&el.inner_html(), base.as_str(), false))
        .filter(|md| !md.trim().is_empty());
    let extra_info = credit
        .iter()
        .find(|part| part.len() == 4 && part.bytes().all(|b| b.is_ascii_digit()))
        .map_or_default(|year| {
            vec![ExtraInfo {
                label: "Year".to_owned(),
                value: (*year).to_owned(),
            }]
        });
    let views = info
        .select(&DT_SEL)
        .find(|dt| text(*dt).contains("Views"))
        .and_then(next_element)
        .filter(|sib| sib.value().name() == "dd")
        .map(text)
        .and_then(|s| parse_count(&s));
    Ok(SManga {
        url: slug.to_owned(),
        title: Some(title),
        alt_titles,
        thumbnail_url,
        author,
        status,
        original_language,
        description,
        genres,
        extra_info,
        stats: MangaStats {
            views,
            ..Default::default()
        },
        initialized: true,
        ..Default::default()
    })
}

pub(crate) fn parse_chapters(html: &str) -> Result<Vec<SChapter>, SourceError> {
    let doc = Html::parse_document(html);
    doc.select(&CHAPTER_ROW_SEL)
        .map(|row| {
            let url = row
                .value()
                .attr("data-chapter-id")
                .unwrap_or_default()
                .to_owned();
            let name = row
                .select(&CHAPTER_NAME_SEL)
                .next()
                .map(own_text)
                .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
            let date_upload = row
                .select(&TIME_SEL)
                .next()
                .and_then(|t| t.value().attr("datetime"))
                .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
                .map_or(0, |dt| dt.timestamp_millis());
            Ok(SChapter {
                url,
                name,
                date_upload,
                number: Some("nan".to_owned()),
                ..Default::default()
            })
        })
        .collect()
}

pub(crate) fn parse_related(html: &str, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let doc = Html::parse_document(html);
    doc.select(&RELATED_CARD_SEL)
        .map(|card| manga_from_card(card, base))
        .collect()
}

pub(crate) fn parse_pages(html: &str, base: &Url) -> Vec<Page> {
    let doc = Html::parse_document(html);
    doc.select(&PAGE_IMG_SEL)
        .enumerate()
        .map(|(index, img)| {
            let image_url = img
                .value()
                .attr("src")
                .and_then(|src| abs(base, src))
                .unwrap_or_default();
            Page {
                index: i32::try_from(index).unwrap_or(0),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            }
        })
        .collect()
}

pub(crate) fn parse_genre_options(html: &str) -> Vec<(String, String)> {
    let doc = Html::parse_document(html);
    doc.select(&GENRE_OPT_SEL)
        .map(|opt| {
            (
                text(opt),
                opt.value().attr("value").unwrap_or_default().to_owned(),
            )
        })
        .collect()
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
