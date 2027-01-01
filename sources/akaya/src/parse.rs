use std::sync::LazyLock;

use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use regex::Regex;
use scraper::{ElementRef, Html};
use url::Url;

use crate::html::{abs_url, closest, own_text, selector, strip_domain, text, text_of};

static GENRES_LABEL_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^Géneros$").ok());

const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const CANCELLED: i32 = 5;

fn has_next_page(doc: &Html) -> Result<bool, SourceError> {
    let nav_sel = selector("nav[aria-label='Pagination Navigation'] button")?;
    Ok(doc.select(&nav_sel).any(|button| {
        button
            .attr("wire:click")
            .is_some_and(|value| value.contains("nextPage"))
    }))
}

fn make_manga(title: String, raw_url: &str, thumbnail_url: Option<String>) -> SManga {
    SManga {
        url: strip_domain(raw_url),
        title: Some(title),
        thumbnail_url,
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: serde_json::Map::new(),
        ..Default::default()
    }
}

pub(crate) fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_sel = selector("div[role=link]")?;
    let image_sel = selector(r#"img[src*="api.akayamedia.com/content/"]"#)?;
    let link_sel = selector(r#"a[href*="/serie/"]"#)?;
    let heading_sel = selector("h1")?;

    let mut mangas = Vec::new();
    for card in doc.select(&card_sel) {
        let Some(image) = card.select(&image_sel).next() else {
            continue;
        };
        let Some(link) = card.select(&link_sel).next() else {
            continue;
        };
        let alt = image.attr("alt").unwrap_or("").trim();
        let title = if alt.is_empty() {
            text_of(card.select(&heading_sel).next())
        } else {
            alt.to_owned()
        };
        mangas.push(make_manga(
            title,
            link.attr("href").unwrap_or(""),
            Some(abs_url(base, image, "src")),
        ));
    }

    Ok(MangasPage {
        mangas,
        has_next_page: has_next_page(doc)?,
    })
}

fn title_from(link: ElementRef<'_>) -> Result<String, SourceError> {
    let card = closest(link, &selector("div[role=link]")?).unwrap_or(link);
    let image_sel = selector("img")?;
    let image = card
        .select(&image_sel)
        .next()
        .or_else(|| link.select(&image_sel).next());
    let flux = link
        .select(&selector("div[data-flux-text]")?)
        .next()
        .map(text);
    let heading = card.select(&selector("h1, h2, h3, h4")?).next().map(text);
    let alt = image.map(|el| el.attr("alt").unwrap_or("").trim().to_owned());
    Ok([flux, heading, alt]
        .into_iter()
        .flatten()
        .map(|candidate| candidate.trim().to_owned())
        .find(|candidate| !candidate.is_empty() && !candidate.eq_ignore_ascii_case("Card Image"))
        .unwrap_or_default())
}

pub(crate) fn parse_livewire_manga_list(html: &str, base: &Url) -> Result<MangasPage, SourceError> {
    let doc = Html::parse_document(html);
    let link_sel = selector(r#"a[href*="/serie/"]"#)?;
    let image_sel = selector("img")?;
    let mut mangas: Vec<SManga> = Vec::new();
    for link in doc.select(&link_sel) {
        let title = title_from(link)?;
        if title.is_empty() {
            continue;
        }
        let card = closest(link, &selector("div[role=link]")?).unwrap_or(link);
        let image = card
            .select(&image_sel)
            .next()
            .or_else(|| link.select(&image_sel).next());
        let manga = make_manga(
            title,
            link.attr("href").unwrap_or(""),
            image.map(|el| abs_url(base, el, "src")),
        );
        if mangas.iter().any(|existing| existing.url == manga.url) {
            continue;
        }
        mangas.push(manga);
    }
    Ok(MangasPage {
        mangas,
        has_next_page: has_next_page(&doc)?,
    })
}

fn genre_names(doc: &Html) -> Result<Vec<String>, SourceError> {
    let div_sel = selector("div")?;
    let list_sel = selector("ul li span")?;
    let mut names: Vec<String> = Vec::new();
    for div in doc.select(&div_sel) {
        let labelled = div.children().filter_map(ElementRef::wrap).any(|child| {
            child.value().name() == "span"
                && GENRES_LABEL_RE
                    .as_ref()
                    .is_some_and(|re| re.is_match(&own_text(child)))
        });
        if !labelled {
            continue;
        }
        for name in div.select(&list_sel).map(text) {
            if name.is_empty() || names.contains(&name) {
                continue;
            }
            names.push(name);
        }
    }
    Ok(names)
}

fn author_names(doc: &Html) -> Result<Vec<String>, SourceError> {
    let sel = selector(r#"a[href*="/user/"] .truncate"#)?;
    let mut names: Vec<String> = Vec::new();
    for name in doc.select(&sel).map(text) {
        if name.is_empty() || names.contains(&name) {
            continue;
        }
        names.push(name);
    }
    Ok(names)
}

pub(crate) fn parse_manga_details(doc: &Html) -> Result<SManga, SourceError> {
    let header_sel = selector("header.masthead > div.container > div.row")?;
    let status_sel = selector("span.text-sm.whitespace-nowrap")?;
    let description_sel = selector("p.text-gray-500.text-sm")?;
    let cover_sel = selector("meta[property=\"og:image\"]")?;

    let header = doc.select(&header_sel).next();
    let status_text = text_of(doc.select(&status_sel).next()).to_lowercase();
    let status = if status_text.contains("finalizada") {
        COMPLETED
    } else if status_text.contains("cancelada") {
        CANCELLED
    } else {
        ONGOING
    };
    let genres = genre_names(doc)?;
    let authors = author_names(doc)?;
    let title = match header {
        Some(element) => text_of(element.select(&selector(".serie-head-title")?).next()),
        None => String::new(),
    };
    let thumbnail_url = doc
        .select(&cover_sel)
        .next()
        .and_then(|element| element.attr("content"))
        .map(|content| content.replace("/chapters/", "/content/"));
    Ok(SManga {
        url: String::new(),
        title: Some(title),
        thumbnail_url,
        artist: None,
        author: Some(authors.join(", ")),
        description: Some(text_of(doc.select(&description_sel).next())),
        genre: Some(genres.join(", ")),
        status,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: serde_json::Map::new(),
        ..Default::default()
    })
}

fn parse_date(date: Option<&str>) -> i64 {
    let Some(date) = date else {
        return 0;
    };
    let Ok(parsed) = NaiveDate::parse_from_str(date.trim(), "%d/%m/%Y") else {
        return 0;
    };
    Local
        .from_local_datetime(&parsed.and_hms_opt(0, 0, 0).unwrap_or_default())
        .earliest()
        .map_or(0, |start| start.timestamp_millis())
}

pub(crate) fn parse_chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = selector("#chapters-container a[href*=\"/chapter/\"]")?;
    let date_sel = selector("span.text-gray-300.text-sm")?;
    let mut chapters = Vec::new();
    for link in doc.select(&link_sel) {
        let url = link.attr("href").unwrap_or("");
        if url.trim().is_empty() {
            continue;
        }
        let mut name = text(link);
        if name.is_empty() {
            name = link
                .parent()
                .and_then(ElementRef::wrap)
                .map_or_else(String::new, text);
        }
        if name.is_empty() {
            continue;
        }
        let parent = link.parent().and_then(ElementRef::wrap);
        let date = parent
            .and_then(|element| element.select(&date_sel).next())
            .map(text);
        chapters.push(SChapter {
            url: strip_domain(url),
            name,
            chapter_number: -1.0,
            scanlator: None,
            date_upload: parse_date(date.as_deref()),
            memo: serde_json::Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn format_chapters(chapters: Vec<SChapter>) -> Vec<SChapter> {
    let mut unique: Vec<SChapter> = Vec::new();
    for chapter in chapters {
        if unique.iter().any(|existing| existing.url == chapter.url) {
            continue;
        }
        unique.push(chapter);
    }
    unique.reverse();
    let total = unique.len();
    unique
        .into_iter()
        .enumerate()
        .map(|(index, mut chapter)| {
            chapter.name = format!("Cap {}", total - index);
            chapter
        })
        .collect()
}

pub(crate) fn parse_page_list(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let image_sel = selector("img")?;
    let script_sel = selector("script")?;
    let mut urls: Vec<String> = Vec::new();
    for image in doc.select(&image_sel) {
        let candidate = [
            abs_url(base, image, "src"),
            abs_url(base, image, "data-src"),
            abs_url(base, image, "data-original"),
            abs_url(base, image, "data-lazy-src"),
        ]
        .into_iter()
        .find(|url| {
            !url.is_empty() && (url.contains("api.akayamedia.com") || url.contains("/chapters/"))
        });
        if let Some(url) = candidate
            && !urls.contains(&url)
        {
            urls.push(url);
        }
    }
    if !urls.is_empty() {
        return Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect());
    }
    let script = doc
        .select(&script_sel)
        .find(|element| text(*element).contains("chapterData"))
        .map(text);
    let Some(script) = script else {
        return Ok(Vec::new());
    };
    Ok(images_from_script(&script))
}

fn images_from_script(script: &str) -> Vec<Page> {
    let after = script
        .split_once("var chapterData =")
        .map_or(script, |(_prefix, rest)| rest);
    let json_string = after
        .split_once(';')
        .map_or(after, |(body, _rest)| body)
        .trim();
    let Ok(data) = serde_json::from_str::<crate::dto::ChapterData>(json_string) else {
        return Vec::new();
    };
    data.sorted_images()
        .into_iter()
        .enumerate()
        .map(|(index, image)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(format!(
                "https://api.akayamedia.com/chapters/{}",
                image.image
            )),
            music_key: None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_names_are_numbered_after_reversal() {
        let chapters = vec![
            SChapter {
                url: "/chapter/2".to_owned(),
                name: "second".to_owned(),
                ..SChapter::default()
            },
            SChapter {
                url: "/chapter/1".to_owned(),
                name: "first".to_owned(),
                ..SChapter::default()
            },
            SChapter {
                url: "/chapter/2".to_owned(),
                name: "duplicate".to_owned(),
                ..SChapter::default()
            },
        ];
        let formatted = format_chapters(chapters);
        assert_eq!(formatted.len(), 2);
        assert_eq!(formatted.first().unwrap().url, "/chapter/1");
        assert_eq!(formatted.first().unwrap().name, "Cap 2");
        assert_eq!(formatted.get(1).unwrap().name, "Cap 1");
    }

    #[test]
    fn parse_date_accepts_day_month_year() {
        let parsed = parse_date(Some("19/08/2020"));
        assert!(parsed > 1_590_000_000_000);
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("hace 2 días")), 0);
    }

    #[test]
    fn script_images_are_sorted_by_order() {
        let script = r#"var chapterData = {"images":[{"image":"b.png","order_sort":2},{"image":"a.png","order_sort":1}]};"#;
        let pages = images_from_script(script);
        assert_eq!(
            pages.first().unwrap().image_url.as_deref(),
            Some("https://api.akayamedia.com/chapters/a.png")
        );
        assert_eq!(
            pages.get(1).unwrap().image_url.as_deref(),
            Some("https://api.akayamedia.com/chapters/b.png")
        );
    }
}
