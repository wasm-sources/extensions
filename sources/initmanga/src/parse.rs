use std::collections::HashSet;
use std::sync::LazyLock;

use ext_common::api::ContentAccess;
use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError};
use ext_common::metadata::chapter_number_string;
use regex::Regex;
use scraper::{ElementRef, Html};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::crypto::decode_base64;
use crate::date::parse_chapter_date;
use crate::html::{
    abs_url, attr_or_null, encoded_path, has_next_page, img_attr, info_value, jsoup_text, own_text,
    parse_selector, strip_domain, text_or_null,
};
use crate::sites::Site;

const SEARCH_PAGE_SIZE: usize = 10;

static POST_ID_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"postid-(\d+)").ok());
static LD_STATUS_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#""name":"status","value":"([a-z_]+)""#).ok());
static THUMBNAIL_SIZE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"-\d+x\d+(\.[a-zA-Z0-9]+(?:\?.*)?)$").ok());
static FILE_EXT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\.[a-zA-Z0-9]+)$").ok());

#[derive(Deserialize)]
pub(crate) struct SearchDto {
    pub title: String,
    pub url: String,
    pub thumb: Option<String>,
    pub post_type: String,
}

#[derive(Deserialize)]
pub(crate) struct EncryptedPayloadDto {
    pub ciphertext: String,
    pub iv: String,
    pub salt: Option<String>,
    pub cid: Option<i64>,
    pub e: Option<i64>,
    pub g: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct InitMangaDataDto {
    pub decryption_key: String,
    pub nonce: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct ChapterKeyRequestDto {
    pub chapter_id: i64,
    pub epoch: i64,
    pub grant: String,
    pub verdict: &'static str,
    pub score: i32,
    pub codes: Vec<String>,
    pub challenge_token: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterKeyResponseDto {
    pub key: Option<String>,
    pub code: Option<String>,
    pub data: Option<ChapterKeyErrorDataDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterKeyErrorDataDto {
    pub token: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterListDto {
    pub items: Vec<ChapterDto>,
    pub total_pages: i32,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    pub title: Option<String>,
    pub number: f64,
    pub slug: String,
    pub created_at: String,
    pub lock_type: String,
    pub is_purchased: bool,
}

#[derive(Deserialize)]
pub(crate) struct ImageVaultDto {
    pub url: String,
    pub nonce: String,
    pub tok: String,
}

#[derive(Deserialize)]
pub(crate) struct ImageKeyResponseDto {
    pub data: ImageKeyDto,
}

#[derive(Deserialize)]
pub(crate) struct ImageKeyDto {
    pub k: String,
    pub s: Option<String>,
    pub u: String,
}

pub(crate) fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_sel = parse_selector(
        "div.manga-card, div.manga-item-grid > div.uk-panel, div.manga-item-details",
    )?;
    let link_sel = parse_selector("h2 a, h3 a")?;
    let img_sel = parse_selector("img")?;
    let mut mangas = Vec::new();
    for card in doc.select(&card_sel) {
        let link = card
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga link in card".to_owned()))?;
        let url = strip_domain(&abs_url(base, link, "href"));
        let title = jsoup_text(link);
        let thumbnail_url = card
            .select(&img_sel)
            .next()
            .and_then(|img| img_attr(base, img));
        mangas.push(SManga {
            url,
            title: Some(title),
            thumbnail_url,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: has_next_page(doc)?,
    })
}

pub(crate) fn parse_advanced_filter_list(
    doc: &Html,
    base: &Url,
) -> Result<MangasPage, SourceError> {
    let card_sel = parse_selector("div.manga-item-details")?;
    let link_sel = parse_selector("h2 a")?;
    let img_sel = parse_selector("img")?;
    let mut mangas = Vec::new();
    for card in doc.select(&card_sel) {
        let link = card
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga link in details card".to_owned()))?;
        let url = strip_domain(&abs_url(base, link, "href"));
        let title = jsoup_text(link);
        let thumbnail_url = card
            .select(&img_sel)
            .next()
            .map(|img| abs_url(base, img, "src"));
        mangas.push(SManga {
            url,
            title: Some(title),
            thumbnail_url,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: has_next_page(doc)?,
    })
}

pub(crate) fn parse_search_json(body: &str) -> Result<MangasPage, SourceError> {
    let results: Vec<SearchDto> = serde_json::from_str(body)
        .map_err(|error| SourceError::Other(format!("failed to parse search json: {error}")))?;
    let has_next_page = results.len() == SEARCH_PAGE_SIZE;
    let mut mangas = Vec::new();
    for item in results {
        if item.post_type != "manga" {
            continue;
        }
        let fragment = Html::parse_fragment(&item.title);
        let title = jsoup_text(fragment.root_element());
        let url = encoded_path(&item.url)?;
        mangas.push(SManga {
            url,
            title: Some(title),
            thumbnail_url: item.thumb,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn parse_details(doc: &Html, base: &Url, site: &Site) -> Result<SManga, SourceError> {
    let h1_sel = parse_selector("h1")?;
    let title = doc
        .select(&h1_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title h1".to_owned()))?;

    let description = parse_description(doc, &site.alt_title_label)?;
    let alt_titles = parse_alt_titles(doc, &title)?;
    let author = info_value(doc, &site.author_label)?;
    let artist = info_value(doc, &site.artist_label)?;

    let genre_sel = parse_selector("div#genre-tags a:not(.uk-disabled)")?;
    let genres: Vec<String> = doc.select(&genre_sel).map(jsoup_text).collect();
    let genre = (!genres.is_empty()).then(|| genres.join(", "));

    let status = parse_status(doc)?;

    let og_sel = parse_selector(r#"meta[property="og:image"]"#)?;
    let cover_sel = parse_selector("a.story-cover img")?;
    let thumbnail_url = doc
        .select(&og_sel)
        .next()
        .and_then(|el| attr_or_null(el, "content"))
        .or_else(|| {
            doc.select(&cover_sel)
                .next()
                .and_then(|el| img_attr(base, el))
        });

    Ok(SManga {
        title: Some(title),
        description,
        author,
        artist,
        genre,
        status,
        thumbnail_url,
        alt_titles,
        ..SManga::default()
    })
}

fn parse_description(doc: &Html, alt_title_label: &str) -> Result<Option<String>, SourceError> {
    let desc_sel = parse_selector("div#manga-description")?;
    let block_sel = parse_selector("p, h1, h2, h3, h4, h5, h6, li")?;
    let other_sel = parse_selector("span#comic-othername")?;

    let mut out = String::new();
    if let Some(el) = doc.select(&desc_sel).next() {
        let blocks: Vec<ElementRef<'_>> = el.select(&block_sel).collect();
        let parts: Vec<String> = if blocks.is_empty() {
            text_or_null(el).into_iter().collect()
        } else {
            blocks.into_iter().filter_map(text_or_null).collect()
        };
        out.push_str(&parts.join("\n\n"));
    }
    if let Some(other) = doc.select(&other_sel).next().and_then(text_or_null) {
        out.push_str("\n\n");
        out.push_str(alt_title_label);
        out.push_str(": ");
        out.push_str(&other);
    }
    let trimmed = out.trim();
    Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
}

fn parse_alt_titles(doc: &Html, main_title: &str) -> Result<Vec<String>, SourceError> {
    let other_sel = parse_selector("span#comic-othername")?;
    let mut out = Vec::new();
    let main = main_title.trim();
    if let Some(other) = doc.select(&other_sel).next().and_then(text_or_null) {
        let mut parts = vec![other.as_str()];
        for sep in ["; ", ", ", " | ", " / "] {
            parts = parts.into_iter().flat_map(|part| part.split(sep)).collect();
        }
        for part in parts {
            let trimmed = part.trim();
            if !trimmed.is_empty()
                && !trimmed.eq_ignore_ascii_case(main)
                && !out.iter().any(|existing| existing == trimmed)
            {
                out.push(trimmed.to_owned());
            }
        }
    }
    Ok(out)
}

fn parse_status(doc: &Html) -> Result<i32, SourceError> {
    let ribbon_sel = parse_selector("div.story-cover-wrap span.manga-status-ribbon")?;
    let ld_sel = parse_selector("script[type=\"application/ld+json\"]")?;
    let status_sel = parse_selector("#manga-status")?;

    let ribbon_key = doc.select(&ribbon_sel).next().and_then(|el| {
        el.value()
            .classes()
            .find_map(|cls| cls.strip_prefix("ribbon-"))
            .map(str::to_owned)
    });
    let ld_key = ribbon_key.or_else(|| {
        let re = LD_STATUS_RE.as_ref()?;
        doc.select(&ld_sel).find_map(|script| {
            let data: String = script.text().collect();
            re.captures(&data)
                .and_then(|caps| caps.get(1))
                .map(|m| m.as_str().to_owned())
        })
    });
    let key = ld_key.or_else(|| {
        doc.select(&status_sel)
            .next()
            .map(|el| jsoup_text(el).to_lowercase().replace(' ', "_"))
    });

    Ok(match key.as_deref() {
        Some("ongoing" | "caught_up") => 1,
        Some("completed") => 2,
        Some("season_end" | "source_hiatus") => 6,
        Some("dropped") => 7,
        _ => 0,
    })
}

pub(crate) fn extract_post_id(doc: &Html) -> Result<String, SourceError> {
    let body_sel = parse_selector("body")?;
    let class = doc
        .select(&body_sel)
        .next()
        .and_then(|el| el.attr("class"))
        .unwrap_or_default();
    POST_ID_RE
        .as_ref()
        .and_then(|re| re.captures(class))
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().to_owned())
        .ok_or_else(|| SourceError::Other("missing postid class on body".to_owned()))
}

pub(crate) fn build_chapters(
    items: Vec<ChapterDto>,
    manga_path: &str,
    hide_locked: bool,
    site: &Site,
) -> Vec<SChapter> {
    let mut out = Vec::new();
    for chapter in items {
        let is_locked = chapter.lock_type != "none" && !chapter.is_purchased;
        if hide_locked && is_locked {
            continue;
        }
        let slug = chapter.slug.trim_matches('/');
        let url = format!("{manga_path}/{slug}/");
        let title = chapter.title.as_deref().map_or("", str::trim);
        let mut name = String::new();
        if is_locked {
            name.push_str("🔒 ");
        }
        let lower = title.to_lowercase();
        if lower.starts_with("bölüm") || lower.starts_with("chapter") {
            name.push_str(title);
        } else {
            name.push_str(&site.chapter_prefix);
            name.push(' ');
            name.push_str(&chapter_number_string(chapter.number));
            if !title.is_empty() {
                name.push_str(" - ");
                name.push_str(title);
            }
        }
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is f32"
        )]
        let chapter_number = if chapter.number.is_finite() {
            chapter.number as f32
        } else {
            -1.0
        };
        out.push(SChapter {
            url,
            name,
            chapter_number,
            date_upload: parse_chapter_date(&chapter.created_at, site.site_tz_offset_hours),
            number: Some(chapter_number_string(chapter.number)),
            content_access: if is_locked {
                ContentAccess::Locked
            } else {
                ContentAccess::Open
            },
            ..SChapter::default()
        });
    }
    out
}

pub(crate) fn elements_to_pages<'a>(
    elements: impl Iterator<Item = ElementRef<'a>>,
    base: &Url,
) -> Result<Vec<Page>, SourceError> {
    let mut urls = Vec::new();
    for el in elements {
        let maybe_url = if el.value().name() == "canvas" {
            let enc = el.attr("data-enc").unwrap_or_default();
            let mut decoded = decode_base64(enc)?;
            decoded.reverse();
            let url = String::from_utf8(decoded).map_err(|error| {
                SourceError::Other(format!("invalid utf8 in canvas data-enc: {error}"))
            })?;
            Some(url)
        } else {
            img_attr(base, el)
        };
        if let Some(url) = maybe_url {
            urls.push(url);
        }
    }
    Ok(urls
        .into_iter()
        .enumerate()
        .map(|(index, image_url)| Page {
            index: i32::try_from(index).unwrap_or(0),
            url: String::new(),
            image_url: Some(image_url),
            music_key: None,
        })
        .collect())
}

pub(crate) fn parse_default_genres(
    doc: &Html,
    base: &Url,
) -> Result<Vec<(String, String)>, SourceError> {
    let sel = parse_selector("ul.uk-list.uk-text-small a")?;
    let mut out = Vec::new();
    for anchor in doc.select(&sel) {
        let name = own_text(anchor);
        let href = abs_url(base, anchor, "href");
        if let Ok(path) = encoded_path(&href) {
            out.push((name, path));
        }
    }
    Ok(out)
}

pub(crate) fn parse_mgread_genres(doc: &Html) -> Result<Vec<(String, String)>, SourceError> {
    let sel = parse_selector("input[name='genre[]'][data-genre-name][value]:not([value=anime])")?;
    Ok(doc
        .select(&sel)
        .map(|el| {
            (
                el.attr("data-genre-name").unwrap_or_default().to_owned(),
                el.attr("value").unwrap_or_default().to_owned(),
            )
        })
        .collect())
}

pub(crate) fn parse_meosss_genres(doc: &Html) -> Result<Vec<(String, String)>, SourceError> {
    let sel = parse_selector("input[name='genre[]']")?;
    let mut genres: Vec<(String, String)> = doc
        .select(&sel)
        .map(|el| {
            let value = el.attr("value").unwrap_or_default().to_owned();
            let name = el
                .attr("data-genre-name")
                .filter(|s| !s.is_empty())
                .map_or_else(|| value.clone(), str::to_owned);
            (name, value)
        })
        .collect();
    genres.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(genres)
}

pub(crate) fn parse_sangchanh_genres(doc: &Html) -> Result<Vec<(String, String)>, SourceError> {
    let sel = parse_selector("input.genre-checkbox[value]")?;
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for el in doc.select(&sel) {
        let Some(name) = el.attr("data-genre-name").filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let Some(slug) = el.attr("value").filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        if seen.insert(slug.to_owned()) {
            out.push((name.to_owned(), slug.to_owned()));
        }
    }
    Ok(out)
}

pub(crate) fn full_thumbnail_url(original: &str) -> String {
    let Some(re) = THUMBNAIL_SIZE_RE.as_ref() else {
        return original.to_owned();
    };
    let full = re.replace(original, "$1");
    if full == original {
        return original.to_owned();
    }
    let Ok(mut parsed) = Url::parse(&full) else {
        return original.to_owned();
    };
    parsed.set_fragment(Some(original));
    parsed.into()
}

pub(crate) fn scaled_thumbnail_url(url: &Url) -> Option<Url> {
    let re = FILE_EXT_RE.as_ref()?;
    let mut cloned = url.clone();
    cloned.set_fragment(None);
    let last = cloned.path_segments()?.next_back()?.to_owned();
    let replaced = re.replace(&last, "-scaled$1").into_owned();
    cloned.path_segments_mut().ok()?.pop().push(&replaced);
    Some(cloned)
}

pub(crate) fn is_anime_manga(manga: &SManga) -> bool {
    manga
        .url
        .strip_prefix("/manga/")
        .unwrap_or(&manga.url)
        .starts_with("anime-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_thumbnail_url_strips_size_suffix_and_stores_fallback_fragment() {
        assert_eq!(
            full_thumbnail_url("https://sangchanhteam.com/wp-content/uploads/2026/a-300x400.webp"),
            "https://sangchanhteam.com/wp-content/uploads/2026/a.webp#https://sangchanhteam.com/wp-content/uploads/2026/a-300x400.webp"
        );
        assert_eq!(
            full_thumbnail_url("https://sangchanhteam.com/wp-content/uploads/2026/a.webp"),
            "https://sangchanhteam.com/wp-content/uploads/2026/a.webp"
        );
    }

    #[test]
    fn scaled_thumbnail_url_inserts_scaled_suffix() {
        let url = Url::parse("https://sangchanhteam.com/wp-content/uploads/2026/a.webp#fallback")
            .unwrap();
        assert_eq!(
            scaled_thumbnail_url(&url).unwrap().as_str(),
            "https://sangchanhteam.com/wp-content/uploads/2026/a-scaled.webp"
        );
    }

    #[test]
    fn parse_status_checks_ribbon_json_ld_and_label_in_order() {
        let ribbon = Html::parse_document(
            r#"<div class="story-cover-wrap"><span class="manga-status-ribbon ribbon-ongoing"></span></div>"#,
        );
        assert_eq!(parse_status(&ribbon).unwrap(), 1);

        let ld = Html::parse_document(
            r#"<script type="application/ld+json">{"name":"status","value":"season_end"}</script>"#,
        );
        assert_eq!(parse_status(&ld).unwrap(), 6);

        let label = Html::parse_document(r#"<span id="manga-status">Source Hiatus</span>"#);
        assert_eq!(parse_status(&label).unwrap(), 6);
    }

    #[test]
    fn canvas_data_enc_decodes_reversed_url() {
        let url = "https://cdn.example.com/page-1.webp";
        let mut rev = url.as_bytes().to_vec();
        rev.reverse();
        let encoded = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, rev);
        let html = Html::parse_fragment(&format!(r#"<canvas data-enc="{encoded}"></canvas>"#));
        let sel = parse_selector("img, canvas[data-enc]").unwrap();
        let base = Url::parse("https://example.com").unwrap();
        let pages = elements_to_pages(html.select(&sel), &base).unwrap();
        assert_eq!(pages.len(), 1);
        assert_eq!(pages.first().unwrap().image_url.as_deref(), Some(url));
    }
}
