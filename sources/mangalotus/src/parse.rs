use std::sync::LazyLock;

use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError};
use regex::Regex;
use scraper::{ElementRef, Html};
use url::Url;

use crate::html::{abs_url, attr_of, jsoup_text, own_text, parse_selector, whole_text};
use crate::markdown;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_COMPLETED: i32 = 2;

static THUMBNAIL_SIZE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"-\d+x\d+(\.\w+)$").ok());
static HTTP_PREFIX: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^http://").ok());

fn null() -> SourceError {
    SourceError::Other("java.lang.NullPointerException: null".to_owned())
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

fn strip_thumbnail_size(src: &str) -> String {
    THUMBNAIL_SIZE.as_ref().map_or_else(
        || src.to_owned(),
        |regex| regex.replace_all(src, "$1").into_owned(),
    )
}

pub(crate) fn manga_from_element(link: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let title = attr_of(Some(link), "title").ok_or_else(null)?;
    Ok(SManga {
        url: without_domain(&abs_url(base, link, "href")),
        title: Some(title),
        thumbnail_url: link
            .select(&parse_selector("img")?)
            .next()
            .map(|image| strip_thumbnail_size(&abs_url(base, image, "src")))
            .filter(|src| !src.is_empty()),
        ..SManga::default()
    })
}

pub(crate) fn parse_listing(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cards = parse_selector(".post:not(.sticky):not(.category-yaoi-anime-online) > div > a")?;
    let mut mangas = Vec::new();
    for link in doc.select(&cards) {
        mangas.push(manga_from_element(link, base)?);
    }
    let has_next_page = doc
        .select(&parse_selector(".herald-pagination > .next")?)
        .next()
        .is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn parse_details(doc: &Html) -> Result<SManga, SourceError> {
    let title = doc
        .select(&parse_selector("h1.entry-title")?)
        .next()
        .ok_or_else(null)?;
    let paragraphs = parse_selector(".entry-content > p")?;
    let images = parse_selector("img")?;
    let text: Vec<String> = doc
        .select(&paragraphs)
        .filter(|paragraph| paragraph.select(&images).next().is_none())
        .map(whole_text)
        .collect();
    let mut genres: Vec<String> = Vec::new();
    if let Some(category) = doc.select(&parse_selector(".meta-category")?).next() {
        genres.extend(category.select(&parse_selector("a")?).map(jsoup_text));
    }
    genres.extend(
        doc.select(&parse_selector(".meta-tags > a")?)
            .map(jsoup_text),
    );
    let genre = genres.join(", ");
    let status = if doc
        .select(&parse_selector(
            "article.herald-single.tag-completed-yaoi-manga",
        )?)
        .next()
        .is_some()
    {
        STATUS_COMPLETED
    } else {
        STATUS_UNKNOWN
    };
    Ok(SManga {
        title: Some(jsoup_text(title)),
        thumbnail_url: attr_of(
            doc.select(&parse_selector("meta[property='og:image']")?)
                .next(),
            "content",
        ),
        description: markdown::description(&text.join("\n\n")),
        genre: (!genre.is_empty()).then_some(genre),
        status,
        ..SManga::default()
    })
}

pub(crate) fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters = Vec::new();
    for link in doc.select(&parse_selector(".mpp-toc a")?) {
        chapters.push(SChapter {
            url: without_domain(&abs_url(base, link, "href")),
            name: own_text(link),
            ..SChapter::default()
        });
    }
    let published = crate::date::parse_instant(
        attr_of(
            doc.select(&parse_selector("meta[property='article:published_time']")?)
                .next(),
            "content",
        )
        .as_deref(),
    );
    if chapters.is_empty() {
        chapters.push(SChapter {
            url: base.path().to_owned(),
            name: "Chapter".to_owned(),
            ..SChapter::default()
        });
    }
    chapters.reverse();
    if let Some(first) = chapters.first_mut() {
        first.date_upload = published;
    }
    Ok(chapters)
}

pub(crate) fn parse_page_list(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    Ok(doc
        .select(&parse_selector(".entry-content img")?)
        .enumerate()
        .map(|(index, image)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(upgrade_scheme(&abs_url(base, image, "src"))),
            music_key: None,
        })
        .collect())
}

fn upgrade_scheme(url: &str) -> String {
    HTTP_PREFIX.as_ref().map_or_else(
        || url.to_owned(),
        |regex| regex.replace(url, "https://").into_owned(),
    )
}

#[must_use]
pub(crate) fn is_series_post(doc: &Html) -> bool {
    parse_selector("article.herald-single")
        .is_ok_and(|selector| doc.select(&selector).next().is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_size_suffixes_are_dropped() {
        assert_eq!(
            strip_thumbnail_size("https://mangalotus.com/wp-content/uploads/a-360x480.jpg"),
            "https://mangalotus.com/wp-content/uploads/a.jpg"
        );
        assert_eq!(
            strip_thumbnail_size("https://mangalotus.com/wp-content/uploads/a.jpg"),
            "https://mangalotus.com/wp-content/uploads/a.jpg"
        );
    }

    #[test]
    fn page_images_upgrade_http_to_https() {
        assert_eq!(
            upgrade_scheme("http://yaoimangaonline.com/x.jpg"),
            "https://yaoimangaonline.com/x.jpg"
        );
        assert_eq!(
            upgrade_scheme("https://yaoimangaonline.com/x.jpg"),
            "https://yaoimangaonline.com/x.jpg"
        );
    }

    #[test]
    fn chapters_reverse_and_take_the_post_date() {
        let doc = Html::parse_document(
            "<meta property='article:published_time' content='2026-12-05T13:02:27+00:00'>
             <li class='mpp-toc'><a href='https://mangalotus.com/x/2/'><span>2</span></a></li>
             <ul class='mpp-toc'><a href='https://mangalotus.com/x/1/'>1</a></ul>",
        );
        let base = Url::parse("https://mangalotus.com/x/").unwrap();
        let chapters = parse_chapters(&doc, &base).unwrap();
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters.first().unwrap().url, "/x/1/");
        assert_eq!(chapters.first().unwrap().name, "1");
        assert_eq!(chapters.first().unwrap().date_upload, 1_796_475_747_000);
        assert_eq!(chapters.get(1).unwrap().date_upload, 0);
    }

    #[test]
    fn a_post_without_episodes_becomes_one_synthetic_chapter() {
        let doc = Html::parse_document("<p>no episodes</p>");
        let base = Url::parse("https://mangalotus.com/some-post/").unwrap();
        let chapters = parse_chapters(&doc, &base).unwrap();
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().url, "/some-post/");
        assert_eq!(chapters.first().unwrap().name, "Chapter");
    }
}
