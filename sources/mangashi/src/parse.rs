use ext_common::api::{MangasPage, SChapter, SManga, SourceError};
use scraper::{ElementRef, Html, Selector};
use url::Url;

use crate::date::parse_chapter_date;

const MIN_PAGE_SIZE: usize = 20;

const STATUS_KEYWORDS: [&str; 7] = [
    "онгоинг",
    "выпускается",
    "заверш",
    "заморож",
    "приостановл",
    "заброш",
    "хиатус",
];

const TYPE_KEYWORDS: [&str; 4] = ["манга", "манхва", "маньхуа", "комикс"];

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    let mut out = String::new();
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch.is_ascii_whitespace() {
            pending_space = true;
            continue;
        }
        if pending_space && !out.is_empty() {
            out.push(' ');
        }
        pending_space = false;
        out.push(ch);
    }
    out
}

pub(crate) fn elements_text<'a>(els: impl Iterator<Item = ElementRef<'a>>) -> String {
    els.map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

pub(crate) fn img_attr(base: &Url, el: ElementRef<'_>) -> String {
    if el.attr("data-src").is_some() {
        abs_url(base, el, "data-src")
    } else {
        abs_url(base, el, "src")
    }
}

pub(crate) fn strip_domain(url: &str) -> String {
    let Ok(parsed) = Url::parse(url) else {
        return url.to_owned();
    };
    let mut path = parsed.path().to_owned();
    if let Some(query) = parsed.query() {
        path.push('?');
        path.push_str(query);
    }
    path
}

pub(crate) fn parse_catalog(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let grid_sel = selector("#manga-grid")?;
    let Some(grid) = doc.select(&grid_sel).next() else {
        return Ok(MangasPage {
            mangas: Vec::new(),
            has_next_page: false,
        });
    };
    let mut mangas: Vec<SManga> = Vec::new();
    for card in grid.children().filter_map(ElementRef::wrap) {
        if card.value().name() != "a"
            || !card
                .attr("href")
                .is_some_and(|href| href.contains("/manga/"))
        {
            continue;
        }
        let manga = card_to_manga(card, base)?;
        if !mangas.iter().any(|known| known.url == manga.url) {
            mangas.push(manga);
        }
    }
    let has_next_page = mangas.len() >= MIN_PAGE_SIZE;
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn card_to_manga(card: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let url = strip_domain(&abs_url(base, card, "href"));
    let title_sel = selector("h3, h4, .title")?;
    let img_sel = selector("img")?;
    let title = match card.select(&title_sel).next() {
        Some(heading) => jsoup_text(heading),
        None => jsoup_text(card)
            .lines()
            .find(|line| !line.trim().is_empty())
            .map_or_else(String::new, |line| line.trim().to_owned()),
    };
    if title.is_empty() {
        return Err(SourceError::Other("missing card title".to_owned()));
    }
    Ok(SManga {
        url,
        title: Some(title),
        thumbnail_url: card.select(&img_sel).next().map(|img| img_attr(base, img)),
        ..SManga::default()
    })
}

pub(crate) fn parse_manga_details(
    doc: &Html,
    base: &Url,
    new_url: &str,
) -> Result<SManga, SourceError> {
    let h1_sel = selector("h1")?;
    let title = doc
        .select(&h1_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let thumbnail_url = thumbnail(doc, base)?;
    let author = author(doc)?;
    let badges = badges(doc)?;
    let status = parse_status(badges.status.as_deref());
    let genre = genre(doc, badges.manga_type.as_deref())?;
    let description = description(doc)?;
    Ok(SManga {
        url: new_url.to_owned(),
        title: Some(title),
        thumbnail_url,
        author,
        description: Some(description),
        genres: genre
            .split(", ")
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        original_language: badges
            .manga_type
            .as_deref()
            .and_then(|s| {
                let text = s.to_lowercase();
                ["манга", "манхва", "маньхуа"]
                    .into_iter()
                    .find(|kind| text.contains(kind))
            })
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned),
        genre: Some(genre),
        status,
        initialized: true,
        ..SManga::default()
    })
}

fn thumbnail(doc: &Html, base: &Url) -> Result<Option<String>, SourceError> {
    let sel = selector(r#"meta[property="og:image"]"#)?;
    Ok(doc.select(&sel).next().map(|meta| {
        let content = meta.attr("content").unwrap_or("");
        if content.starts_with('/') {
            base.join(content).map_or_default(Into::into)
        } else {
            content.to_owned()
        }
    }))
}

fn author(doc: &Html) -> Result<Option<String>, SourceError> {
    let sel = selector(r#"a[href*="?author="]"#)?;
    Ok(doc
        .select(&sel)
        .next()
        .map(jsoup_text)
        .filter(|name| !name.is_empty()))
}

struct Badges {
    status: Option<String>,
    manga_type: Option<String>,
}

fn badges(doc: &Html) -> Result<Badges, SourceError> {
    let sel = selector("span.tracking-widest")?;
    let texts: Vec<String> = doc.select(&sel).map(jsoup_text).collect();
    let status = texts
        .iter()
        .find(|text| {
            let lower = text.to_lowercase();
            STATUS_KEYWORDS
                .iter()
                .any(|keyword| lower.contains(keyword))
        })
        .cloned();
    let manga_type = texts
        .iter()
        .find(|text| {
            let lower = text.to_lowercase();
            TYPE_KEYWORDS.iter().any(|keyword| lower.contains(keyword))
        })
        .cloned();
    Ok(Badges { status, manga_type })
}

fn genre(doc: &Html, manga_type: Option<&str>) -> Result<String, SourceError> {
    let genre_sel = selector("a[href*=manga-genre]")?;
    let tag_sel = selector(r#"a[href*="?tag="]"#)?;
    let mut items: Vec<String> = Vec::new();
    items.extend(manga_type.map(str::to_owned));
    items.extend(doc.select(&genre_sel).map(jsoup_text));
    items.extend(doc.select(&tag_sel).map(jsoup_text));
    let mut seen: Vec<String> = Vec::new();
    for item in items.into_iter().filter(|item| !item.is_empty()) {
        if !seen.contains(&item) {
            seen.push(item);
        }
    }
    Ok(seen
        .into_iter()
        .map(|item| item.strip_prefix('#').unwrap_or(&item).to_lowercase())
        .collect::<Vec<_>>()
        .join(", "))
}

fn description(doc: &Html) -> Result<String, SourceError> {
    let sel = selector(r#"div.leading-relaxed[x-ref*="descDesktop"]"#)?;
    let raw = doc
        .select(&sel)
        .next()
        .map_or_else(|| "null".to_owned(), |el| el.text().collect::<String>());
    let fragment = Html::parse_fragment(raw.trim());
    Ok(jsoup_text(fragment.root_element()))
}

#[must_use]
pub(crate) fn parse_status(raw: Option<&str>) -> i32 {
    let Some(raw) = raw else {
        return 0;
    };
    let text = raw.to_lowercase();
    if text.contains("онгоинг") || text.contains("выпускается") || text.contains("продолжается")
    {
        1
    } else if text.contains("завершен") || text.contains("завершён") || text.contains("завершена")
    {
        2
    } else if text.contains("заморож") || text.contains("приостановл") || text.contains("хиатус")
    {
        3
    } else if text.contains("заброш") {
        7
    } else {
        0
    }
}

pub(crate) fn parse_chapters<'a>(
    links: impl Iterator<Item = ElementRef<'a>>,
    base: &Url,
    now_ms: i64,
) -> Vec<SChapter> {
    links
        .filter_map(|link| parse_chapter(link, base, now_ms))
        .collect()
}

fn parse_chapter(link: ElementRef<'_>, base: &Url, now_ms: i64) -> Option<SChapter> {
    let href = link.attr("href").unwrap_or("");
    if !href.contains("/glava-") && !href.contains("/glava_") {
        return None;
    }
    let title_sel = selector("span.chapter-title").ok()?;
    link.select(&title_sel).next()?;
    let absolute = abs_url(base, link, "href");
    if absolute.is_empty() {
        return None;
    }
    let name = chapter_name(link).ok()?;
    let value = chapter_number(href);
    let date_text = chapter_date_text(link).ok()?;
    Some(SChapter {
        url: strip_domain(&absolute),
        name,
        date_upload: parse_chapter_date(&date_text, now_ms),
        number: Some(ext_common::metadata::chapter_number_string(
            if value < 0.0 { f64::NAN } else { value },
        )),
        chapter_number: value.to_string().parse().unwrap_or(-1.0),
        ..SChapter::default()
    })
}

fn chapter_name(link: ElementRef<'_>) -> Result<String, SourceError> {
    let sel = selector("span.chapter-title > span")?;
    Ok(elements_text(link.select(&sel)).trim().to_owned())
}

fn chapter_date_text(link: ElementRef<'_>) -> Result<String, SourceError> {
    let sel = selector("span span")?;
    Ok(link
        .select(&sel)
        .map(jsoup_text)
        .filter(|text| is_date_candidate(text))
        .last()
        .unwrap_or_default())
}

fn is_date_candidate(text: &str) -> bool {
    crate::date::is_absolute(text) || crate::date::is_relative(text)
}
pub(crate) fn chapter_number(href: &str) -> f64 {
    let Some(index) = href.find("/glava-").or_else(|| href.find("/glava_")) else {
        return -1.0;
    };
    let rest = &href[index + "/glava-".len()..];
    let digits: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == ',')
        .collect();
    digits.replace(',', ".").parse::<f64>().unwrap_or(-1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_numbers_come_from_the_glava_segment() {
        assert_eq!(chapter_number("/manga/x/glava-370-2/"), 370.0);
        assert_eq!(chapter_number("/manga/x/glava-12/"), 12.0);
        assert_eq!(chapter_number("/manga/x/glava_12,5/"), 12.5);
        assert_eq!(chapter_number("/manga/x/chapter-12/"), -1.0);
    }

    #[test]
    fn status_words_map_to_the_manga_constants() {
        assert_eq!(parse_status(None), 0);
        assert_eq!(parse_status(Some("Онгоинг")), 1);
        assert_eq!(parse_status(Some("• Оригинал выходит")), 0);
        assert_eq!(parse_status(Some("Завершён")), 2);
        assert_eq!(parse_status(Some("Приостановлен")), 3);
        assert_eq!(parse_status(Some("Заброшен")), 7);
        assert_eq!(parse_status(Some("Неизвестно")), 0);
    }

    #[test]
    fn date_candidates_cover_absolute_and_relative_texts() {
        assert!(is_date_candidate("30.11.2026"));
        assert!(is_date_candidate("6 дней назад"));
        assert!(!is_date_candidate("Гл.12"));
        assert!(!is_date_candidate(""));
    }
}
