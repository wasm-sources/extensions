use ext_common::api::{Page, SChapter, SManga, SourceError, UpdateStrategy};
use scraper::{ElementRef, Html};
use serde_json::Map;
use url::Url;

use crate::html::{abs_url, select_all, select_first};

const AUTHOR: &str = "WLOP";
const STATUS_ONGOING: i32 = 1;
const TEXT_CARD_ERROR: &str = "text cards need Android text rendering, which this host lacks";

fn missing(what: &str) -> SourceError {
    SourceError::Other(format!("missing {what}"))
}

fn attr_or_empty(el: ElementRef<'_>, name: &str) -> String {
    el.value().attr(name).unwrap_or_default().to_owned()
}

fn has_class(el: ElementRef<'_>, class: &str) -> bool {
    el.value().classes().any(|value| value == class)
}

fn cover_url(style: &str, base_url: &str) -> Option<String> {
    let rest = style.split_once("url('")?.1;
    let path = rest.split_once("')")?.0;
    (!path.trim().is_empty()).then(|| format!("{base_url}/{path}"))
}

pub(crate) fn parse_manga(body: &str, base_url: &str, attr: &str) -> Result<SManga, SourceError> {
    let doc = Html::parse_document(body);
    let root = doc.root_element();
    let title = select_first(root, "#site-title")?.ok_or_else(|| missing("#site-title"))?;
    let cover = select_first(root, "a.chapter-row")?
        .and_then(|row| row.value().attr("style"))
        .and_then(|style| cover_url(style, base_url));
    let description = select_first(root, "p.subtitle")?.map(|el| attr_or_empty(el, attr));
    Ok(SManga {
        url: "/".to_owned(),
        title: Some(attr_or_empty(title, attr)),
        artist: Some(AUTHOR.to_owned()),
        author: Some(AUTHOR.to_owned()),
        description,
        genre: None,
        status: STATUS_ONGOING,
        thumbnail_url: cover,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn encoded_path(absolute: &str) -> String {
    Url::parse(absolute).map_or_else(|_| absolute.to_owned(), |url| url.path().to_owned())
}

pub(crate) fn parse_chapters(
    body: &str,
    base: &Url,
    attr: &str,
) -> Result<Vec<SChapter>, SourceError> {
    let doc = Html::parse_document(body);
    let mut chapters = Vec::new();
    for row in select_all(doc.root_element(), "nav.catalog a.chapter-row")? {
        let name = select_first(row, ".chapter-name")?.ok_or_else(|| missing(".chapter-name"))?;
        chapters.push(SChapter {
            url: encoded_path(&abs_url(base, row, "href")),
            name: attr_or_empty(name, attr),
            date_upload: 0,
            chapter_number: -1.0,
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

fn localized_present(el: ElementRef<'_>, attr: &str) -> bool {
    match el.value().attr(attr) {
        Some(value) => !value.trim().is_empty(),
        None => el.text().any(|text| !text.trim().is_empty()),
    }
}

fn paragraph_has_text(el: ElementRef<'_>, attr: &str) -> bool {
    let sources: Vec<ElementRef<'_>> = el
        .descendants()
        .filter_map(ElementRef::wrap)
        .filter(|source| source.value().attr(attr).is_some())
        .collect();
    if sources.is_empty() {
        return localized_present(el, attr);
    }
    sources
        .into_iter()
        .any(|source| localized_present(source, attr))
}

fn block_has_text(el: ElementRef<'_>, attr: &str) -> bool {
    if el.value().name() == "p" {
        paragraph_has_text(el, attr)
    } else {
        localized_present(el, attr)
    }
}

fn text_card_error() -> SourceError {
    SourceError::Other(TEXT_CARD_ERROR.to_owned())
}

fn image_page(index: usize, url: String) -> Page {
    Page {
        index: i32::try_from(index).unwrap_or(i32::MAX),
        url: String::new(),
        image_url: Some(url),
        music_key: None,
    }
}

pub(crate) fn parse_pages(
    body: &str,
    base: &Url,
    site_lang: &str,
    attr: &str,
) -> Result<Vec<Page>, SourceError> {
    let doc = Html::parse_document(body);
    let root = doc.root_element();
    let scoped = format!("main.comic[data-lang-page=\"{site_lang}\"]");
    let container = match select_first(root, &scoped)? {
        Some(el) => el,
        None => select_first(root, "main.comic")?.ok_or_else(|| missing("main.comic"))?,
    };
    let mut pages = Vec::new();
    for child in container.children().filter_map(ElementRef::wrap) {
        let tag = child.value().name();
        if tag == "figure" && has_class(child, "panel") {
            if let Some(img) = select_first(child, "img")? {
                let url = abs_url(base, img, "src");
                if !url.is_empty() {
                    pages.push(image_page(pages.len(), url));
                }
            }
        } else if tag == "section" && has_class(child, "opening") {
            for el in select_all(child, ".opening-brand, .opening-title, .opening-time, p")? {
                if block_has_text(el, attr) {
                    return Err(text_card_error());
                }
            }
        } else if tag == "p" && has_class(child, "text") && block_has_text(child, attr) {
            return Err(text_card_error());
        }
    }
    Ok(pages)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "https://cloudinsect.com";

    #[test]
    fn cover_comes_from_the_banner_style() {
        let style = "--chapter-bg: url('assets/chapter-banners/chapter-0-prologue.jpg');";
        assert_eq!(
            cover_url(style, BASE).as_deref(),
            Some("https://cloudinsect.com/assets/chapter-banners/chapter-0-prologue.jpg")
        );
        assert_eq!(cover_url("--chapter-bg: none;", BASE), None);
    }

    #[test]
    fn image_only_chapters_list_their_panels() {
        let base =
            Url::parse("https://cloudinsect.com/chapter-5-wuzhui-2.html").expect("static url");
        let body = r#"<main class="comic"><figure class="panel"><img src="images/1.jpg"></figure><figure class="panel"><video></video></figure></main>"#;
        let pages = parse_pages(body, &base, "en", "data-en").expect("image-only chapter");
        assert_eq!(pages.len(), 1);
        assert_eq!(
            pages.first().unwrap().image_url.as_deref(),
            Some("https://cloudinsect.com/images/1.jpg")
        );
    }

    #[test]
    fn text_bearing_chapters_error_like_the_recording() {
        let base = Url::parse(BASE).expect("static url");
        let body = r#"<main class="comic"><p class="text left" data-en="Hello">x</p></main>"#;
        assert!(parse_pages(body, &base, "en", "data-en").is_err());
    }
}
