use std::collections::HashSet;

use ext_common::api::{SManga, SourceError};
use scraper::{ElementRef, Html, Selector};
use serde_json::{Map, Value};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(sel) = Selector::parse("base[href]")
        && let Some(base_el) = doc.select(&sel).next()
        && let Some(href) = base_el.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && index + 2 < bytes.len()
            && let Some(hi) = bytes.get(index + 1).copied().and_then(hex_val)
            && let Some(lo) = bytes.get(index + 2).copied().and_then(hex_val)
        {
            out.push((hi << 4) | lo);
            index += 3;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

const fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn set_series_url(
    manga: &mut SManga,
    episode_url: &str,
    thumbnail_url: Option<&str>,
) -> Result<(), SourceError> {
    let parsed_ep = Url::parse(episode_url).map_err(|error| {
        SourceError::Other(format!("invalid episode url {episode_url}: {error}"))
    })?;
    let path = parsed_ep.path().to_owned();
    let series_id = thumbnail_url
        .and_then(|raw| Url::parse(raw).ok())
        .map(|thumb| {
            let decoded_last = thumb
                .path_segments()
                .and_then(Iterator::last)
                .map(percent_decode);
            decoded_last
                .and_then(|last| Url::parse(&last).ok())
                .unwrap_or(thumb)
        })
        .and_then(|thumb| {
            let segments: Vec<&str> = thumb.path_segments()?.collect();
            let [.., dir, file] = segments.as_slice() else {
                return None;
            };
            dir.starts_with("series-")
                .then(|| file.split('-').next().unwrap_or(file).to_owned())
        });
    manga.url = series_id.unwrap_or_else(|| path.clone());
    let mut memo = Map::new();
    memo.insert("path".to_owned(), Value::String(path));
    manga.memo = memo;
    Ok(())
}

pub(crate) fn parse_series_id(doc: &Html) -> Result<String, SourceError> {
    let selector = parse_selector("script.js-valve")?;
    let script = doc
        .select(&selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing script.js-valve".to_owned()))?;
    Ok(script
        .attr("data-giga_series")
        .unwrap_or_default()
        .to_owned())
}

pub(crate) fn parse_episode_json(doc: &Html) -> Result<String, SourceError> {
    let selector = parse_selector("script#episode-json")?;
    let script = doc
        .select(&selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing script#episode-json".to_owned()))?;
    Ok(script.attr("data-value").unwrap_or_default().to_owned())
}

pub(crate) fn parse_comic_border_popular(
    doc: &Html,
    base: &Url,
) -> Result<Vec<SManga>, SourceError> {
    let item_sel = parse_selector("section.top-series")?;
    let title_sel = parse_selector("h3")?;
    let thumb_sel = parse_selector(".top-key-image")?;
    let link_sel = parse_selector("li.first-episode a, li.this-episode a")?;
    let mut mangas = Vec::new();
    for item in doc.select(&item_sel) {
        let heading = item
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing comicborder title".to_owned()))?;
        let anchor = item
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing comicborder link".to_owned()))?;
        let thumbnail_url = item
            .select(&thumb_sel)
            .next()
            .map(|el| abs_url(base, el, "data-src"));
        let mut manga = SManga {
            title: Some(jsoup_text(heading)),
            thumbnail_url: thumbnail_url.clone(),
            ..SManga::default()
        };
        set_series_url(
            &mut manga,
            &abs_url(base, anchor, "href"),
            thumbnail_url.as_deref(),
        )?;
        mangas.push(manga);
    }
    Ok(mangas)
}

pub(crate) fn parse_shonen_jump_plus_series(
    doc: &Html,
    base: &Url,
    selector_css: &str,
) -> Result<Vec<SManga>, SourceError> {
    let item_sel = parse_selector(selector_css)?;
    let title_sel = parse_selector("h2.series-list-title")?;
    let thumb_sel = parse_selector("div.series-list-thumb img")?;
    let mut seen = HashSet::new();
    let mut mangas = Vec::new();
    for item in doc.select(&item_sel) {
        let heading = item
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing shonenjumpplus title".to_owned()))?;
        let thumbnail_url = item
            .select(&thumb_sel)
            .next()
            .map(|el| abs_url(base, el, "data-src"));
        let mut manga = SManga {
            title: Some(jsoup_text(heading)),
            thumbnail_url: thumbnail_url.clone(),
            ..SManga::default()
        };
        set_series_url(
            &mut manga,
            &abs_url(base, item, "href"),
            thumbnail_url.as_deref(),
        )?;
        if seen.insert(manga.url.clone()) {
            mangas.push(manga);
        }
    }
    Ok(mangas)
}

pub(crate) fn parse_yoru_sunday(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let item_sel = parse_selector("ul.webry-series-list li a.webry-series-item-link")?;
    let title_sel = parse_selector("h4.series-title")?;
    let thumb_sel = parse_selector("div.thumb-wrapper img")?;
    let mut mangas = Vec::new();
    for item in doc.select(&item_sel) {
        let heading = item
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing yoru-sunday title".to_owned()))?;
        let thumbnail_url = item
            .select(&thumb_sel)
            .next()
            .map(|el| abs_url(base, el, "data-src"));
        let mut manga = SManga {
            title: Some(jsoup_text(heading)),
            thumbnail_url: thumbnail_url.clone(),
            ..SManga::default()
        };
        set_series_url(
            &mut manga,
            &abs_url(base, item, "href"),
            thumbnail_url.as_deref(),
        )?;
        mangas.push(manga);
    }
    Ok(mangas)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_series_url_extracts_id_from_direct_and_scissors_thumbnails() {
        let mut manga = SManga::default();
        set_series_url(
            &mut manga,
            "https://shonenjumpplus.com/episode/12345",
            Some("https://cdn-img.shonenjumpplus.com/public/series-thumbnail/987654-abcdef?123"),
        )
        .unwrap();
        assert_eq!(manga.url, "987654");
        assert_eq!(
            manga.memo.get("path").and_then(Value::as_str),
            Some("/episode/12345")
        );

        let mut scissors = SManga::default();
        set_series_url(
            &mut scissors,
            "https://comicborder.com/episode/555",
            Some(
                "https://cdn-scissors.gigaviewer.com/image/scale/abc/enlarge=0;height=300/https%3A%2F%2Fcdn-img.comicborder.com%2Fpublic%2Fseries-thumbnail%2F424242-deadbeef",
            ),
        )
        .unwrap();
        assert_eq!(scissors.url, "424242");
        assert_eq!(
            scissors.memo.get("path").and_then(Value::as_str),
            Some("/episode/555")
        );

        let mut fallback = SManga::default();
        set_series_url(
            &mut fallback,
            "https://comicborder.com/episode/555",
            Some("https://cdn-img.comicborder.com/public/other/foo-bar.jpg"),
        )
        .unwrap();
        assert_eq!(fallback.url, "/episode/555");
    }
}
