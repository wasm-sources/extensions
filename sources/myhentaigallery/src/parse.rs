use std::sync::LazyLock;

use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde_json::Map;
use url::Url;

use crate::html::{abs_url, encode_spaces, jsoup_text, own_text, parse_selector, strip_domain};

pub(crate) const ARTIST_GENRE_PREFIX: &str = "Artist: ";
pub(crate) const PARODY_GENRE_PREFIX: &str = "Parody: ";
const TAG_COUNT_SUFFIX: &str = r"\s*\([0-9]+\)\s*$";
const WHITESPACE: &str = r"\s+";

static TAG_COUNT_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(TAG_COUNT_SUFFIX).ok());
static WHITESPACE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(WHITESPACE).ok());
static TAG_URL_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/(artist|parody)/([0-9]+)(?:[/?#]|$)").ok());

fn compile(pattern: &str) -> Result<Regex, SourceError> {
    Regex::new(pattern).map_err(|error| SourceError::Other(error.to_string()))
}

pub(crate) fn listing(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_selector = parse_selector("div.comic-inner")?;
    let title_selector = parse_selector("h2")?;
    let link_selector = parse_selector("a")?;
    let img_selector = parse_selector("img")?;
    let mut mangas = Vec::new();
    for card in doc.select(&card_selector) {
        let title = card
            .select(&title_selector)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing comic title".to_owned()))?;
        let link = card
            .select(&link_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing comic link".to_owned()))?;
        let thumbnail_url = card
            .select(&img_selector)
            .next()
            .map(|img| encode_spaces(&abs_url(base, img, "src")));
        mangas.push(SManga {
            url: strip_domain(link.attr("href").unwrap_or_default()),
            title: Some(title),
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
    let next_selector = parse_selector("li.next")?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_selector).next().is_some(),
    })
}

fn divs_containing_own<'a>(
    doc: &'a Html,
    needle: &str,
) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let div_selector = parse_selector("div")?;
    let needle = needle.to_lowercase();
    Ok(doc
        .select(&div_selector)
        .filter(|div| own_text(*div).to_lowercase().contains(&needle))
        .collect())
}

fn linked_texts(doc: &Html, needle: &str) -> Result<Vec<String>, SourceError> {
    let link_selector = parse_selector("a")?;
    let mut texts = Vec::new();
    for div in divs_containing_own(doc, needle)? {
        for link in div.select(&link_selector) {
            texts.push(jsoup_text(link));
        }
    }
    Ok(texts)
}

pub(crate) fn details(doc: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
    let header = doc
        .select(&parse_selector("div.comic-header")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing comic header".to_owned()))?;
    let title = header
        .select(&parse_selector("h1")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing comic title".to_owned()))?;
    let categories = linked_texts(doc, "categories")?;
    let artists = linked_texts(doc, "artists")?;
    let parodies = linked_texts(doc, "parodies")?;
    let mut genre: Vec<String> = categories;
    genre.extend(
        artists
            .iter()
            .map(|artist| format!("{ARTIST_GENRE_PREFIX}{artist}")),
    );
    genre.extend(
        parodies
            .iter()
            .map(|parody| format!("{PARODY_GENRE_PREFIX}{parody}")),
    );
    let thumbnail_url = doc
        .select(&parse_selector(".comic-listing .comic-inner img")?)
        .next()
        .map(|img| encode_spaces(&abs_url(base, img, "src")));
    Ok(SManga {
        url: manga.url.clone(),
        title: Some(title),
        artist: Some(artists.join(", ")),
        author: None,
        extra_info: [
            ("Groups", Some(linked_texts(doc, "groups")?.join(", "))),
            ("Parodies", Some(parodies.join(", "))),
        ]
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
        description: Some(description(doc)?),
        genre: Some(genre.join(", ")),
        status: 2,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn description(doc: &Html) -> Result<String, SourceError> {
    let mut out = String::new();
    for (needle, label) in [("groups", "Groups:"), ("parodies", "Parodies:")] {
        let texts = linked_texts(doc, needle)?;
        if texts.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(label);
        out.push('\n');
        let lines: Vec<String> = texts.iter().map(|text| format!("- {text}")).collect();
        out.push_str(&lines.join("\n"));
    }
    Ok(out)
}

pub(crate) fn chapter(document_url: &str) -> SChapter {
    SChapter {
        url: strip_domain(document_url),
        name: "Chapter".to_owned(),
        chapter_number: -1.0,
        scanlator: None,
        date_upload: 0,
        memo: Map::new(),
        ..Default::default()
    }
}

pub(crate) fn pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let selector = parse_selector("div.comic-thumb img[src]")?;
    Ok(doc
        .select(&selector)
        .enumerate()
        .map(|(index, img)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(encode_spaces(
                &abs_url(base, img, "src").replace("/thumbnail/", "/original/"),
            )),
            music_key: None,
        })
        .collect())
}

#[must_use]
pub(crate) fn normalize_tag_name(raw: &str) -> String {
    let without_count = TAG_COUNT_RE
        .as_ref()
        .map_or_else(|| raw.to_owned(), |re| re.replace(raw, "").into_owned());
    let lower = without_count.trim().to_lowercase();
    WHITESPACE_RE.as_ref().map_or_else(
        || lower.clone(),
        |re| re.replace_all(&lower, " ").into_owned(),
    )
}

pub(crate) struct TagLink {
    pub namespace: String,
    pub id: String,
}

#[must_use]
pub(crate) fn parse_tag_url(value: &str) -> Option<TagLink> {
    let captures = TAG_URL_RE.as_ref()?.captures(value)?;
    Some(TagLink {
        namespace: captures.get(1)?.as_str().to_lowercase(),
        id: captures.get(2)?.as_str().to_owned(),
    })
}

pub(crate) fn tag_lookup(doc: &Html, uri_part: &str) -> Result<Vec<(String, String)>, SourceError> {
    let link_selector = parse_selector(&format!("a[href*='/{uri_part}/']"))?;
    let id_re = compile(&format!(r"/{uri_part}/([0-9]+)(?:[/?#]|$)"))?;
    let mut lookup = Vec::new();
    for link in doc.select(&link_selector) {
        let Some(id) = id_re
            .captures(link.attr("href").unwrap_or_default())
            .and_then(|captures| captures.get(1).map(|id| id.as_str().to_owned()))
        else {
            continue;
        };
        let name = normalize_tag_name(&jsoup_text(link));
        if name.trim().is_empty() {
            continue;
        }
        lookup.push((name, id));
    }
    Ok(lookup)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_tag_names_from_link_text() {
        assert_eq!(normalize_tag_name("Ghettoyouth (12)"), "ghettoyouth");
        assert_eq!(normalize_tag_name("  Big   Breasts "), "big breasts");
        assert_eq!(normalize_tag_name("Anal (3) "), "anal");
    }

    #[test]
    fn reads_tag_ids_from_artist_and_parody_urls() {
        assert_eq!(
            parse_tag_url("https://myhentaigallery.com/a/artist/683?x=1")
                .map(|t| (t.namespace, t.id)),
            Some(("artist".to_owned(), "683".to_owned()))
        );
        assert_eq!(
            parse_tag_url("/a/parody/12#top").map(|t| (t.namespace, t.id)),
            Some(("parody".to_owned(), "12".to_owned()))
        );
        assert!(parse_tag_url("flat text").is_none());
    }
}
