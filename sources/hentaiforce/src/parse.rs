use std::collections::BTreeMap;
use std::sync::LazyLock;

use ext_common::api::{MangasPage, Page, SManga, SourceError, UpdateStrategy};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde::Deserialize;
use serde_json::Map;
use url::Url;

use crate::html::{
    abs_url, attr_or_null, contains_own_text, jsoup_text, next_page_selector, own_text,
    parse_selector,
};
use crate::markdown::Description;

const GALLERY_SELECTOR: &str = ".listing-galleries-container .gallery";
const GALLERY_LINK_SELECTOR: &str = ".gallery-name a";
const THUMBNAIL_SELECTOR: &str = ".gallery-thumb img";

static READER_PAGES_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"readerPages\s*=\s*JSON\.parse\(atob\("([^"]+)"#).ok());

pub(crate) fn parse_gallery_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let gallery_selector = parse_selector(GALLERY_SELECTOR)?;
    let mut mangas = Vec::new();
    for element in doc.select(&gallery_selector) {
        if !has_view_link(element)? {
            continue;
        }
        mangas.push(to_manga(element, base)?);
    }
    let next = next_page_selector()?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next).next().is_some(),
    })
}

pub(crate) fn parse_manga_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let info_selector = parse_selector("#gallery-main-info")?;
    let info = doc
        .select(&info_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing gallery info".to_owned()))?;
    let title_selector = parse_selector("h1")?;
    let title = info
        .select(&title_selector)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing gallery title".to_owned()))?;
    let cover_selector = parse_selector("#gallery-main-cover img")?;
    let thumbnail_url = doc
        .select(&cover_selector)
        .next()
        .and_then(|element| attr_or_null(base, element, "data-src"));
    let artists = links(info, "Artists")?.join(", ");
    let artist = non_empty(&artists);
    let category = links(info, "Category")?;
    let tags = links(info, "Tags")?;
    let mut genres: Vec<String> = category;
    for tag in tags {
        if !genres.contains(&tag) {
            genres.push(tag);
        }
    }
    let genre = non_empty(&genres.join(", "));
    Ok(SManga {
        url: String::new(),
        title: Some(title),
        artist: artist.clone(),
        author: artist,
        description: description(info)?,
        genre,
        status: 2,
        thumbnail_url,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: true,
        memo: Map::new(),
        extra_info: extra_info(info)?,
        ..Default::default()
    })
}

pub(crate) fn reader_payload(doc: &Html) -> Result<String, SourceError> {
    let script_selector = parse_selector("script")?;
    let Some(regex) = READER_PAGES_RE.as_ref() else {
        return Err(SourceError::Other("invalid reader regex".to_owned()));
    };
    for script in doc.select(&script_selector) {
        let data: String = script.text().collect();
        if let Some(captures) = regex.captures(&data)
            && let Some(encoded) = captures.get(1)
        {
            return Ok(encoded.as_str().to_owned());
        }
    }
    Err(SourceError::Other("missing reader pages".to_owned()))
}

pub(crate) fn parse_reader_pages(encoded: &str) -> Result<Vec<Page>, SourceError> {
    let decoded = decode_base64(encoded)?;
    let dto: ReaderDto = serde_json::from_str(&decoded)
        .map_err(|error| SourceError::Other(format!("invalid reader pages: {error}")))?;
    let ReaderDto {
        base_uri_img,
        pages,
    } = dto;
    let mut sorted = BTreeMap::new();
    for (key, page) in pages {
        let index = key
            .parse::<i32>()
            .map_err(|error| SourceError::Other(format!("invalid page key {key}: {error}")))?;
        sorted.insert(index, page);
    }
    Ok(sorted
        .into_values()
        .enumerate()
        .map(|(position, page)| Page {
            index: i32::try_from(position).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(page.image_url(&base_uri_img)),
            music_key: None,
        })
        .collect())
}

fn decode_base64(encoded: &str) -> Result<String, SourceError> {
    use base64::Engine as _;
    let compact: String = encoded.chars().filter(|ch| !ch.is_whitespace()).collect();
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&compact)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&compact))
        .map_err(|error| SourceError::Other(format!("invalid base64: {error}")))?;
    Ok(String::from_utf8_lossy(&decoded).into_owned())
}

fn non_empty(value: &str) -> Option<String> {
    if value.is_empty() {
        None
    } else {
        Some(value.to_owned())
    }
}

fn has_view_link(element: ElementRef<'_>) -> Result<bool, SourceError> {
    let link_selector = parse_selector(GALLERY_LINK_SELECTOR)?;
    Ok(element.select(&link_selector).any(|link| {
        link.attr("href")
            .is_some_and(|href| href.contains("/view/"))
    }))
}

fn to_manga(element: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link_selector = parse_selector(GALLERY_LINK_SELECTOR)?;
    let link = element
        .select(&link_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing gallery link".to_owned()))?;
    let href = abs_url(base, link, "href");
    let parsed = Url::parse(&href)
        .map_err(|error| SourceError::Other(format!("invalid gallery url {href}: {error}")))?;
    let id = parsed
        .path_segments()
        .and_then(|mut segments| segments.nth(1))
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other(format!("gallery url has no id: {href}")))?;
    let thumbnail_selector = parse_selector(THUMBNAIL_SELECTOR)?;
    let thumbnail_url = element
        .select(&thumbnail_selector)
        .next()
        .and_then(|image| attr_or_null(base, image, "data-src"))
        .map(|url| url.replace("-thumb.", "-cover."));
    Ok(SManga {
        url: id,
        title: Some(jsoup_text(link)),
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
}

fn links(info: ElementRef<'_>, label: &str) -> Result<Vec<String>, SourceError> {
    let container_selector = parse_selector(".tag-container")?;
    let link_selector = parse_selector("a.tag-btn")?;
    let needle = format!("{label}:");
    let mut values = Vec::new();
    for container in info.select(&container_selector) {
        if !contains_own_text(container, &needle) {
            continue;
        }
        values.extend(container.select(&link_selector).map(own_text));
    }
    Ok(values)
}

fn field(info: ElementRef<'_>, label: &str) -> Result<Option<String>, SourceError> {
    let container_selector = parse_selector(".tag-container")?;
    let needle = format!("{label}:");
    let Some(container) = info
        .select(&container_selector)
        .find(|element| contains_own_text(*element, &needle))
    else {
        return Ok(None);
    };
    let text = own_text(container);
    let value = text.strip_prefix(&needle).unwrap_or(&text).trim();
    Ok(non_empty(value))
}

fn description(info: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    let mut description = Description::default();
    for label in ["Parodies", "Characters", "Languages"] {
        let values = links(info, label)?.join(", ");
        description.field(label, Some(&values));
    }
    description.field("Pages", field(info, "Pages")?.as_deref());
    Ok(description.build())
}

fn extra_info(info: ElementRef<'_>) -> Result<Vec<ext_common::api::ExtraInfo>, SourceError> {
    let mut out = Vec::new();
    for label in ["Parodies", "Characters"] {
        let values = links(info, label)?;
        if !values.is_empty() {
            out.push(ext_common::api::ExtraInfo {
                label: label.to_owned(),
                value: values.join(", "),
            });
        }
    }
    if let Some(pages) = field(info, "Pages")? {
        out.push(ext_common::api::ExtraInfo {
            label: "Pages".to_owned(),
            value: pages,
        });
    }
    let languages = links(info, "Languages")?;
    if !languages.is_empty() {
        out.push(ext_common::api::ExtraInfo {
            label: "Languages".to_owned(),
            value: languages.join(", "),
        });
    }
    Ok(out)
}

pub(crate) fn posted(doc: &Html) -> Result<Option<String>, SourceError> {
    let info_selector = parse_selector("#gallery-main-info")?;
    let Some(info) = doc.select(&info_selector).next() else {
        return Ok(None);
    };
    field(info, "Posted")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReaderDto {
    base_uri_img: String,
    pages: BTreeMap<String, ReaderPageDto>,
}

#[derive(Deserialize)]
struct ReaderPageDto {
    #[serde(rename = "l")]
    dir: String,
    #[serde(rename = "f")]
    file: String,
}

impl ReaderPageDto {
    fn image_url(&self, base_uri_img: &str) -> String {
        base_uri_img
            .replace("%c", &self.dir)
            .replace("%s", &self.file)
    }
}
