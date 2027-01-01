use std::collections::HashSet;

use ext_common::api::{MangasPage, SManga, SourceError, UpdateStrategy};
use scraper::Html;
use serde_json::Map;
use url::Url;

use crate::html::{absolute, first, first_in, select_all, strip_domain, text};

pub(crate) const ITEMS_PER_PAGE: usize = 12;

pub(crate) struct Tag {
    pub name: String,
    pub path: String,
}

fn non_blank(value: Option<&str>) -> Option<String> {
    value
        .filter(|raw| !raw.trim().is_empty())
        .map(str::to_owned)
}

fn album(url: String, title: String, thumbnail_url: Option<String>) -> SManga {
    SManga {
        url,
        title: Some(title),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 2,
        thumbnail_url,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

pub(crate) fn listing(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let mut seen = HashSet::new();
    let mut mangas = Vec::new();
    for link in select_all(doc, ".list-albums .item a[href]")? {
        let manga_url = absolute(base, link.value().attr("href"));
        if manga_url.trim().is_empty() || !manga_url.contains("/albums/") {
            continue;
        }
        let image = first_in(link, "img")?;
        let title = non_blank(link.value().attr("title"))
            .or_else(|| {
                image
                    .and_then(|img| img.value().attr("alt"))
                    .map(str::to_owned)
            })
            .unwrap_or_default();
        let thumbnail_url = image.map(|img| {
            let original = absolute(base, img.value().attr("data-original"));
            if original.is_empty() {
                absolute(base, img.value().attr("src"))
            } else {
                original
            }
        });
        let url = strip_domain(&manga_url);
        if seen.insert(url.clone()) {
            mangas.push(album(url, title, thumbnail_url));
        }
    }
    let has_pager_next = select_all(doc, ".pagination a[href], .pages a[href], .pager a[href]")?
        .into_iter()
        .any(|anchor| text(anchor).to_lowercase().contains("next"));
    let has_next_page = has_pager_next || mangas.len() >= ITEMS_PER_PAGE;
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn tags(doc: &Html, base: &Url) -> Result<Vec<Tag>, SourceError> {
    let mut tags = Vec::new();
    for anchor in select_all(doc, ".info-content a")? {
        let name = text(anchor);
        let href = absolute(base, anchor.value().attr("href"));
        if name.is_empty() || !href.contains("/albums/") {
            continue;
        }
        let after_domain = href
            .split_once(".com/")
            .map_or(href.as_str(), |(_, rest)| rest);
        let path = after_domain
            .strip_suffix('/')
            .unwrap_or(after_domain)
            .to_owned();
        tags.push(Tag { name, path });
    }
    Ok(tags)
}

pub(crate) fn entry_title(doc: &Html) -> Result<Option<String>, SourceError> {
    Ok(first(doc, ".entry-title")?.map(text))
}

pub(crate) fn meta_content(doc: &Html, property: &str) -> Result<Option<String>, SourceError> {
    let css = format!("meta[property='{property}']");
    Ok(first(doc, &css)?.map(|meta| meta.value().attr("content").unwrap_or_default().to_owned()))
}

pub(crate) fn images(doc: &Html, base: &Url) -> Result<Vec<String>, SourceError> {
    let mut urls: Vec<String> = Vec::new();
    for anchor in select_all(doc, "a.item[href], a[href*='/get_image/']")? {
        let url = absolute(base, anchor.value().attr("href"));
        if url.trim().is_empty() || !url.contains("/get_image/") || urls.contains(&url) {
            continue;
        }
        urls.push(url);
    }
    Ok(urls)
}
