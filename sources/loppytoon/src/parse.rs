use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::Map;
use url::Url;

use crate::date::parse_date;
use crate::html::{
    abs_url, jsoup_text, normalize_thumbnail, own_text, parse_selector, strip_domain,
};

#[derive(Deserialize)]
pub(crate) struct SearchResult {
    slug: String,
    title: String,
    #[serde(default)]
    cover: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterResponse {
    pub html: String,
    #[serde(rename = "has_more")]
    pub has_more: bool,
}

pub(crate) fn parse_json<T: serde::de::DeserializeOwned>(body: &str) -> Result<T, SourceError> {
    serde_json::from_str(body).map_err(|error| SourceError::Other(error.to_string()))
}

pub(crate) fn search_results(
    results: Vec<SearchResult>,
    base_url: &str,
    base: &Url,
) -> Vec<SManga> {
    results
        .into_iter()
        .filter_map(|result| {
            let manga_url = format!("/truyen/{}", result.slug);
            if is_novel_url(&manga_url, base) {
                return None;
            }
            if result.title.is_empty() {
                return None;
            }
            let thumbnail_url = result.cover.map(|cover| {
                let absolute = if cover.starts_with("http") {
                    cover
                } else {
                    format!("{base_url}/storage/{cover}")
                };
                normalize_thumbnail(&absolute)
            });
            Some(new_manga(manga_url, result.title, thumbnail_url))
        })
        .collect()
}

pub(crate) fn manga_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_selector = parse_selector("div.story-result-item, div.comic-item")?;
    let mangas = doc
        .select(&item_selector)
        .filter_map(|element| manga_from_element(element, base))
        .collect();
    let next_selector = parse_selector("a[rel=next], a[aria-label*=Next]")?;
    let any_link = parse_selector("a")?;
    let has_next_page = doc.select(&next_selector).next().is_some()
        || doc
            .select(&any_link)
            .any(|link| jsoup_text(link).to_lowercase().contains("next »"));
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn manga_from_element(element: ElementRef<'_>, base: &Url) -> Option<SManga> {
    let link_selector = Selector::parse("a.story-result-title, a.story-result-cover, a").ok()?;
    let link = element.select(&link_selector).next()?;
    let manga_url = abs_url(base, link, "href");
    if is_novel_url(&manga_url, base) {
        return None;
    }
    let title_selector = Selector::parse("a.story-result-title, h3.comic-title").ok()?;
    let title = element
        .select(&title_selector)
        .next()
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .or_else(|| {
            element
                .select(&Selector::parse("img").ok()?)
                .next()
                .map(|img| img.attr("alt").unwrap_or_default().to_owned())
                .filter(|alt| !alt.is_empty())
        })?;
    let thumbnail_selector =
        Selector::parse("a.story-result-cover img, .comic-cover img, img").ok()?;
    let thumbnail_url = element
        .select(&thumbnail_selector)
        .next()
        .map(|img| normalize_thumbnail(&abs_url(base, img, "src")));
    Some(new_manga(strip_domain(&manga_url), title, thumbnail_url))
}

#[must_use]
pub(crate) fn is_novel_url(raw_url: &str, base: &Url) -> bool {
    let resolved = Url::parse(raw_url).or_else(|_| base.join(raw_url)).ok();
    let Some(parsed) = resolved else {
        return false;
    };
    let segments: Vec<&str> = parsed.path_segments().into_iter().flatten().collect();
    if segments.first() != Some(&"truyen") {
        return false;
    }
    let Some(slug) = segments.get(1) else {
        return false;
    };
    slug.split('-')
        .any(|part| part.eq_ignore_ascii_case("novel"))
}

fn new_manga(url: String, title: String, thumbnail_url: Option<String>) -> SManga {
    SManga {
        url,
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
    }
}

pub(crate) fn details(doc: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
    let title = doc
        .select(&parse_selector(
            "div.info-title h2, h1.manga-title, div.info-title",
        )?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let author = row_value(doc, "Tác giả")?;
    let genres = genre(doc)?;
    let genre = genres.join(", ");
    let thumbnail_url = doc
        .select(&parse_selector(
            ".info-cover img.main-img, .info-cover img:not(.blur-bg), img.cover-image",
        )?)
        .next()
        .map(|img| normalize_thumbnail(&abs_url(base, img, "src")));
    let alt_name = alt_name(doc)?;
    let description_text = description_text(doc)?;
    let description = match &alt_name {
        Some(alt_name) if !alt_name.is_empty() => {
            format!("Tên khác: {alt_name}\n{description_text}")
        }
        _ => description_text,
    };
    let status = row_value(doc, "Tình trạng")?.map_or(0, |text| status_from(&text));
    Ok(SManga {
        url: strip_domain(&manga.url),
        title: Some(title),
        artist: None,
        author,
        description: Some(description),
        alt_titles: alt_name.into_iter().collect(),
        original_language: genres
            .iter()
            .find_map(|v| ext_common::metadata::comic_type_language(v))
            .map(str::to_owned),
        content_rating: genres
            .iter()
            .any(|v| matches!(v.to_lowercase().as_str(), "18+" | "adult" | "smut"))
            .then_some(ext_common::api::ContentRating::Adults),
        genres,
        stats: ext_common::api::MangaStats {
            views: row_value(doc, "Lượt xem")?.as_deref().and_then(parse_count),
            ..Default::default()
        },
        extra_info: [("Nhóm dịch", Some(scanlators(doc)?.join(", ")))]
            .into_iter()
            .filter_map(|(label, value)| {
                Some(ext_common::api::ExtraInfo {
                    label: label.into(),
                    value: value.filter(|v| !v.trim().is_empty())?,
                })
            })
            .collect(),
        genre: Some(genre),
        status,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn status_from(text: &str) -> i32 {
    let lower = text.to_lowercase();
    if lower.contains("ongoing") || lower.contains("dang-tien-hanh") {
        1
    } else if lower.contains("completed") || lower.contains("hoan-thanh") {
        2
    } else {
        0
    }
}

pub(crate) fn scanlators(doc: &Html) -> Result<Vec<String>, SourceError> {
    let labels = parse_selector(".info-label")?;
    let values = parse_selector(".info-value, .info-value a")?;
    let mut names = Vec::new();
    for row in doc.select(&parse_selector(".info-row")?) {
        if row
            .select(&labels)
            .any(|v| contains(&jsoup_text(v), "Nhóm dịch"))
        {
            for name in row.select(&values).map(jsoup_text) {
                if !name.is_empty() && !names.contains(&name) {
                    names.push(name);
                }
            }
        }
    }
    Ok(names)
}
fn row_value(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let row_selector = parse_selector("div.info-row")?;
    let label_selector = parse_selector(".info-label")?;
    let value_selector = parse_selector(".info-value")?;
    for row in doc.select(&row_selector) {
        let matches = row
            .select(&label_selector)
            .next()
            .is_some_and(|element| contains(&jsoup_text(element), label));
        if matches {
            return Ok(row.select(&value_selector).next().map(jsoup_text));
        }
    }
    let meta_selector = parse_selector("span.meta-label")?;
    for meta in doc.select(&meta_selector) {
        if contains(&jsoup_text(meta), label)
            && let Some(sibling) = meta.next_siblings().find_map(ElementRef::wrap)
        {
            return Ok(Some(jsoup_text(sibling)));
        }
    }
    Ok(None)
}

fn contains(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

fn genre(doc: &Html) -> Result<Vec<String>, SourceError> {
    let selector =
        parse_selector(".tags a[href*='/the-loai/'], a[href*='/the-loai/'], .manga-tags a.tag")?;
    let mut names: Vec<String> = Vec::new();
    for link in doc.select(&selector) {
        let name = jsoup_text(link);
        let name = name.strip_prefix('#').unwrap_or(&name).trim().to_owned();
        if name != "Thể Loại" && !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    Ok(names)
}

fn alt_name(doc: &Html) -> Result<Option<String>, SourceError> {
    let direct = parse_selector("div.other-name p, div.other-name")?;
    if let Some(element) = doc.select(&direct).next() {
        return Ok(Some(jsoup_text(element)));
    }
    let meta_selector = parse_selector("span.meta-label")?;
    for meta in doc.select(&meta_selector) {
        if contains(&jsoup_text(meta), "Tên khác")
            && let Some(sibling) = meta.next_siblings().find_map(ElementRef::wrap)
        {
            return Ok(Some(jsoup_text(sibling)));
        }
    }
    Ok(None)
}

fn description_text(doc: &Html) -> Result<String, SourceError> {
    let container_selector = parse_selector("div.description, #desc, div.manga-description")?;
    let Some(container) = doc.select(&container_selector).next() else {
        return Ok(String::new());
    };
    let paragraph_selector = parse_selector("p")?;
    let paragraphs: Vec<String> = container
        .select(&paragraph_selector)
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect();
    if paragraphs.is_empty() {
        return Ok(jsoup_text(container));
    }
    Ok(paragraphs.join("\n\n"))
}

pub(crate) fn chapters(doc: &Html, base: &Url, now_millis: i64) -> Vec<SChapter> {
    let Ok(item_selector) = parse_selector("li.chapter-item, li.episode-item, a.chapter-item")
    else {
        return Vec::new();
    };
    doc.select(&item_selector)
        .filter_map(|element| chapter_from_element(element, base, now_millis))
        .collect()
}

fn chapter_from_element(element: ElementRef<'_>, base: &Url, now_millis: i64) -> Option<SChapter> {
    let link = if element.value().name() == "a" {
        Some(element)
    } else {
        element
            .select(&Selector::parse("div.episode-title a, a[href]").ok()?)
            .next()
    }?;
    let chapter_url = abs_url(base, link, "href");
    if chapter_url.is_empty() {
        return None;
    }
    let heading = element
        .select(&Selector::parse("h3").ok()?)
        .next()
        .map(jsoup_text)
        .filter(|text| !text.trim().is_empty())
        .or_else(|| {
            let text = own_text(link);
            (!text.trim().is_empty()).then_some(text)
        })
        .or_else(|| {
            let text = jsoup_text(link);
            (!text.trim().is_empty()).then_some(text)
        })?;
    let date_text = element
        .select(&Selector::parse("span.chapter-date").ok()?)
        .next()
        .map(jsoup_text);
    Some(SChapter {
        url: strip_domain(&chapter_url),
        name: heading,
        thumbnail: element
            .select(&Selector::parse(".episode-cover img, img").ok()?)
            .next()
            .and_then(|el| {
                ext_common::api::ChapterThumbnail::clamped(abs_url(base, el, "src"), 1.0)
            }),
        chapter_number: -1.0,
        scanlator: None,
        date_upload: parse_date(date_text.as_deref(), now_millis),
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) fn pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let selector = parse_selector("img.manga-image")?;
    Ok(doc
        .select(&selector)
        .enumerate()
        .map(|(index, img)| {
            let src = abs_url(base, img, "src");
            let image_url = if src.is_empty() {
                abs_url(base, img, "data-src")
            } else {
                src
            };
            Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            }
        })
        .collect())
}

fn parse_count(raw: &str) -> Option<i64> {
    let value = raw.trim().trim_start_matches(|c: char| !c.is_ascii_digit());
    let (digits, suffix) = value.split_at(
        value
            .find(|c: char| !c.is_ascii_digit() && !matches!(c, ',' | '.'))
            .unwrap_or(value.len()),
    );
    let scale = match suffix
        .trim()
        .chars()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
    {
        'k' => 1000,
        'm' => 1_000_000,
        'b' => 1_000_000_000,
        _ => return digits.replace([',', '.'], "").parse().ok(),
    };
    let value = digits.replace(',', ".").parse::<f64>().ok()? * f64::from(scale);
    format!("{value:.0}").parse().ok()
}
#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://loppytoonn.com").unwrap()
    }

    #[test]
    fn detects_novel_entries() {
        assert!(is_novel_url("/truyen/novel-lovezero", &base()));
        assert!(is_novel_url(
            "https://loppytoonn.com/truyen/my-Novel-story",
            &base()
        ));
        assert!(!is_novel_url("/truyen/doa-hoa-la-moi-nhu", &base()));
        assert!(!is_novel_url("https://loppytoonn.com/the-loai", &base()));
    }

    #[test]
    fn maps_status_text() {
        assert_eq!(status_from("Đang tiến hành"), 0);
        assert_eq!(status_from("Ongoing"), 1);
        assert_eq!(status_from("Completed"), 2);
    }

    #[test]
    fn reads_the_description_paragraphs() {
        let html = r#"<div class="description"><p>A</p><p></p><p>B</p></div>"#;
        let doc = Html::parse_document(html);
        assert_eq!(description_text(&doc).unwrap(), "A\n\nB");
    }
}
