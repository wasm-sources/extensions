use std::collections::HashSet;
use std::sync::LazyLock;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError};
use regex::Regex;
use scraper::{ElementRef, Html};
use url::Url;

use crate::date::{parse_absolute_date, parse_relative_date};
use crate::html::{
    abs_url, elements_text, jsoup_text, own_text, parse_selector, select_jsoup, strip_domain,
    text_excluding_direct_children,
};
use crate::sites::{Quirk, Site};

static PAGE_OF_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[a-zA-Z0-9_]*\s[0-9]*\s[a-zA-Z0-9_]*\s[0-9]*").ok());
static BG_IMAGE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"url\(['"]?(.*?)['"]?\)"#).ok());
static NIHONKUNI_PAGE_ID_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"page[0-9]+").ok());
static MID_URL_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"([0-9]+)/").ok());
static DDOS_KEY_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"'([a-f0-9]{32})'").ok());

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

const COMPLETED_WORDS: [&str; 5] = [
    "completed",
    "complete",
    "đã hoàn thành",
    "hoàn thành",
    "tamamlandı",
];

const ONGOING_WORDS: [&str; 9] = [
    "ongoing",
    "on going",
    "updating",
    "incomplete",
    "chưa hoàn thành",
    "đang cập nhật",
    "Đang tiến hành",
    "devam ediyor",
    "Çevirisi Yok",
];

#[must_use]
pub(crate) fn substring_after<'a>(text: &'a str, delimiter: &str) -> &'a str {
    text.split_once(delimiter).map_or(text, |(_, after)| after)
}

#[must_use]
pub(crate) fn substring_before<'a>(text: &'a str, delimiter: &str) -> &'a str {
    text.split_once(delimiter)
        .map_or(text, |(before, _)| before)
}

#[must_use]
pub(crate) fn remove_surrounding(text: &str, ch: char) -> String {
    if text.len() >= 2 && text.starts_with(ch) && text.ends_with(ch) {
        text[ch.len_utf8()..text.len() - ch.len_utf8()].to_owned()
    } else {
        text.to_owned()
    }
}

#[must_use]
pub(crate) fn extract_mid(manga_url: &str) -> Option<String> {
    MID_URL_RE
        .as_ref()?
        .captures(manga_url)?
        .get(1)
        .map(|m| m.as_str().to_owned())
}

#[must_use]
pub(crate) fn extract_ddos_key(body: &str) -> Option<String> {
    if !body.contains("DDoS protection is activated for your IP") {
        return None;
    }
    DDOS_KEY_RE
        .as_ref()?
        .captures(body)?
        .get(1)
        .map(|m| m.as_str().to_owned())
}

#[must_use]
pub(crate) fn decode_base64_str(raw: &str) -> Option<String> {
    let compact: String = raw.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let bytes = STANDARD
        .decode(&compact)
        .or_else(|_| STANDARD_NO_PAD.decode(compact.trim_end_matches('=')))
        .ok()?;
    String::from_utf8(bytes).ok()
}

#[must_use]
pub(crate) fn get_img_attr(site: &Site, el: ElementRef<'_>, base: &Url) -> String {
    if el.attr("data-original").is_some() {
        return abs_url(base, el, "data-original");
    }
    if el.attr("data-src").is_some() {
        return abs_url(base, el, "data-src");
    }
    if el.attr("data-bg").is_some() {
        return abs_url(base, el, "data-bg");
    }
    if el.attr("data-srcset").is_some() {
        return abs_url(base, el, "data-srcset");
    }
    if let Some(style) = el.attr("style") {
        if site.has(Quirk::TrimStyleUrlQuotes) {
            return substring_before(substring_after(style, "url("), ")")
                .trim_matches(['\'', '"'])
                .to_owned();
        }
        return substring_before(substring_after(style, "("), ")").to_owned();
    }
    abs_url(base, el, "src")
}

pub(crate) fn parse_manga_list(
    site: &Site,
    doc: &Html,
    base: &Url,
) -> Result<MangasPage, SourceError> {
    let root = doc.root_element();
    let items = select_jsoup(root, &site.popular_selector)?;
    let mut mangas = Vec::with_capacity(items.len());
    for item in items {
        mangas.push(parse_manga_item(site, item, base)?);
    }
    let next_el = select_jsoup(root, &site.next_page_selector)?
        .into_iter()
        .next();
    let has_next_page = if site.has(Quirk::NextPageHasHref) {
        next_el.is_some_and(|el| el.attr("href").is_some())
    } else {
        let text = next_el.map_or_default(jsoup_text);
        if PAGE_OF_RE.as_ref().is_some_and(|re| re.is_match(&text)) {
            let parts: Vec<&str> = text.split(' ').collect();
            parts.get(1) != parts.get(3)
        } else {
            !text.is_empty()
        }
    };
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn parse_manga_item(site: &Site, el: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    if site.has(Quirk::NihonKuniMangaCard) {
        let title_selector = parse_selector(".manga-title")?;
        let cover_selector = parse_selector(".manga-cover")?;
        let link = el
            .select(&title_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing .manga-title".to_owned()))?;
        let thumbnail_url = el
            .select(&cover_selector)
            .next()
            .map(|img| get_img_attr(site, img, base));
        return Ok(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(link)),
            thumbnail_url,
            ..SManga::default()
        });
    }
    let headers = select_jsoup(el, &site.header_selector)?;
    let url = headers
        .iter()
        .find(|header| header.attr("href").is_some())
        .map_or_default(|header| strip_domain(&abs_url(base, *header, "href")));
    let title = elements_text(headers);
    let thumbnail_url = if site.has(Quirk::WelomaThumbnail) {
        let ratio_selector = parse_selector("div.content.img-in-ratio")?;
        let ratio_div = el
            .select(&ratio_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing div.content.img-in-ratio".to_owned()))?;
        let style = ratio_div.attr("style").unwrap_or_default();
        BG_IMAGE_RE
            .as_ref()
            .and_then(|re| re.captures(style))
            .and_then(|caps| caps.get(1))
            .map(|m| m.as_str().to_owned())
    } else {
        let img = select_jsoup(el, "img, .thumb-wrapper .img-in-ratio")?
            .into_iter()
            .next();
        let raw = img.map(|img_el| get_img_attr(site, img_el, base));
        if site.has(Quirk::TrimThumbnailSingleQuotes) {
            raw.map(|value| remove_surrounding(&value, '\''))
        } else {
            raw
        }
    };
    Ok(SManga {
        url,
        title: Some(title),
        thumbnail_url,
        ..SManga::default()
    })
}

pub(crate) fn parse_manga_title(site: &Site, doc: &Html) -> Result<Option<String>, SourceError> {
    if site.has(Quirk::NihonKuniTitle) {
        let crumb_sel = parse_selector(".breadcrumb-item.active")?;
        if let Some(el) = doc.select(&crumb_sel).next() {
            return Ok(Some(jsoup_text(el)));
        }
        let h1_sel = parse_selector("h1.manga-main-title")?;
        return Ok(doc
            .select(&h1_sel)
            .next()
            .and_then(|el| el.attr("data-enc"))
            .and_then(decode_base64_str));
    }
    let sel = parse_selector(".manga-info h1, .manga-info h3")?;
    Ok(doc.select(&sel).next().map(jsoup_text))
}

pub(crate) fn parse_details(site: &Site, doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let root = doc.root_element();
    let info_el = select_jsoup(root, &site.info_element_selector)?
        .into_iter()
        .next()
        .ok_or_else(|| SourceError::Other("missing manga info element".to_owned()))?;
    let authors: Vec<String> = select_jsoup(info_el, &site.author_selector)?
        .into_iter()
        .map(jsoup_text)
        .filter(|text| !text.is_empty() && !text.eq_ignore_ascii_case("Updating"))
        .collect();
    let author = (!authors.is_empty()).then(|| authors.join(", "));
    let genres: Vec<String> = select_jsoup(info_el, &site.genre_selector)?
        .into_iter()
        .map(jsoup_text)
        .collect();
    let genre = Some(genres.join(", "));
    let status_text = select_jsoup(info_el, &site.status_selector)?
        .into_iter()
        .next()
        .map(jsoup_text);
    let manga_status = parse_status(status_text.as_deref());
    let desc_els = select_jsoup(root, &site.description_selector)?;
    let mut description = if site.has(Quirk::StripDescriptionBlocks) {
        desc_els
            .into_iter()
            .map(|el| text_excluding_direct_children(el, &["p", "div"]))
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        elements_text(desc_els)
    };
    let trimmed = description.trim().to_owned();
    description = trimmed;
    let thumbnail_url = select_jsoup(info_el, &site.thumbnail_selector)?
        .into_iter()
        .next()
        .map(|el| get_img_attr(site, el, base));
    let mut alt_titles = Vec::new();
    if let Some(alt_el) = select_jsoup(info_el, &site.alt_name_selector)?
        .into_iter()
        .next()
    {
        let alt = own_text(alt_el);
        if !alt.to_lowercase().contains("updating") {
            if !alt.trim().is_empty() {
                if description.trim().is_empty() {
                    description = format!("{}{alt}", site.alt_name);
                } else {
                    description = format!("{description}\n\n{}{alt}", site.alt_name);
                }
            }
            let cleaned = alt.strip_prefix(':').unwrap_or(&alt);
            for part in cleaned.split(',') {
                let trimmed = part.trim();
                if !trimmed.is_empty() && !alt_titles.iter().any(|existing| existing == trimmed) {
                    alt_titles.push(trimmed.to_owned());
                }
            }
        }
    }
    Ok(SManga {
        author,
        genre,
        status: manga_status,
        description: Some(description),
        thumbnail_url,
        alt_titles,
        ..SManga::default()
    })
}

#[must_use]
pub(crate) fn parse_status(raw: Option<&str>) -> i32 {
    let Some(text) = raw else {
        return STATUS_UNKNOWN;
    };
    let lower = text.to_lowercase();
    if COMPLETED_WORDS
        .iter()
        .any(|word| word.to_lowercase() == lower)
    {
        STATUS_COMPLETED
    } else if ONGOING_WORDS
        .iter()
        .any(|word| word.to_lowercase() == lower)
    {
        STATUS_ONGOING
    } else if lower == "çevirisi bırakıldı" {
        7
    } else {
        STATUS_UNKNOWN
    }
}

pub(crate) fn parse_chapters(
    site: &Site,
    doc: &Html,
    base: &Url,
    now_ms: i64,
) -> Result<Vec<SChapter>, SourceError> {
    if site.has(Quirk::NihonKuniChapters) {
        return parse_nihonkuni_chapters(site, doc, now_ms);
    }
    let root = doc.root_element();
    let manga_title = elements_text(select_jsoup(root, ".manga-info h1, .manga-info h3")?);
    let rows = select_jsoup(root, &site.chapter_list_selector)?;
    let mut chapters = Vec::with_capacity(rows.len());
    for row in rows {
        chapters.push(parse_chapter_row(site, row, base, &manga_title, now_ms)?);
    }
    if !site.has(Quirk::ControllerChaptersBySlug) {
        let mut seen = HashSet::with_capacity(chapters.len());
        chapters.retain(|chapter| seen.insert(chapter.url.clone()));
    }
    Ok(chapters)
}

fn parse_nihonkuni_chapters(
    site: &Site,
    doc: &Html,
    now_ms: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let row_selector = parse_selector("#chapters_raw_data > a")?;
    let title_selector = parse_selector(".chapter-name")?;
    let mut chapters = Vec::new();
    for row in doc.select(&row_selector) {
        let href = row.attr("href").unwrap_or_default().trim_start_matches('/');
        let label = row
            .select(&title_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing .chapter-name".to_owned()))?;
        let data_time = row.attr("data-time").unwrap_or_default().trim();
        chapters.push(SChapter {
            url: format!("/{href}"),
            name: jsoup_text(label),
            date_upload: parse_relative_date(
                data_time,
                now_ms,
                site.date_value_index,
                site.date_word_index,
                false,
            ),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn parse_chapter_row(
    site: &Site,
    el: ElementRef<'_>,
    base: &Url,
    manga_title: &str,
    now_ms: i64,
) -> Result<SChapter, SourceError> {
    if site.has(Quirk::ControllerChaptersByMid) {
        let time_text = elements_text(select_jsoup(el, &site.chapter_time_selector)?);
        let date_upload = if time_text.is_empty() {
            0
        } else {
            parse_relative_date(
                &time_text,
                now_ms,
                site.date_value_index,
                site.date_word_index,
                true,
            )
        };
        return Ok(SChapter {
            url: strip_domain(&abs_url(base, el, "href")),
            name: el.attr("title").unwrap_or_default().to_owned(),
            date_upload,
            ..SChapter::default()
        });
    }
    if site.has(Quirk::ControllerChaptersBySlug) {
        let time_text = elements_text(select_jsoup(el, &site.chapter_time_selector)?);
        let date_upload = if time_text.is_empty() {
            0
        } else {
            parse_relative_date(
                &time_text,
                now_ms,
                site.date_value_index,
                site.date_word_index,
                false,
            )
        };
        return Ok(SChapter {
            url: strip_domain(&abs_url(base, el, "href")),
            name: el
                .attr(&site.chapter_name_attr)
                .unwrap_or_default()
                .trim()
                .to_owned(),
            date_upload,
            ..SChapter::default()
        });
    }
    let title_prefix = format!("{manga_title} ");
    let (url, name) = if site.chapter_url_selector.is_empty() {
        let raw_name = el.attr(&site.chapter_name_attr).unwrap_or_default();
        (
            strip_domain(&abs_url(base, el, "href")),
            substring_after(raw_name, &title_prefix).to_owned(),
        )
    } else {
        let link = select_jsoup(el, &site.chapter_url_selector)?
            .into_iter()
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        let raw_name = jsoup_text(link);
        (
            strip_domain(&abs_url(base, link, "href")),
            substring_after(&raw_name, &title_prefix).to_owned(),
        )
    };
    let time_text = elements_text(select_jsoup(el, &site.chapter_time_selector)?);
    let date_upload = if time_text.is_empty() {
        0
    } else {
        let rel = parse_relative_date(
            &time_text,
            now_ms,
            site.date_value_index,
            site.date_word_index,
            false,
        );
        if rel == 0 {
            parse_absolute_date(&time_text)
        } else {
            rel
        }
    };
    Ok(SChapter {
        url,
        name,
        date_upload,
        ..SChapter::default()
    })
}

pub(crate) fn parse_pages(
    site: &Site,
    doc: &Html,
    base: &Url,
    page_url: &str,
) -> Result<Vec<Page>, SourceError> {
    if site.has(Quirk::NihonKuniPages) {
        let sel = parse_selector("img[id]")?;
        let mut pages = Vec::new();
        for img in doc.select(&sel) {
            if let Some(id) = img.attr("id")
                && NIHONKUNI_PAGE_ID_RE
                    .as_ref()
                    .is_some_and(|re| re.is_match(id))
            {
                let index = i32::try_from(pages.len()).unwrap_or(i32::MAX);
                pages.push(Page {
                    index,
                    url: String::new(),
                    image_url: Some(abs_url(base, img, "src")),
                    music_key: None,
                });
            }
        }
        return Ok(pages);
    }
    let images = select_jsoup(doc.root_element(), &site.page_list_image_selector)?;
    let mut pages = Vec::with_capacity(images.len());
    for (idx, img) in images.into_iter().enumerate() {
        let index = i32::try_from(idx).unwrap_or(i32::MAX);
        let image_url = if site.has(Quirk::Base64PageList) {
            Some(decode_base64_img(img, base))
        } else {
            Some(get_img_attr(site, img, base))
        };
        pages.push(Page {
            index,
            url: page_url.to_owned(),
            image_url,
            music_key: None,
        });
    }
    Ok(pages)
}

fn decode_base64_img(el: ElementRef<'_>, base: &Url) -> String {
    let attr = [
        "data-img",
        "data-original",
        "data-src",
        "data-srcset",
        "data-aload",
    ]
    .into_iter()
    .find(|name| el.attr(name).is_some())
    .unwrap_or("src");
    let raw = el.attr(attr).unwrap_or_default();
    if raw.contains('.') {
        abs_url(base, el, attr)
    } else {
        decode_base64_str(raw).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_status_in_multiple_languages() {
        assert_eq!(parse_status(Some("Completed")), STATUS_COMPLETED);
        assert_eq!(parse_status(Some("Đã hoàn thành")), STATUS_COMPLETED);
        assert_eq!(parse_status(Some("Ongoing")), STATUS_ONGOING);
        assert_eq!(parse_status(Some("Đang tiến hành")), STATUS_ONGOING);
        assert_eq!(parse_status(Some("Unknown")), STATUS_UNKNOWN);
        assert_eq!(parse_status(None), STATUS_UNKNOWN);
    }

    #[test]
    fn decodes_base64_page_urls() {
        let raw = "aHR0cHM6Ly9leGFtcGxlLmNvbS8xLmpwZw==";
        assert_eq!(
            decode_base64_str(raw).as_deref(),
            Some("https://example.com/1.jpg")
        );
    }

    #[test]
    fn extracts_mid_and_ddos_key() {
        assert_eq!(extract_mid("/manga-18/").as_deref(), Some("18"));
        assert_eq!(extract_mid("/manga-no-id/"), None);
        let challenge =
            "DDoS protection is activated for your IP '0123456789abcdef0123456789abcdef'";
        assert_eq!(
            extract_ddos_key(challenge).as_deref(),
            Some("0123456789abcdef0123456789abcdef")
        );
    }
}
