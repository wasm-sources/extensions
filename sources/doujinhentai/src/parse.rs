use std::sync::LazyLock;

use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use url::Url;

use crate::date::parse_chapter_date;
use crate::html::{abs_url, jsoup_text, parse_selector, strip_domain, texts};

const CARD_SELECTOR: &str = "div.group.bg-white.rounded-2xl a.block";
const CHAPTER_SELECTOR: &str = "div.flex.items-center.gap-4.p-3.mb-2.border.rounded-lg";

static PAGE_URLS_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"const pageUrls\s*=\s*(\{[^;]+\})").ok());
static PAGE_ENTRIES_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#""([0-9]+)"\s*:\s*"([^"]+)""#).ok());

pub(crate) fn mangas_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_selector = parse_selector(CARD_SELECTOR)?;
    let title_selector = parse_selector("h3.font-bold")?;
    let img_selector = parse_selector("img")?;
    let next_selector = parse_selector("a[rel=next]")?;
    let mangas = doc
        .select(&card_selector)
        .filter_map(|card| manga_from_card(card, base, &title_selector, &img_selector))
        .collect();
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_selector).next().is_some(),
    })
}

fn manga_from_card(
    card: ElementRef<'_>,
    base: &Url,
    title_selector: &Selector,
    img_selector: &Selector,
) -> Option<SManga> {
    let title = jsoup_text(card.select(title_selector).next()?);
    let thumbnail_url = card
        .select(img_selector)
        .next()
        .map(|img| src_or_data_src(base, img));
    Some(SManga {
        url: strip_domain(card.attr("href").unwrap_or_default()),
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
    })
}

fn src_or_data_src(base: &Url, img: ElementRef<'_>) -> String {
    let src = abs_url(base, img, "src");
    if src.is_empty() {
        abs_url(base, img, "data-src")
    } else {
        src
    }
}

fn abs_src_or_raw(base: &Url, img: ElementRef<'_>) -> String {
    let src = abs_url(base, img, "src");
    if src.is_empty() {
        img.attr("src").unwrap_or_default().to_owned()
    } else {
        src
    }
}

pub(crate) fn manga_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let main = match doc.select(&parse_selector("main#main-content")?).next() {
        Some(main) => main,
        None => doc
            .select(&parse_selector("body")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing document body".to_owned()))?,
    };
    let title = main
        .select(&parse_selector("h1")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let authors = texts(main.select(&parse_selector("a[rel=author]")?));
    let artists = texts(main.select(&parse_selector("a[href*='/artist/']")?));
    let description = main
        .select(&parse_selector("div.prose")?)
        .next()
        .map(jsoup_text);
    let categories = texts(main.select(&parse_selector("a[rel=tag][href*='/category/']")?));
    let tags: Vec<String> = main
        .select(&parse_selector("a[rel=tag][href*='/tag/']")?)
        .map(jsoup_text)
        .map(|text| text.trim_start_matches('#').to_owned())
        .filter(|text| !text.is_empty())
        .collect();
    let status_text = main
        .select(&parse_selector("span[aria-label^=Estado]")?)
        .next()
        .map(jsoup_text)
        .or_else(|| {
            main.select(&parse_selector("div.absolute span").ok()?)
                .next()
                .map(jsoup_text)
        })
        .unwrap_or_default();
    let thumbnail_url = main
        .select(&parse_selector("figure img")?)
        .next()
        .map(|img| abs_url(base, img, "src"));
    Ok(SManga {
        url: String::new(),
        title: Some(title),
        artist: pick(&artists, &authors),
        author: pick(&authors, &artists),
        description,
        genre: join_distinct(categories.into_iter().chain(tags)),
        status: status_from(&status_text),
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn pick(primary: &[String], fallback: &[String]) -> Option<String> {
    let chosen = if primary.is_empty() {
        fallback
    } else {
        primary
    };
    (!chosen.is_empty()).then(|| chosen.join(", "))
}

fn join_distinct(items: impl Iterator<Item = String>) -> Option<String> {
    let mut seen: Vec<String> = Vec::new();
    for item in items {
        if !seen.contains(&item) {
            seen.push(item);
        }
    }
    (!seen.is_empty()).then(|| seen.join(", "))
}

fn status_from(text: &str) -> i32 {
    let lower = text.to_lowercase();
    if lower.contains("ongoing") || lower.contains("en curso") {
        1
    } else if lower.contains("complet") {
        2
    } else {
        0
    }
}

pub(crate) fn chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let chapter_selector = parse_selector(CHAPTER_SELECTOR)?;
    let bold_link_selector = parse_selector("div.flex-1 > a.font-bold")?;
    let any_link_selector = parse_selector("div.flex-1 a")?;
    let subtitle_selector = parse_selector("div.flex-1 div.text-sm.font-medium")?;
    let scanlator_selector = parse_selector("div.text-sm.text-right a[href*='/user/']")?;
    let date_selector = parse_selector("div.text-sm.text-right span.font-medium")?;
    let selectors = ChapterSelectors {
        bold_link: &bold_link_selector,
        any_link: &any_link_selector,
        subtitle: &subtitle_selector,
        scanlator: &scanlator_selector,
        date: &date_selector,
    };
    Ok(doc
        .select(&chapter_selector)
        .map(|element| chapter_from_element(element, base, &selectors))
        .collect())
}

struct ChapterSelectors<'a> {
    bold_link: &'a Selector,
    any_link: &'a Selector,
    subtitle: &'a Selector,
    scanlator: &'a Selector,
    date: &'a Selector,
}

fn chapter_from_element(
    element: ElementRef<'_>,
    base: &Url,
    selectors: &ChapterSelectors<'_>,
) -> SChapter {
    let link = element
        .select(selectors.bold_link)
        .next()
        .or_else(|| element.select(selectors.any_link).next());
    let base_name = link.map_or_else(String::new, |link| {
        let text = jsoup_text(link);
        text.strip_prefix("Leer ").unwrap_or(&text).to_owned()
    });
    let subtitle = element
        .select(selectors.subtitle)
        .next()
        .map_or_default(jsoup_text);
    let name = if subtitle.is_empty() || subtitle == base_name {
        base_name
    } else {
        format!("{base_name}: {subtitle}")
    };
    let scanlator = element.select(selectors.scanlator).next().map(jsoup_text);
    let date_text = element
        .select(selectors.date)
        .last()
        .map_or_default(jsoup_text);
    let date_upload = if date_text.is_empty() {
        0
    } else {
        parse_chapter_date(&date_text)
    };
    SChapter {
        url: link.map_or(String::new(), |link| {
            strip_domain(&abs_url(base, link, "href"))
        }),
        name,
        chapter_number: -1.0,
        scanlator,
        date_upload,
        memo: Map::new(),
        ..Default::default()
    }
}

pub(crate) fn page_list(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let script_selector = parse_selector("script")?;
    let script = doc
        .select(&script_selector)
        .map(|element| element.text().collect::<String>())
        .find(|data| data.contains("pageUrls"));
    if let Some(data) = script
        && let Some(pages) = embedded_pages(&data)
        && !pages.is_empty()
    {
        return Ok(pages);
    }
    let vertical_selector = parse_selector("div#vertical-pages-container div[data-page] img")?;
    let vertical: Vec<Page> = doc
        .select(&vertical_selector)
        .enumerate()
        .map(|(index, img)| page_from_img(index, img, base))
        .collect();
    if !vertical.is_empty() {
        return Ok(vertical);
    }
    let single_selector = parse_selector("div.single-page-mode img.manga-image")?;
    Ok(doc
        .select(&single_selector)
        .enumerate()
        .map(|(index, img)| page_from_img(index, img, base))
        .collect())
}

fn page_from_img(index: usize, img: ElementRef<'_>, base: &Url) -> Page {
    Page {
        index: i32::try_from(index).unwrap_or(i32::MAX),
        url: String::new(),
        image_url: Some(abs_src_or_raw(base, img)),
        music_key: None,
    }
}

fn embedded_pages(data: &str) -> Option<Vec<Page>> {
    let json = PAGE_URLS_RE
        .as_ref()?
        .captures(data)?
        .get(1)?
        .as_str()
        .to_owned();
    let entry_re = PAGE_ENTRIES_RE.as_ref()?;
    let mut pages: Vec<Page> = entry_re
        .captures_iter(&json)
        .filter_map(|captures| {
            let key = captures.get(1)?.as_str().parse::<i32>().ok()?;
            let image_url = captures.get(2)?.as_str().replace("\\/", "/");
            Some(Page {
                index: key - 1,
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
        })
        .collect();
    pages.sort_by_key(|page| page.index);
    Some(pages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_embedded_page_urls_under_their_index() {
        let data = r#"const pageUrls = {"2":"https:\/\/cdn\/02.jpg","1":"https:\/\/cdn\/01.jpg"};"#;
        let pages = embedded_pages(data).expect("pages");
        assert_eq!(pages.len(), 2);
        assert_eq!(pages.first().unwrap().index, 0);
        assert_eq!(
            pages.first().unwrap().image_url.as_deref(),
            Some("https://cdn/01.jpg")
        );
        assert_eq!(pages.get(1).unwrap().index, 1);
    }

    #[test]
    fn maps_the_status_text() {
        assert_eq!(status_from("Estado: Complete"), 2);
        assert_eq!(status_from("En curso"), 1);
        assert_eq!(status_from("Ongoing"), 1);
        assert_eq!(status_from(""), 0);
    }
}
