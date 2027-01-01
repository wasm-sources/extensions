use std::collections::HashSet;

use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError};
use scraper::{ElementRef, Html, Selector};
use url::Url;

use crate::html::{
    abs_url, attr_of, base_url_of, direct_text_nodes, jsoup_text, parse_selector, text_of,
};
use crate::markdown::MarkdownBuilder;

pub(crate) const PAGE_SIZE: usize = 48;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

fn null() -> SourceError {
    SourceError::Other("java.lang.NullPointerException: null".to_owned())
}

fn nullable(el: Option<ElementRef<'_>>) -> Result<ElementRef<'_>, SourceError> {
    el.ok_or_else(null)
}

#[must_use]
pub(crate) fn without_domain(raw: &str) -> String {
    let Ok(url) = Url::parse(raw) else {
        return raw.to_owned();
    };
    let mut out = decode_percent(url.path());
    if let Some(query) = url.query() {
        out.push('?');
        out.push_str(query);
    }
    out
}

fn decode_percent(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex_value),
                bytes.get(index + 2).copied().and_then(hex_value),
            )
        {
            out.push(high * 16 + low);
            index += 3;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn series_card(card: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link = nullable(card.select(&parse_selector("a")?).next())?;
    let name = nullable(card.select(&parse_selector(".mangaName")?).next())?;
    Ok(SManga {
        url: without_domain(&abs_url(base, link, "href")),
        title: Some(jsoup_text(name)),
        thumbnail_url: card
            .select(&parse_selector("img")?)
            .next()
            .map(|image| abs_url(base, image, "src"))
            .filter(|src| !src.is_empty()),
        ..SManga::default()
    })
}

pub(crate) fn parse_listing(
    doc: &Html,
    base: &Url,
    flag: &str,
) -> Result<(Vec<SManga>, bool), SourceError> {
    let flag = parse_selector(&format!(".cover-lang-flags .fi-{flag}"))?;
    let cards: Vec<ElementRef<'_>> = doc
        .select(&parse_selector("#genre-media-flow .manga-item")?)
        .collect();
    let has_next_page = cards.len() >= PAGE_SIZE;
    let mut mangas = Vec::new();
    for card in cards {
        if card.select(&flag).next().is_none() {
            continue;
        }
        mangas.push(series_card(card, base)?);
    }
    Ok((mangas, has_next_page))
}

pub(crate) fn parse_series(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = nullable(doc.select(&parse_selector("h1.title")?).next())?;
    let authors: Vec<String> = doc
        .select(&parse_selector("a.detail-author-link")?)
        .map(jsoup_text)
        .collect();
    let mut chips: Vec<String> = doc
        .select(&parse_selector(
            ".detail-meta-chip[class*=detail-meta-chip--]",
        )?)
        .map(jsoup_text)
        .collect();
    chips.extend(doc.select(&parse_selector("ul.tag a")?).map(jsoup_text));
    let status = if doc
        .select(&parse_selector(".detail-meta-chip.chip-ongoing")?)
        .next()
        .is_some()
    {
        STATUS_ONGOING
    } else if doc
        .select(&parse_selector(".detail-meta-chip.chip-done")?)
        .next()
        .is_some()
    {
        STATUS_COMPLETED
    } else {
        STATUS_UNKNOWN
    };
    let alt: Vec<String> = doc
        .select(&parse_selector("#alt-titles")?)
        .next()
        .map_or_default(direct_text_nodes)
        .into_iter()
        .filter(|text| !text.is_empty())
        .collect();
    let mut builder = MarkdownBuilder::new();
    builder.description_html(doc.select(&parse_selector("#syn-clamp")?).next(), base);
    builder.alt_titles(alt.clone(), "Alternative Names");
    Ok(SManga {
        title: Some(jsoup_text(title)),
        thumbnail_url: doc
            .select(&parse_selector("img.image")?)
            .next()
            .map(|image| abs_url(base, image, "src"))
            .filter(|src| !src.is_empty()),
        author: join_or_none(&authors),
        alt_titles: alt,
        original_language: canonical_url(doc, base)
            .ok()
            .as_ref()
            .and_then(|u| u.path_segments()?.next())
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned),
        genres: join_distinct_or_none(&chips)
            .as_deref()
            .unwrap_or_default()
            .split(", ")
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        genre: join_distinct_or_none(&chips),
        status,
        description: builder.build(),
        ..SManga::default()
    })
}

pub(crate) fn parse_chapters(doc: &Html, lang: &str) -> Result<Vec<SChapter>, SourceError> {
    let rows: Selector = parse_selector("#episode-list > li[data-ep-num]")?;
    let name = parse_selector("h3.name")?;
    let time = parse_selector("p.time")?;
    let link = parse_selector(&format!(".ch-langs a[data-lang=\"{lang}\"]"))?;
    let mut chapters = Vec::new();
    for row in doc.select(&rows) {
        let Some(link) = row.select(&link).next() else {
            continue;
        };
        let href = attr_of(Some(link), "href").unwrap_or_default();
        let chapter_name = nullable(row.select(&name).next())?;
        let number = attr_of(Some(row), "data-ep-num")
            .and_then(|value| value.parse::<f32>().ok())
            .unwrap_or(-1.0);
        chapters.push(SChapter {
            url: without_domain(&href),
            name: jsoup_text(chapter_name),
            number: Some(ext_common::metadata::chapter_number_string(
                attr_of(Some(row), "data-ep-num")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(f64::NAN),
            )),
            chapter_number: number,
            date_upload: crate::date::parse_iso_date(text_of(row.select(&time).next()).as_deref()),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn parse_page_list(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    Ok(doc
        .select(&parse_selector("#rdr-panels img[data-src]")?)
        .enumerate()
        .map(|(index, image)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_url(base, image, "data-src")),
            music_key: None,
        })
        .collect())
}

pub(crate) fn canonical_url(doc: &Html, base: &Url) -> Result<Url, SourceError> {
    let canonical = nullable(doc.select(&parse_selector("link[rel=canonical]")?).next())?;
    base_url_of(&abs_url(base, canonical, "href"))
}

pub(crate) fn page(mangas: Vec<SManga>, has_next_page: bool) -> MangasPage {
    MangasPage {
        mangas,
        has_next_page,
    }
}

fn join_or_none(values: &[String]) -> Option<String> {
    let joined = values.join(", ");
    (!joined.is_empty()).then_some(joined)
}

fn join_distinct_or_none(values: &[String]) -> Option<String> {
    let mut seen = HashSet::new();
    let joined = values
        .iter()
        .filter(|value| seen.insert((*value).clone()))
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    (!joined.is_empty()).then_some(joined)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_drop_the_domain_and_keep_the_query() {
        assert_eq!(
            without_domain("https://qtoon.org/manhwa/1395/jinx-yaoi"),
            "/manhwa/1395/jinx-yaoi"
        );
        assert_eq!(
            without_domain("https://qtoon.org/browse?sort=latest&page=2"),
            "/browse?sort=latest&page=2"
        );
        assert_eq!(
            without_domain("https://qtoon.org/manhwa/9489/On-The-Way-To%20Meet-Mom"),
            "/manhwa/9489/On-The-Way-To Meet-Mom"
        );
        assert_eq!(without_domain("/already"), "/already");
    }

    #[test]
    fn chapter_rows_keep_the_matching_language_link() {
        let doc = Html::parse_document(
            "<ul id='episode-list'>
               <li data-ep-num='12.5' data-langs='en,fr'>
                 <h3 class='name'>Episode 12.5</h3>
                 <p class='time'>2026-12-02</p>
                 <div class='ch-langs'>
                   <a href='https://qtoon.org/read/1' data-lang='en'>EN</a>
                   <a href='https://qtoon.org/read/2' data-lang='fr'>FR</a>
                 </div>
               </li>
               <li data-ep-num='12'>
                 <div class='ch-langs'><a href='https://qtoon.org/read/3' data-lang='es'>ES</a></div>
               </li>
             </ul>",
        );
        let chapters = parse_chapters(&doc, "fr").unwrap();
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().url, "/read/2");
        assert_eq!(chapters.first().unwrap().name, "Episode 12.5");
        assert_eq!(chapters.first().unwrap().chapter_number, 12.5);
        assert!(chapters.first().unwrap().date_upload > 0);
    }

    #[test]
    fn a_non_numeric_chapter_number_falls_back_to_minus_one() {
        let doc = Html::parse_document(
            "<ul id='episode-list'>
               <li data-ep-num='special'>
                 <h3 class='name'>Extra</h3>
                 <div class='ch-langs'><a href='/read/9' data-lang='en'>EN</a></div>
               </li>
             </ul>",
        );
        let chapters = parse_chapters(&doc, "en").unwrap();
        assert_eq!(chapters.first().unwrap().chapter_number, -1.0);
        assert_eq!(chapters.first().unwrap().date_upload, 0);
    }
}
