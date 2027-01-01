use ext_common::api::{Page, SChapter, SourceError};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use url::Url;

use crate::date::parse_date;

const ARCHIVE_OPTION_PREFIXES: &[&str] = &["comic", "egsnp", "sketchbook"];

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn matches_section(value: &str) -> bool {
    ARCHIVE_OPTION_PREFIXES
        .iter()
        .any(|prefix| value.starts_with(prefix))
}

pub(crate) fn parse_chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let option_sel = parse_selector("select[name=comic] option")?;
    let mut chapters = Vec::new();
    for option in doc.select(&option_sel) {
        let Some(value) = option.attr("value") else {
            continue;
        };
        if !matches_section(value) {
            continue;
        }
        let text = jsoup_text(option);
        let (date, name) = match text.split_once(" - ") {
            Some((date, name)) => (date, name),
            None => ("", text.as_str()),
        };
        chapters.push(SChapter {
            url: format!("/{value}"),
            name: name.to_owned(),
            chapter_number: chapter_number(option),
            date_upload: parse_date(date),
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

fn chapter_number(option: ElementRef<'_>) -> f32 {
    option
        .prev_siblings()
        .filter(|node| {
            node.value()
                .as_element()
                .is_some_and(|element| element.name() == "option")
        })
        .count()
        .to_string()
        .parse()
        .unwrap_or(0.0)
}

pub(crate) fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let img_sel = parse_selector("#cc-comic")?;
    Ok(doc
        .select(&img_sel)
        .enumerate()
        .map(|(index, img)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_url(base, img, "src")),
            music_key: None,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://www.egscomics.com/comic/archive").unwrap()
    }

    #[test]
    fn only_real_comic_options_become_chapters() {
        let html = r#"
            <select name="comic">
              <option value="">Select a comic...</option>
              <option value="comic/2002-01-21">January 21, 2002 - 2002-01-21</option>
              <option value="comic/2002-01-22">January 22, 2002 - 2002-01-22</option>
              <option value="egsnp/one">March 1, 2020 - egsnp-one</option>
              <option value="sketchbook/two">April 2, 2020 - sketchbook-two</option>
              <option value="about">About</option>
            </select>
        "#;
        let doc = Html::parse_document(html);
        let chapters = parse_chapters(&doc).unwrap();
        let urls: Vec<&str> = chapters.iter().map(|c| c.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "/sketchbook/two",
                "/egsnp/one",
                "/comic/2002-01-22",
                "/comic/2002-01-21"
            ]
        );
        assert_eq!(chapters.get(3).unwrap().name, "2002-01-21");
        assert_ne!(chapters.get(3).unwrap().date_upload, 0);
        assert_eq!(chapters.get(2).unwrap().chapter_number, 2.0);
    }

    #[test]
    fn options_without_a_date_keep_their_whole_text() {
        let html = r#"<select name="comic"><option value="comic/x">untitled</option></select>"#;
        let doc = Html::parse_document(html);
        let chapters = parse_chapters(&doc).unwrap();
        assert_eq!(chapters.first().unwrap().name, "untitled");
        assert_eq!(chapters.first().unwrap().date_upload, 0);
    }

    #[test]
    fn the_comic_image_is_resolved_against_the_page() {
        let html = r#"<img id="cc-comic" src="/comics/1.png">"#;
        let doc = Html::parse_document(html);
        let pages = parse_pages(&doc, &base()).unwrap();
        assert_eq!(pages.len(), 1);
        assert_eq!(
            pages.first().unwrap().image_url.as_deref(),
            Some("https://www.egscomics.com/comics/1.png")
        );
    }
}
