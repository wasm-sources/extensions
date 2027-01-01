use ext_common::api::{SChapter, SManga, SourceError, UpdateStrategy};
use scraper::{ElementRef, Html};
use serde::Deserialize;
use serde_json::Map;
use url::Url;

use crate::Section;
use crate::html::{abs_url, closest, has_class, jsoup_text, parse_selector, strip_domain};
use crate::markdown::MarkdownDescription;

pub(crate) const GALLERY: &str = ".sqs-block-gallery";
#[derive(Deserialize)]
pub(crate) struct SearchResponse {
    #[serde(rename = "totalCount")]
    pub total_count: i64,
    pub items: Vec<SearchItem>,
}

#[derive(Deserialize)]
pub(crate) struct SearchItem {
    title: String,
    #[serde(rename = "itemUrl")]
    item_url: String,
    #[serde(rename = "imageUrl")]
    image_url: Option<String>,
}

pub(crate) struct Item {
    pub title: String,
    pub asset_url: Option<String>,
    pub publish_on: i64,
    pub body: String,
    pub tags: Vec<String>,
    pub categories: Vec<String>,
}

fn invalid(what: &str) -> SourceError {
    SourceError::Other(format!("invalid item json: {what}"))
}

fn string_list(value: Option<&serde_json::Value>, field: &str) -> Result<Vec<String>, SourceError> {
    let array = value
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| invalid(field))?;
    Ok(array
        .iter()
        .filter_map(serde_json::Value::as_str)
        .map(str::to_owned)
        .collect())
}

impl Item {
    pub(crate) fn parse(text: &str) -> Result<Self, SourceError> {
        let root: serde_json::Value =
            serde_json::from_str(text).map_err(|error| invalid(&error.to_string()))?;
        let item = root.get("item").ok_or_else(|| invalid("item"))?;
        let title = item
            .get("title")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| invalid("title"))?
            .to_owned();
        let publish_on = item
            .get("publishOn")
            .and_then(serde_json::Value::as_i64)
            .ok_or_else(|| invalid("publishOn"))?;
        let body = item
            .get("body")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| invalid("body"))?
            .to_owned();
        Ok(Self {
            title,
            asset_url: item
                .get("assetUrl")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            publish_on,
            body,
            tags: string_list(item.get("tags"), "tags")?,
            categories: string_list(item.get("categories"), "categories")?,
        })
    }
}

fn named_entity(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some('\u{A0}'),
        _ => None,
    }
}

pub(crate) fn unescape_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        let tail = &rest[index..];
        let entity_end = tail.find(';').filter(|end| *end <= 10);
        let Some(end) = entity_end else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..end];
        let decoded = entity
            .strip_prefix("#x")
            .or_else(|| entity.strip_prefix("#X"))
            .and_then(|hex| u32::from_str_radix(hex, 16).ok())
            .and_then(char::from_u32)
            .or_else(|| {
                entity
                    .strip_prefix('#')
                    .and_then(|digits| digits.parse::<u32>().ok())
                    .and_then(char::from_u32)
            })
            .or_else(|| named_entity(entity));
        if let Some(character) = decoded {
            out.push(character);
            rest = &tail[end + 1..];
        } else {
            out.push('&');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out.trim().to_owned()
}

pub(crate) fn cover_url(url: &str) -> String {
    let Ok(mut parsed) = Url::parse(url) else {
        return url.to_owned();
    };
    let mut replaced = false;
    let mut pairs: Vec<(String, String)> = parsed
        .query_pairs()
        .map(|(key, value)| {
            if key == "format" {
                replaced = true;
                ("format".to_owned(), "750w".to_owned())
            } else {
                (key.into_owned(), value.into_owned())
            }
        })
        .collect();
    if !replaced {
        pairs.push(("format".to_owned(), "750w".to_owned()));
    }
    parsed.set_query(None);
    if !pairs.is_empty() {
        parsed.query_pairs_mut().extend_pairs(pairs);
    }
    parsed.to_string()
}

fn title_of(el: ElementRef<'_>) -> String {
    unescape_entities(&jsoup_text(el))
}

pub(crate) fn is_post_path(url: &Url) -> bool {
    let segments: Vec<&str> = url
        .path_segments()
        .into_iter()
        .flatten()
        .filter(|segment| !segment.is_empty())
        .collect();
    matches!(segments.as_slice(), [section,_] if Section::of(section).is_some())
}

pub(crate) fn post_card(article: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link_selector = parse_selector("h1.entry-title a")?;
    let link = article
        .select(&link_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing post link".to_owned()))?;
    let image_selector = parse_selector(".excerpt-thumb img")?;
    let thumbnail_url = article
        .select(&image_selector)
        .next()
        .map(|image| abs_url(base, image, "data-image"))
        .filter(|url| !url.is_empty())
        .map(|url| cover_url(&url));
    Ok(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(title_of(link)),
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        ..SManga::default()
    })
}

pub(crate) fn parse_listing(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let article_selector = parse_selector("article.hentry")?;
    doc.select(&article_selector)
        .map(|article| post_card(article, base))
        .collect()
}

pub(crate) fn next_page(doc: &Html, base: &Url) -> Option<String> {
    let selector = parse_selector("a#nextLink").ok()?;
    let link = doc.select(&selector).next()?;
    let href = abs_url(base, link, "href");
    (!href.is_empty()).then_some(href)
}

pub(crate) fn search_item(item: &SearchItem) -> Option<SManga> {
    let resolved = crate::resolve(&item.item_url)?;
    if !is_post_path(&resolved) {
        return None;
    }
    let thumbnail_url = item
        .image_url
        .as_deref()
        .map(|url| url.strip_suffix('/').unwrap_or(url))
        .filter(|url| !url.is_empty())
        .map(cover_url);
    Some(SManga {
        url: item.item_url.clone(),
        title: Some(unescape_entities(&item.title)),
        thumbnail_url,
        ..SManga::default()
    })
}

pub(crate) fn image_urls(body: &Html, base: &Url) -> Result<Vec<String>, SourceError> {
    let image_selector = parse_selector("img[data-image]")?;
    let slideshow_selector = parse_selector(".sqs-gallery-block-slideshow")?;
    let link_selector = parse_selector("a[href]")?;
    let mut images = Vec::new();
    for image in body.select(&image_selector) {
        if let Some(gallery) = closest(image, GALLERY) {
            if gallery.select(&slideshow_selector).next().is_none() {
                images.push(abs_url(base, image, "data-image"));
            }
            continue;
        }
        if !has_attr_ancestor(
            image,
            "data-definition-name",
            "website.components.imageLayout",
        ) {
            continue;
        }
        let block = closest(image, ".sqs-block")
            .ok_or_else(|| SourceError::Other("image outside a block".to_owned()))?;
        if block.select(&link_selector).next().is_none() {
            images.push(abs_url(base, image, "data-image"));
        }
    }
    Ok(images)
}

fn has_attr_ancestor(el: ElementRef<'_>, name: &str, value: &str) -> bool {
    el.ancestors()
        .filter_map(ElementRef::wrap)
        .any(|ancestor| ancestor.attr(name) == Some(value))
}

fn distinct(values: Vec<String>) -> Vec<String> {
    let mut unique: Vec<String> = Vec::new();
    for value in values {
        if !unique.contains(&value) {
            unique.push(value);
        }
    }
    unique
}

pub(crate) fn parse_details(
    item: &Item,
    manga: &SManga,
    section: &Section,
    base: &Url,
) -> Result<(SManga, SChapter), SourceError> {
    let body = Html::parse_fragment(&item.body);
    let intro_selector = parse_selector(".sqs-block-html, .sqs-block-gallery")?;
    let intro: Vec<ElementRef<'_>> = body
        .select(&intro_selector)
        .skip_while(|element| !has_class(*element, "sqs-block-html"))
        .take_while(|element| has_class(*element, "sqs-block-html"))
        .collect();

    let images = image_urls(&body, base)?;
    let mut description = MarkdownDescription::default();
    description.info(&[format!("{} images", images.len())]);
    for element in intro {
        description.description_html(Some(element), base);
    }

    let captions: Vec<_> = body
        .select(&parse_selector(&format!("{GALLERY} .image-slide-title"))?)
        .map(|caption| {
            jsoup_text(caption)
                .replace('\u{200E}', "")
                .trim()
                .to_owned()
        })
        .collect();
    let title = unescape_entities(&item.title);
    let author = if section.title_is_artist {
        Some(title.clone())
    } else if section.is_winners() {
        let unique = distinct(captions.clone());
        (!unique.is_empty()).then(|| unique.join(", "))
    } else {
        None
    };

    let mut genres = vec![section.title.to_owned()];
    genres.extend(item.categories.iter().cloned());
    genres.extend(item.tags.iter().cloned());

    let details = SManga {
        url: manga.url.clone(),
        title: Some(title),
        author,
        genre: Some(distinct(genres).join(", ")),
        extra_info: [("Artists", Some(distinct(captions).join(", ")))]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|v| !v.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.into(),
                        value,
                    })
            })
            .collect(),
        description: description.build(),
        thumbnail_url: item
            .asset_url
            .as_deref()
            .filter(|url| !url.is_empty())
            .map(cover_url)
            .or_else(|| manga.thumbnail_url.clone()),
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: true,
        ..SManga::default()
    };

    let chapter = SChapter {
        url: manga.url.clone(),
        name: "Gallery".to_owned(),
        date_upload: item.publish_on,
        memo: Map::new(),
        ..SChapter::default()
    };
    Ok((details, chapter))
}
