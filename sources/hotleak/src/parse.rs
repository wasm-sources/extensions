use std::collections::HashSet;
use std::sync::LazyLock;

use ext_common::api::{ContentRating, ExtraInfo, MangasPage, SManga};
use ext_common::markdown::MarkdownDescription;
use scraper::{ElementRef, Html, Selector};
use url::Url;

const RESERVED_PATHS: &[&str] = &["hot", "photos", "videos", "creators", "search", "usc2257"];

fn sel(css: &str) -> Selector {
    #[expect(clippy::unwrap_used, reason = "compile-time constant CSS selector")]
    Selector::parse(css).unwrap()
}

static CARD_SEL: LazyLock<Selector> =
    LazyLock::new(|| sel("#content-wrapper article.movie-item > a[href]"));
static NAME_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".movie-name h3"));
static THUMB_SEL: LazyLock<Selector> = LazyLock::new(|| sel("img.post-thumbnail"));
static NEXT_SEL: LazyLock<Selector> = LazyLock::new(|| sel("#pagination a[rel=next]"));
static MEDIA_SEL: LazyLock<Selector> = LazyLock::new(|| sel("#media"));
static ACTOR_NAME_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".actor-name h1"));
static HANDLE_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".actor-movie span"));
static TAB_SEL: LazyLock<Selector> = LazyLock::new(|| sel("#myTab .nav-link"));
static MODEL_THUMB_SEL: LazyLock<Selector> = LazyLock::new(|| sel("img.model-thumbnail"));
static META_DESC_SEL: LazyLock<Selector> = LazyLock::new(|| sel("meta[name=description]"));

pub(crate) fn is_reserved(segment: &str) -> bool {
    RESERVED_PATHS.contains(&segment)
}

fn abs_url(base: &Url, raw: &str) -> Option<String> {
    if raw.trim().is_empty() {
        return None;
    }
    base.join(raw).ok().map(String::from)
}

fn creator_slug(card: ElementRef<'_>, base: &Url) -> Option<String> {
    let href = card.value().attr("href")?;
    let parsed = base.join(href).ok()?;
    let seg = parsed.path_segments()?.find(|s| !s.is_empty())?;
    (!is_reserved(seg)).then(|| seg.to_owned())
}

fn element_text(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn parse_creators(html: &str, base: &Url) -> MangasPage {
    let doc = Html::parse_document(html);
    let mut mangas = Vec::new();
    for card in doc.select(&CARD_SEL) {
        let Some(slug) = creator_slug(card, base) else {
            continue;
        };
        let Some(title) = card.select(&NAME_SEL).next().map(element_text) else {
            continue;
        };
        let thumbnail_url = card
            .select(&THUMB_SEL)
            .next()
            .and_then(|img| img.value().attr("src"))
            .and_then(|src| abs_url(base, src));
        mangas.push(SManga {
            url: slug,
            title: Some(title),
            thumbnail_url,
            ..Default::default()
        });
    }
    let has_next_page = doc.select(&NEXT_SEL).next().is_some();
    MangasPage {
        mangas,
        has_next_page,
    }
}

pub(crate) fn parse_latest(html: &str, base: &Url) -> MangasPage {
    let doc = Html::parse_document(html);
    let mut seen = HashSet::new();
    let mut mangas = Vec::new();
    for card in doc.select(&CARD_SEL) {
        let Some(slug) = creator_slug(card, base) else {
            continue;
        };
        if !seen.insert(slug.clone()) {
            continue;
        }
        let thumbnail_url = card
            .select(&THUMB_SEL)
            .next()
            .and_then(|img| img.value().attr("src"))
            .and_then(|src| abs_url(base, src));
        mangas.push(SManga {
            title: Some(format!("@{slug}")),
            url: slug,
            thumbnail_url,
            ..Default::default()
        });
    }
    let has_next_page = doc.select(&NEXT_SEL).next().is_some();
    MangasPage {
        mangas,
        has_next_page,
    }
}

pub(crate) fn parse_details(html: &str, slug: &str, base: &Url) -> Option<SManga> {
    let doc = Html::parse_document(html);
    doc.select(&MEDIA_SEL).next()?;
    let title = doc
        .select(&ACTOR_NAME_SEL)
        .next()
        .map(element_text)
        .filter(|s| !s.is_empty())?;
    let handle = doc
        .select(&HANDLE_SEL)
        .next()
        .map(element_text)
        .filter(|s| !s.is_empty());
    let mut extra_info = Vec::new();
    if let Some(ref handle_val) = handle {
        extra_info.push(ExtraInfo {
            label: "Handle".to_owned(),
            value: handle_val.clone(),
        });
    }
    for tab in doc.select(&TAB_SEL) {
        let text = element_text(tab);
        if let Some((before, after)) = text.split_once(" (") {
            let label = before.trim();
            let count = after.split(')').next().unwrap_or("").trim();
            if !label.is_empty() && !count.is_empty() {
                extra_info.push(ExtraInfo {
                    label: label.to_owned(),
                    value: count.to_owned(),
                });
            }
        }
    }
    let thumbnail_url = doc
        .select(&MODEL_THUMB_SEL)
        .next()
        .and_then(|img| img.value().attr("src"))
        .and_then(|src| abs_url(base, src));
    let raw_desc = doc
        .select(&META_DESC_SEL)
        .next()
        .and_then(|meta| meta.value().attr("content"));
    let mut md = MarkdownDescription::default();
    if let Some(raw_desc) = raw_desc {
        md.description_text(raw_desc);
    }
    let description = md.build();
    Some(SManga {
        url: slug.to_owned(),
        title: Some(title),
        author: handle.map(|h| h.strip_prefix('@').unwrap_or(&h).to_owned()),
        thumbnail_url,
        description,
        extra_info,
        content_rating: Some(ContentRating::Adults),
        initialized: true,
        ..Default::default()
    })
}

pub(crate) fn parse_entry_image(html: &str, id: &str, thumbnail: bool) -> Option<String> {
    let doc = Html::parse_document(html);
    let selector = Selector::parse(&format!(".light-gallery-item[data-title=\"{id}\"]")).ok()?;
    let item = doc.select(&selector).next()?;
    if thumbnail {
        return item
            .value()
            .attr("data-thumb")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
    if let Some(src) = item
        .value()
        .attr("data-src")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(src.to_owned());
    }
    let video = item
        .value()
        .attr("data-video")
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let parsed: serde_json::Value = serde_json::from_str(video).ok()?;
    parsed
        .get("attributes")?
        .get("poster")?
        .as_str()
        .map(str::to_owned)
}
