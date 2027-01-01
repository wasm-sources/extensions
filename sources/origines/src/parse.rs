use std::collections::HashMap;
use std::fmt::Write;

use ext_common::api::{Page, SChapter, SManga, SourceError};
use scraper::{ElementRef, Html};
use url::Url;

use crate::date::parse_chapter_date;
use crate::html::{abs_url, jsoup_text, next_element_sibling, parse_selector};

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;
const STATUS_DROPPED: i32 = 7;

pub(crate) fn is_known_path(segment: &str, manga_path: &str, legacy_paths: &[String]) -> bool {
    segment == manga_path || legacy_paths.iter().any(|legacy| legacy == segment)
}

pub(crate) fn path_segments(raw: &str, manga_path: &str, legacy_paths: &[String]) -> Vec<String> {
    let owned_path;
    let path = if raw.starts_with("http") {
        if let Ok(parsed) = Url::parse(raw) {
            owned_path = parsed.path().to_owned();
            owned_path.as_str()
        } else {
            raw
        }
    } else {
        raw
    };
    let clean = path.split('?').next().unwrap_or(path);
    let clean = clean.split('#').next().unwrap_or(clean);
    clean
        .split('/')
        .filter(|segment| {
            !segment.trim().is_empty() && !is_known_path(segment, manga_path, legacy_paths)
        })
        .map(ToOwned::to_owned)
        .collect()
}

pub(crate) fn to_manga_slug(raw: &str, manga_path: &str, legacy_paths: &[String]) -> String {
    path_segments(raw, manga_path, legacy_paths)
        .into_iter()
        .next()
        .unwrap_or_else(|| raw.to_owned())
}

pub(crate) fn to_chapter_slug(raw: &str, manga_path: &str, legacy_paths: &[String]) -> String {
    path_segments(raw, manga_path, legacy_paths)
        .into_iter()
        .take(2)
        .collect::<Vec<_>>()
        .join("/")
}

pub(crate) fn parse_catalogue(
    html: &str,
    base: &Url,
    manga_path: &str,
    legacy_paths: &[String],
) -> Result<Vec<SManga>, SourceError> {
    let doc = Html::parse_fragment(html);
    let card_sel = parse_selector("a.ori-card")?;
    let title_sel = parse_selector("span.ori-card-title")?;
    let img_sel = parse_selector("img")?;

    let mut entries = Vec::new();
    for card in doc.select(&card_sel) {
        let Some(heading) = card.select(&title_sel).next() else {
            continue;
        };
        let href = card.attr("href").unwrap_or_default();
        let thumbnail_url = card
            .select(&img_sel)
            .next()
            .map(|img| abs_url(base, img, "src"));
        entries.push(SManga {
            url: to_manga_slug(href, manga_path, legacy_paths),
            title: Some(jsoup_text(heading)),
            thumbnail_url,
            ..SManga::default()
        });
    }
    Ok(entries)
}

fn each_text<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> Vec<String> {
    elements
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect()
}

pub(crate) fn parse_details(doc: &Html, base: &Url, manga: &mut SManga) -> Result<(), SourceError> {
    let dt_sel = parse_selector("div.ori-sr-infos dt")?;
    let title_sel = parse_selector("h1.ori-sr-title")?;
    let cover_sel = parse_selector("div.ori-sr-cover img")?;
    let syn_sel = parse_selector("div.ori-sr-syn-texte p")?;
    let genre_sel = parse_selector("div.ori-sr-genres a.ori-sr-genre")?;

    let mut infos = HashMap::new();
    for dt in doc.select(&dt_sel) {
        let key = jsoup_text(dt).to_lowercase();
        let value = next_element_sibling(dt).map_or_else(String::new, jsoup_text);
        infos.insert(key, value);
    }

    let heading = doc
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing h1.ori-sr-title".to_owned()))?;

    manga.title = Some(jsoup_text(heading));
    manga.thumbnail_url = doc
        .select(&cover_sel)
        .next()
        .map(|img| abs_url(base, img, "src"));
    manga.author = infos
        .get("auteur")
        .or_else(|| infos.get("scénario"))
        .cloned();
    manga.artist = infos
        .get("artiste")
        .or_else(|| infos.get("dessin"))
        .cloned();

    let mut description = String::new();
    for paragraph in each_text(doc.select(&syn_sel)) {
        let _formatted = writeln!(description, "{paragraph}");
    }
    if let Some(alt) = infos.get("nom alternatif")
        && !alt.trim().is_empty()
    {
        manga.alt_titles = vec![alt.clone()];
        description.push('\n');
        let _formatted = write!(description, "Nom alternatif: {alt}");
    }
    manga.description = Some(description.trim().to_owned());

    let mut genres = each_text(doc.select(&genre_sel));
    if let Some(kind) = infos.get("type")
        && !kind.trim().is_empty()
    {
        genres.push(kind.clone());
    }
    manga.genre = Some(genres.join(", "));
    manga.genres = genres;

    manga.status = match infos.get("statut").map(|s| s.to_lowercase()).as_deref() {
        Some("en cours") => STATUS_ONGOING,
        Some("terminé") => STATUS_COMPLETED,
        Some("en pause") => STATUS_ON_HIATUS,
        Some("annulé") => STATUS_CANCELLED,
        Some("abandonné") => STATUS_DROPPED,
        _ => STATUS_UNKNOWN,
    };
    manga.initialized = true;
    Ok(())
}

pub(crate) fn parse_chapters(
    doc: &Html,
    manga_path: &str,
    legacy_paths: &[String],
    now_ms: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let row_sel = parse_selector("div.ori-chl-row")?;
    let link_sel = parse_selector("a.ori-chl-corps")?;
    let name_sel = parse_selector("span.ori-chl-nom")?;
    let date_sel = parse_selector("span.ori-chl-date")?;

    let mut chapters = Vec::new();
    for row in doc.select(&row_sel) {
        let link = row
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing a.ori-chl-corps".to_owned()))?;
        let href = link.attr("href").unwrap_or_default();
        let name = row
            .select(&name_sel)
            .next()
            .map_or_else(|| jsoup_text(link), jsoup_text);
        let date_title = row.select(&date_sel).next().and_then(|el| el.attr("title"));
        chapters.push(SChapter {
            url: to_chapter_slug(href, manga_path, legacy_paths),
            name,
            date_upload: parse_chapter_date(date_title, now_ms),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let img_sel = parse_selector("div.reading-content img.wp-manga-chapter-img")?;
    let mut pages = Vec::new();
    for (index, img) in doc.select(&img_sel).enumerate() {
        let index = i32::try_from(index).map_err(|error| SourceError::Other(error.to_string()))?;
        let image = if img.attr("data-src").is_some() {
            abs_url(base, img, "data-src")
        } else {
            abs_url(base, img, "src")
        };
        pages.push(Page {
            index,
            url: String::new(),
            image_url: Some(image),
            music_key: None,
        });
    }
    Ok(pages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_extraction_strips_known_and_legacy_paths() {
        let legacy = vec!["catalogues".to_owned()];
        assert_eq!(
            to_manga_slug(
                "https://mangas-origines.fr/catalogues/solo-leveling/?x=1",
                "oeuvre",
                &legacy
            ),
            "solo-leveling"
        );
        assert_eq!(
            to_chapter_slug(
                "https://hentai-origines.com/manga/stop-smoking/chapitre-119/#top",
                "manga",
                &[]
            ),
            "stop-smoking/chapitre-119"
        );
        assert_eq!(to_manga_slug("/zzzz-missing", "manga", &[]), "zzzz-missing");
    }

    #[test]
    fn parse_pages_prefers_data_src_over_src() -> Result<(), Box<dyn std::error::Error>> {
        let doc = Html::parse_document(
            r#"<div class="reading-content">
                <img class="wp-manga-chapter-img" data-src="/a.webp" src="/placeholder.webp">
                <img class="wp-manga-chapter-img" src="/b.webp">
            </div>"#,
        );
        let base = Url::parse("https://hentai-origines.com/manga/x/ch-1/")?;
        let pages = parse_pages(&doc, &base)?;
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages
                .first()
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://hentai-origines.com/a.webp")
        );
        assert_eq!(
            pages
                .get(1)
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://hentai-origines.com/b.webp")
        );
        Ok(())
    }
}
