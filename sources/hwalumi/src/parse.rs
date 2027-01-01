use std::collections::HashSet;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ext_common::api::ExtraInfo;
use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError};
use ext_common::markdown::MarkdownDescription;
use scraper::{ElementRef, Html};
use url::Url;

use crate::date::parse_relative_date;
use crate::html::{
    abs_url, child_elements, has_aria_hidden_ancestor, jsoup_text, own_text, parse_selector,
    strip_domain,
};

pub(crate) fn manga_slug(base_url: &str, raw_url: &str) -> Result<String, SourceError> {
    let full = if raw_url.starts_with("http") {
        raw_url.to_owned()
    } else {
        format!("{base_url}/{}", raw_url.trim_start_matches('/'))
    };
    let parsed = Url::parse(&full)
        .map_err(|error| SourceError::Other(format!("invalid manga url {full}: {error}")))?;
    parsed
        .path_segments()
        .and_then(|mut segments| segments.rfind(|segment| !segment.is_empty()))
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other(format!("missing slug in {full}")))
}

pub(crate) fn parse_manga_list(
    doc: &Html,
    base: &Url,
    base_url: &str,
    page: i32,
) -> Result<MangasPage, SourceError> {
    let link_sel = parse_selector("a[href^=\"/comic/\"]")?;
    let img_sel = parse_selector("img")?;
    let next_sel = parse_selector("a[href]")?;

    let mut seen = HashSet::new();
    let mut mangas = Vec::new();
    for element in doc.select(&link_sel) {
        if has_aria_hidden_ancestor(element) {
            continue;
        }
        let has_non_flag_img = element
            .select(&img_sel)
            .any(|img| img.attr("src").is_none_or(|src| !src.contains("flagcdn")));
        if !has_non_flag_img {
            continue;
        }
        let Some(img) = element.select(&img_sel).next() else {
            continue;
        };
        let alt = img
            .attr("alt")
            .map(str::trim)
            .filter(|alt| !alt.is_empty())
            .map(str::to_owned);
        let Some(title) = alt.or_else(|| Some(jsoup_text(element)).filter(|text| !text.is_empty()))
        else {
            continue;
        };
        let slug = manga_slug(base_url, &abs_url(base, element, "href"))?;
        if !seen.insert(slug.clone()) {
            continue;
        }
        mangas.push(SManga {
            url: slug,
            title: Some(title),
            thumbnail_url: Some(abs_url(base, img, "src")),
            ..SManga::default()
        });
    }

    let next_needle = format!("page={}", page + 1);
    let has_next_page = doc.select(&next_sel).any(|el| {
        el.attr("href")
            .is_some_and(|href| href.contains(&next_needle))
    });

    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn parse_details(manga: &SManga, doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let h1_sel = parse_selector("h1")?;
    let cover_sel = parse_selector("aside img[src*=\"/cover\"]")?;
    let sr_sel = parse_selector("div[data-sr]")?;
    let desc_sel = parse_selector("p.text-sm")?;
    let genre_sel = parse_selector("a[href*=\"genre=\"]")?;

    let title = doc
        .select(&h1_sel)
        .next()
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .or_else(|| manga.title.clone());
    let thumbnail_url = doc
        .select(&cover_sel)
        .next()
        .map(|img| abs_url(base, img, "src"))
        .or_else(|| manga.thumbnail_url.clone());

    let encoded = doc
        .select(&sr_sel)
        .next()
        .and_then(|el| el.attr("data-sr"))
        .filter(|value| !value.trim().is_empty());
    let summary = encoded.and_then(decode_base64).or_else(|| {
        doc.select(&desc_sel)
            .next()
            .map(jsoup_text)
            .filter(|text| !text.is_empty())
    });
    let tahun = sidebar_field(doc, "tahun")?;
    let mut description = MarkdownDescription::default();
    description.description_text(summary.as_deref().unwrap_or_default());
    description.field("Tahun", tahun.as_deref());
    let extra_info = tahun
        .filter(|value| !value.trim().is_empty())
        .map(|value| ExtraInfo {
            label: "Tahun".to_owned(),
            value,
        })
        .into_iter()
        .collect();
    let author = sidebar_field(doc, "author")?;
    let artist = sidebar_field(doc, "artist")?;

    let mut seen_genres = HashSet::new();
    let genres: Vec<String> = doc
        .select(&genre_sel)
        .map(jsoup_text)
        .filter(|text| !text.is_empty() && seen_genres.insert(text.clone()))
        .collect();

    let status = match find_labeled_child(doc, "div", "status")?
        .map(|value| value.to_lowercase())
        .as_deref()
    {
        Some("completed" | "tamat") => 2,
        Some("ongoing" | "berjalan") => 1,
        Some("hiatus") => 6,
        _ => 0,
    };

    Ok(SManga {
        url: manga.url.clone(),
        title,
        thumbnail_url,
        description: description.build(),
        author,
        artist,
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        status,
        initialized: true,
        extra_info,
        ..SManga::default()
    })
}

fn sidebar_field(doc: &Html, label_lower: &str) -> Result<Option<String>, SourceError> {
    Ok(find_labeled_child(doc, "span", label_lower)?
        .filter(|value| !value.eq_ignore_ascii_case("Updating")))
}

fn find_labeled_child(
    doc: &Html,
    child_tag: &str,
    label_lower: &str,
) -> Result<Option<String>, SourceError> {
    let div_sel = parse_selector("div")?;
    for div in doc.select(&div_sel) {
        let has_label = child_elements(div).any(|child| {
            child.value().name() == child_tag
                && own_text(child).to_lowercase().contains(label_lower)
        });
        if !has_label {
            continue;
        }
        if let Some(last) = child_elements(div).last()
            && last.value().name() == child_tag
        {
            return Ok(Some(jsoup_text(last)));
        }
    }
    Ok(None)
}

pub(crate) fn parse_chapters(
    doc: &Html,
    base: &Url,
    now_ms: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = parse_selector("a[href*=\"/read/\"][data-chapter]")?;
    let date_sel = parse_selector("span.tabular-nums:not([title])")?;

    doc.select(&link_sel)
        .map(|element| {
            let href = strip_domain(&abs_url(base, element, "href"));
            let url = href.split(['?', '#']).next().unwrap_or_default().to_owned();
            let name = child_elements(element)
                .find(|child| child.value().name() == "div")
                .map(jsoup_text)
                .ok_or_else(|| {
                    SourceError::Other("java.lang.NullPointerException: null".to_owned())
                })?;
            let date_str = element.select(&date_sel).next().map(jsoup_text);
            let date_upload = parse_relative_date(date_str.as_deref(), now_ms);
            Ok(SChapter {
                url,
                name,
                chapter_number: -1.0,
                date_upload,
                ..SChapter::default()
            })
        })
        .collect()
}

pub(crate) fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let img_sel = parse_selector("img[alt^=\"Page \"]")?;
    let pages = doc
        .select(&img_sel)
        .map(|img| abs_url(base, img, "src"))
        .filter(|url| !url.trim().is_empty() && !url.contains("/api/image/p/"))
        .enumerate()
        .map(|(index, image_url)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(image_url),
            music_key: None,
        })
        .collect();
    Ok(pages)
}

pub(crate) fn parse_genres(doc: &Html) -> Result<Vec<(String, String)>, SourceError> {
    let input_sel = parse_selector("label[data-bf-genre-name] input.bf-genre-cb[value]")?;
    let name_sel = parse_selector("span.truncate")?;

    let mut seen = HashSet::new();
    let mut genres = Vec::new();
    for input in doc.select(&input_sel) {
        let value = input.attr("value").unwrap_or_default().trim().to_owned();
        let Some(parent) = input.parent().and_then(ElementRef::wrap) else {
            continue;
        };
        let Some(label) = parent.select(&name_sel).next() else {
            continue;
        };
        let name = jsoup_text(label);
        if value.is_empty() || name.is_empty() || !seen.insert(value.clone()) {
            continue;
        }
        genres.push((name, value));
    }

    if genres.is_empty() {
        return Err(SourceError::Other("Failed to fetch genres".to_owned()));
    }
    Ok(genres)
}

pub(crate) fn decode_base64(encoded: &str) -> Option<String> {
    let compact: String = encoded
        .trim()
        .chars()
        .filter(|ch| !ch.is_ascii_whitespace())
        .collect();
    let remainder = compact.len() % 4;
    let padded = if remainder == 0 {
        compact
    } else {
        format!("{compact}{}", "=".repeat(4 - remainder))
    };
    let bytes = STANDARD.decode(padded).ok()?;
    let decoded = String::from_utf8_lossy(&bytes).trim().to_owned();
    (!decoded.is_empty()).then_some(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_base64_with_and_without_padding() {
        assert_eq!(
            decode_base64("SGVsbG8gd29ybGQ"),
            Some("Hello world".to_owned())
        );
        assert_eq!(decode_base64("  SGVsbG8= \n"), Some("Hello".to_owned()));
        assert_eq!(decode_base64("   "), None);
        assert_eq!(decode_base64("!!!not-base64!!!"), None);
    }

    #[test]
    fn extracts_manga_slug_from_relative_and_absolute_urls() -> Result<(), SourceError> {
        assert_eq!(
            manga_slug(
                "https://01.hwago.com",
                "https://01.hwago.com/comic/my-title/"
            )?,
            "my-title"
        );
        assert_eq!(
            manga_slug("https://01.hwago.com", "/comic/my-title")?,
            "my-title"
        );
        assert_eq!(manga_slug("https://01.hwago.com", "my-title")?, "my-title");
        Ok(())
    }

    #[test]
    fn skips_honeypot_and_flag_images_in_manga_list() -> Result<(), SourceError> {
        let html = Html::parse_document(
            r#"
            <div aria-hidden="true">
                <a href="/comic/honeypot"><img src="/cover.jpg" alt="Trap"></a>
            </div>
            <a href="/comic/flag-only"><img src="https://flagcdn.com/id.svg" alt="Flag"></a>
            <a href="/comic/real-one"><img src="/covers/1.webp" alt="Real One"></a>
            <a href="/comic/real-one"><img src="/covers/1.webp" alt="Duplicate"></a>
            <a href="/all-series?page=2">Next</a>
            "#,
        );
        let base = Url::parse("https://01.hwago.com/all-series?page=1")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let page = parse_manga_list(&html, &base, "https://01.hwago.com", 1)?;
        assert_eq!(page.mangas.len(), 1);
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .url,
            "real-one"
        );
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .title
                .as_deref(),
            Some("Real One")
        );
        assert!(page.has_next_page);
        Ok(())
    }
}
