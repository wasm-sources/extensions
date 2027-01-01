use std::sync::LazyLock;

use chrono::DateTime;
use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use url::Url;

use crate::html::{abs_url, img_src, jsoup_text, segments, selector};

const ENTRY_SELECTOR: &str = "article.gallery-item";
const ENTRY_LINK_SELECTOR: &str = "a.gallery-link";
const ENTRY_TITLE_SELECTOR: &str = "h3";
const ENTRY_IMAGE_SELECTOR: &str = "img.gallery-img";
const ENTRY_AUTHOR_SELECTOR: &str = "span.badge:not(.bg-dark)";
const TITLE_SELECTOR: &str = "h1";
const MODEL_SELECTOR: &str = "a[href^=\"/model/\"]";
const COSPLAY_SELECTOR: &str = "a[href^=\"/cosplay/\"]";
const FANDOM_SELECTOR: &str = "a[href^=\"/fandom/\"]";
const PAGE_SELECTOR: &str =
    "#photos a[href^=\"/images/\"], #photos a[href^=\"https://ososedki.com/images/\"]";
const COVER_SELECTOR: &str = "meta[property=og:image]";

const SUPPORTED_FILTER_TYPES: &[&str] = &["model", "cosplay", "fandom"];

static ALBUM_ID_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(-?[0-9]+)_([0-9]+)$").ok());
static DATE_PUBLISHED_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#""datePublished":"([^"]+)""#).ok());
static TITLE_SUFFIX_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\s*\([0-9]+\s+leaked\s+photos\)\s+from\s+Onlyfans,\s+Patreon\s+and\s+Fansly\s*$",
    )
    .ok()
});

pub(crate) fn album_id_from_url(url: &Url) -> Option<String> {
    let segments: Vec<String> = segments(url)
        .into_iter()
        .map(|segment| segment.trim().to_owned())
        .collect();
    let index = segments.iter().position(|segment| segment == "photos")?;
    let album_id = segments.get(index + 1)?;
    ALBUM_ID_RE
        .as_ref()
        .is_some_and(|regex| regex.is_match(album_id))
        .then(|| album_id.clone())
}

pub(crate) fn type_and_value(url: &Url) -> Option<(String, String)> {
    let segments: Vec<String> = segments(url)
        .into_iter()
        .map(|segment| segment.trim().to_owned())
        .collect();
    if segments.len() < 2 {
        return None;
    }
    let kind = segments.first()?.clone();
    if !SUPPORTED_FILTER_TYPES.contains(&kind.as_str()) {
        return None;
    }
    let value = segments.get(1)?.replace('+', " ").trim().to_owned();
    (!value.is_empty()).then_some((kind, value))
}

pub(crate) fn albums(html: &str, base: &Url, has_more: bool) -> Result<MangasPage, SourceError> {
    let document = Html::parse_document(html);
    let item_css = selector(ENTRY_SELECTOR)?;
    let link_css = selector(ENTRY_LINK_SELECTOR)?;
    let mut mangas = Vec::new();
    for item in document.select(&item_css) {
        if item.select(&link_css).next().is_none() {
            continue;
        }
        mangas.push(entry_manga(item, &link_css, base)?);
    }
    Ok(MangasPage {
        mangas,
        has_next_page: has_more,
    })
}

fn entry_manga(
    item: ElementRef<'_>,
    link_css: &Selector,
    base: &Url,
) -> Result<SManga, SourceError> {
    let link = item.select(link_css).next().ok_or_else(|| {
        SourceError::Other("Unable to parse album URL from listing element".to_owned())
    })?;
    let href = abs_url(base, link, "href");
    let album_url = Url::parse(&href).map_err(|_error| {
        SourceError::Other(format!(
            "Unable to parse album URL from listing element: {href}"
        ))
    })?;
    let album_id = album_id_from_url(&album_url)
        .ok_or_else(|| SourceError::Other(format!("Unable to parse album id from URL: {href}")))?;
    let image_css = selector(ENTRY_IMAGE_SELECTOR)?;
    let title_css = selector(ENTRY_TITLE_SELECTOR)?;
    let title = item
        .select(&title_css)
        .next()
        .map(jsoup_text)
        .map_or_else(String::new, |text| text.trim().to_owned());
    let title = if title.is_empty() {
        item.select(&image_css)
            .next()
            .and_then(|image| image.attr("alt"))
            .map(|alt| alt.split_once(" nude.").map_or(alt, |(head, _)| head))
            .map_or_else(String::new, |alt| alt.trim().to_owned())
    } else {
        title
    };
    if title.is_empty() {
        return Err(SourceError::Other(format!(
            "Title is missing for album id: {album_id}"
        )));
    }
    let thumbnail_url = item
        .select(&image_css)
        .next()
        .and_then(|image| img_src(base, image));
    let author_css = selector(ENTRY_AUTHOR_SELECTOR)?;
    let author = item
        .select(&author_css)
        .next()
        .map(jsoup_text)
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());
    Ok(SManga {
        url: album_id,
        title: Some(title),
        artist: None,
        author,
        description: None,
        genre: None,
        status: 2,
        thumbnail_url,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) fn details(
    document: &Html,
    album_id: &str,
    base: &Url,
) -> Result<(SManga, SChapter), SourceError> {
    let model_tags = tags(document, MODEL_SELECTOR)?;
    let cosplay_tags = tags(document, COSPLAY_SELECTOR)?;
    let fandom_tags = tags(document, FANDOM_SELECTOR)?;
    let mut leading: Vec<String> = Vec::new();
    for tags in [&model_tags, &cosplay_tags, &fandom_tags] {
        if let Some(first) = tags.first() {
            leading.push(first.clone());
        }
    }
    let joined = leading.join(" - ");
    let title = if joined.trim().is_empty() {
        fallback_title(document)?
    } else {
        joined
    };
    if title.trim().is_empty() {
        return Err(SourceError::Other(format!(
            "Title is missing for album id: {album_id}"
        )));
    }
    let mut genre_tags = model_tags.clone();
    genre_tags.extend(cosplay_tags.iter().cloned());
    genre_tags.extend(fandom_tags.iter().cloned());
    let mut distinct: Vec<String> = Vec::new();
    for tag in genre_tags {
        if !distinct.contains(&tag) {
            distinct.push(tag);
        }
    }
    let genre = distinct.join(", ");
    let cover = cover_from_album_id(album_id)
        .or_else(|| {
            let image_css = selector(ENTRY_IMAGE_SELECTOR).ok()?;
            document
                .select(&image_css)
                .next()
                .and_then(|image| img_src(base, image))
        })
        .or_else(|| {
            let meta_css = selector(COVER_SELECTOR).ok()?;
            document
                .select(&meta_css)
                .next()
                .map(|meta| meta.attr("content").unwrap_or("").to_owned())
        });
    let manga = SManga {
        url: album_id.to_owned(),
        title: Some(title),
        artist: join_or_none(&cosplay_tags),
        author: join_or_none(&model_tags),
        description: None,
        genre: Some(genre).filter(|value| !value.is_empty()),
        status: 2,
        thumbnail_url: cover,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    };
    let chapter = SChapter {
        url: album_id.to_owned(),
        name: "Gallery".to_owned(),
        chapter_number: 0.0,
        scanlator: None,
        date_upload: upload_date(document),
        memo: Map::new(),
        ..Default::default()
    };
    Ok((manga, chapter))
}

pub(crate) fn pages(document: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let css = selector(PAGE_SELECTOR)?;
    let mut urls: Vec<String> = Vec::new();
    for link in document.select(&css) {
        let url = abs_url(base, link, "href");
        if !url.is_empty() && !urls.contains(&url) {
            urls.push(url);
        }
    }
    urls.sort_by_key(|url| page_number(url));
    Ok(urls
        .into_iter()
        .enumerate()
        .map(|(index, url)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(url),
            music_key: None,
        })
        .collect())
}

fn tags(document: &Html, css: &str) -> Result<Vec<String>, SourceError> {
    let css = selector(css)?;
    let mut out: Vec<String> = Vec::new();
    for text in document.select(&css).map(jsoup_text) {
        let text = text.trim().to_owned();
        if !text.is_empty() && !out.contains(&text) {
            out.push(text);
        }
    }
    Ok(out)
}

fn fallback_title(document: &Html) -> Result<String, SourceError> {
    let css = selector(TITLE_SELECTOR)?;
    let Some(title) = document.select(&css).next().map(jsoup_text) else {
        return Ok(String::new());
    };
    let trimmed = title.trim();
    let replaced = TITLE_SUFFIX_RE.as_ref().map_or_else(
        || trimmed.to_owned(),
        |regex| regex.replace(trimmed, "").into_owned(),
    );
    Ok(replaced.trim().to_owned())
}

fn join_or_none(tags: &[String]) -> Option<String> {
    let joined = tags.join(", ");
    (!joined.trim().is_empty()).then_some(joined)
}

fn cover_from_album_id(album_id: &str) -> Option<String> {
    let captures = ALBUM_ID_RE.as_ref()?.captures(album_id)?;
    let owner_id = captures.get(1)?.as_str();
    let post_id = captures.get(2)?.as_str();
    let mut url = Url::parse("https://ososedki.com").ok()?;
    let mut builder = url.path_segments_mut().ok()?;
    builder.push("images").push("albums").push(owner_id);
    builder.push(&format!("{post_id}.webp"));
    drop(builder);
    Some(url.into())
}

fn upload_date(document: &Html) -> i64 {
    let Ok(css) = selector("script[type=\"application/ld+json\"]") else {
        return 0;
    };
    let Some(script) = document.select(&css).find(|script| {
        DATE_PUBLISHED_RE
            .as_ref()
            .is_some_and(|regex| regex.is_match(&script.text().collect::<String>()))
    }) else {
        return 0;
    };
    let data: String = script.text().collect();
    let Some(raw) = DATE_PUBLISHED_RE
        .as_ref()
        .and_then(|regex| regex.captures(&data))
        .and_then(|captures| captures.get(1).map(|value| value.as_str().to_owned()))
    else {
        return 0;
    };
    DateTime::parse_from_rfc3339(&raw).map_or(0, |date| date.timestamp_millis())
}

fn page_number(url: &str) -> i32 {
    Url::parse(url)
        .ok()
        .and_then(|url| segments(&url).last().cloned())
        .and_then(|segment| segment.split_once('.').map(|(head, _)| head.to_owned()))
        .and_then(|number| number.parse::<i32>().ok())
        .unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_album_id_after_the_photos_segment() {
        let url = Url::parse("https://ososedki.com/photos/-196439351_282852958").expect("url");
        assert_eq!(
            album_id_from_url(&url).as_deref(),
            Some("-196439351_282852958")
        );
        let other = Url::parse("https://ososedki.com/photos/not-an-id").expect("url");
        assert_eq!(album_id_from_url(&other), None);
    }

    #[test]
    fn reads_the_filter_type_and_value() {
        let url = Url::parse("https://ososedki.com/model/Some+Model").expect("url");
        assert_eq!(
            type_and_value(&url),
            Some(("model".to_owned(), "Some Model".to_owned()))
        );
        let unsupported = Url::parse("https://ososedki.com/photos/1_2").expect("url");
        assert_eq!(type_and_value(&unsupported), None);
    }

    #[test]
    fn builds_the_cover_from_the_album_id() {
        assert_eq!(
            cover_from_album_id("-196439351_282852958").as_deref(),
            Some("https://ososedki.com/images/albums/-196439351/282852958.webp")
        );
        assert_eq!(cover_from_album_id("nope"), None);
    }

    #[test]
    fn sorts_pages_by_their_number() {
        assert_eq!(
            page_number("https://ososedki.com/images/a/1280/x/457262383.webp"),
            457_262_383
        );
        assert_eq!(
            page_number("https://ososedki.com/images/a/1280/x/cover.webp"),
            i32::MAX
        );
    }

    #[test]
    fn reads_the_upload_date_from_the_json_ld_script() {
        let document = Html::parse_document(
            r#"<script type="application/ld+json">{"@type":"ImageObject","datePublished":"2022-02-10T18:49:59+00:00"}</script>"#,
        );
        let css = selector("script[type=\"application/ld+json\"]").expect("selector");
        let text: String = document
            .select(&css)
            .next()
            .map_or_else(String::new, |script| script.text().collect());
        assert_eq!(
            text,
            r#"{"@type":"ImageObject","datePublished":"2022-02-10T18:49:59+00:00"}"#
        );
        assert_eq!(upload_date(&document), 1_644_518_999_000);
    }

    #[test]
    fn drops_the_leaked_photos_suffix_from_a_title() {
        let document = Html::parse_document(
            "<h1>Some One (56 leaked photos) from Onlyfans, Patreon and Fansly</h1>",
        );
        assert_eq!(fallback_title(&document).expect("title"), "Some One");
    }
}
