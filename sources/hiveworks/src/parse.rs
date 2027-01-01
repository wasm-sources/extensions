use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use scraper::{ElementRef, Html};
use serde_json::Map;
use url::Url;

use crate::date::{parse_long_date, parse_short_date};
use crate::html::{
    absolute, first_absolute_src, first_attr, first_in, joined_text, select_all, select_in, text,
};

pub(crate) const UNSUPPORTED: &str = "This comic has a unsupported chapter list";
const UNSUPPORTED_HOSTS: [&str; 4] = [
    "sparklermonthly.com",
    "explosm.net",
    "johnnywander.com",
    "dumbingofage.com",
];

pub(crate) type BlockParser = fn(ElementRef<'_>, &Url) -> Result<SManga, SourceError>;

fn missing(what: &str) -> SourceError {
    SourceError::Other(format!("missing {what}"))
}

fn substring_after<'a>(value: &'a str, delimiter: &str) -> &'a str {
    value
        .split_once(delimiter)
        .map_or(value, |(_, after)| after)
}

fn substring_before<'a>(value: &'a str, delimiter: &str) -> &'a str {
    value
        .split_once(delimiter)
        .map_or(value, |(before, _)| before)
}

fn first_absolute_href(elements: &[ElementRef<'_>], base: &Url) -> String {
    elements
        .iter()
        .map(|element| absolute(base, element.value().attr("href")))
        .find(|value| !value.is_empty())
        .unwrap_or_default()
}

fn manga_link(block: ElementRef<'_>, base: &Url) -> Result<String, SourceError> {
    let link = first_in(block, "a.comiclink")?.ok_or_else(|| missing("a.comiclink"))?;
    Ok(absolute(base, link.value().attr("href")))
}

fn manga(url: String, block: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let title = joined_text(&select_in(block, "h1")?);
    let thumbnail_url = first_absolute_src(&select_in(block, "img")?, base);
    let artist = joined_text(&select_in(block, "h2")?);
    let artist = artist
        .strip_prefix("by")
        .unwrap_or(&artist)
        .trim()
        .to_owned();
    let description = joined_text(&select_in(block, "div.description")?);
    let genres: Vec<String> = select_in(block, "div.comicrating")?
        .into_iter()
        .map(text)
        .filter(|value| !value.is_empty())
        .collect();
    Ok(SManga {
        url,
        title: Some(title),
        artist: Some(artist.clone()),
        author: Some(artist),
        description: Some(description),
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        status: 0,
        thumbnail_url: Some(thumbnail_url),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) fn block_manga(block: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let url = manga_link(block, base)?;
    manga(url, block, base)
}

pub(crate) fn comic_blocks(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let mut mangas = Vec::new();
    for block in select_all(doc, "div.comicblock")? {
        let url = manga_link(block, base)?;
        if is_unsupported_host(&url) {
            continue;
        }
        mangas.push(manga(url, block, base)?);
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

pub(crate) fn find_block(
    doc: &Html,
    base: &Url,
    wanted: &str,
) -> Result<Option<SManga>, SourceError> {
    for block in select_all(doc, "div.comicblock")? {
        if manga_link(block, base)? == wanted {
            return block_manga(block, base).map(Some);
        }
    }
    Ok(None)
}

pub(crate) fn original_block(block: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let images = select_in(block, "img")?;
    let thumbnail = images
        .get(1)
        .map(|image| absolute(base, image.value().attr("src")))
        .ok_or_else(|| missing("second image"))?;
    let header = joined_text(&select_in(block, "div.header")?);
    let title = substring_before(&header, "by").trim().to_owned();
    let author = substring_after(&header, "by").trim().to_owned();
    let description = joined_text(&select_in(block, "div.description")?);
    let link = first_in(block, "a")?.ok_or_else(|| missing("original link"))?;
    Ok(SManga {
        url: link.value().attr("href").unwrap_or_default().to_owned(),
        title: Some(title),
        artist: Some(author.clone()),
        author: Some(author),
        description: Some(description),
        genre: None,
        status: 0,
        thumbnail_url: Some(thumbnail),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) fn is_unsupported_host(url: &str) -> bool {
    UNSUPPORTED_HOSTS.iter().any(|host| url.contains(host))
}

pub(crate) fn default_chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let scripts = select_all(doc, "div script")?;
    let script_html = scripts
        .iter()
        .map(ElementRef::inner_html)
        .collect::<Vec<_>>()
        .join("\n");
    let base_url = substring_before(substring_after(&script_html, "href='"), "'");
    let options = select_all(doc, "select[name=comic] option")?;
    if options.is_empty() {
        return Err(SourceError::Other(UNSUPPORTED.to_owned()));
    }
    Ok(options
        .into_iter()
        .skip(1)
        .map(|option| {
            let raw = text(option);
            SChapter {
                url: format!(
                    "{base_url}{}",
                    option.value().attr("value").unwrap_or_default()
                ),
                name: substring_after(&raw, "-").trim().to_owned(),
                date_upload: parse_long_date(substring_before(&raw, "-").trim()),
                chapter_number: -1.0,
                scanlator: None,
                memo: Map::new(),
                ..Default::default()
            }
        })
        .collect())
}

pub(crate) fn awkward_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters = Vec::new();
    for line in select_all(doc, "div.archive-line")? {
        let date_text = joined_text(&select_in(line, ".archive-date")?);
        let number = substring_before(substring_after(&date_text, "#"), ",");
        let chapter_number = number
            .parse::<f32>()
            .map_err(|error| SourceError::Other(format!("chapter number {number}: {error}")))?;
        let title = joined_text(&select_in(line, "div.archive-title")?);
        let game = joined_text(&select_in(line, ".archive-game")?);
        chapters.push(SChapter {
            url: first_absolute_href(&select_in(line, "a")?, base),
            name: format!("#{number} {title} ({game})"),
            date_upload: parse_short_date(substring_after(&date_text, ", ")),
            chapter_number,
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn witchy_chapters(doc: &Html, now_ms: i64) -> Result<Vec<SChapter>, SourceError> {
    let elements = select_all(doc, ".cc-storyline-pagethumb a")?;
    if elements.is_empty() {
        return Err(SourceError::Other(UNSUPPORTED.to_owned()));
    }
    Ok(elements
        .iter()
        .skip(1)
        .enumerate()
        .map(|(index, element)| SChapter {
            url: element.value().attr("href").unwrap_or_default().to_owned(),
            name: format!("Page {}", index + 1),
            date_upload: now_ms,
            chapter_number: -1.0,
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        })
        .collect())
}

pub(crate) fn ssss_chapters(
    doc: &Html,
    request: &Url,
    now_ms: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let adventures = select_all(doc, "div[id^=adv]")?.len();
    let mut chapters = Vec::new();
    for adventure in 1..=adventures {
        let elements = select_all(doc, &format!("#adv{adventure}Div a"))?;
        if elements.is_empty() {
            return Err(SourceError::Other(UNSUPPORTED.to_owned()));
        }
        for element in elements {
            let path = element.value().attr("href").unwrap_or_default();
            let url = request
                .join(&format!("../../{path}"))
                .map_or_else(|_| String::new(), String::from);
            chapters.push(SChapter {
                url,
                name: format!("Adventure {adventure} - Page {}", text(element)),
                date_upload: now_ms,
                chapter_number: -1.0,
                scanlator: None,
                memo: Map::new(),
                ..Default::default()
            });
        }
    }
    Ok(chapters)
}

pub(crate) fn pages(doc: &Html, page_url: &Url) -> Result<Vec<Page>, SourceError> {
    let mut pages: Vec<Page> = select_all(doc, "div#cc-comicbody img")?
        .into_iter()
        .map(|image| image.value().attr("src").unwrap_or_default().to_owned())
        .enumerate()
        .map(|(index, src)| page(index, src))
        .collect();
    if page_url.as_str().contains("sssscomic") {
        let path = first_attr(&select_all(doc, "img.comicnormal")?, "src");
        let url = page_url
            .join(&format!("../../{path}"))
            .map_or_else(|_| String::new(), String::from);
        pages.push(page(pages.len(), url));
    }
    Ok(pages)
}

fn page(index: usize, image_url: String) -> Page {
    Page {
        index: i32::try_from(index).unwrap_or(i32::MAX),
        url: String::new(),
        image_url: Some(image_url),
        music_key: None,
    }
}
