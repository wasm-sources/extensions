use ext_common::api::{SChapter, SManga, SourceError, UpdateStrategy};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use url::Url;

use crate::date::parse_date;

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

fn select_first_text(doc: &Html, css: &str) -> Result<Option<String>, SourceError> {
    let selector = parse_selector(css)?;
    Ok(doc.select(&selector).next().map(jsoup_text))
}

fn meta_value(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let line_sel = parse_selector("div.extra-manga-info-left p")?;
    let span_sel = parse_selector("span")?;
    let lowered = label.to_lowercase();
    for line in doc.select(&line_sel) {
        let text = jsoup_text(line);
        if !text.to_lowercase().starts_with(&lowered) {
            continue;
        }
        return Ok(line.select(&span_sel).next().map(jsoup_text));
    }
    Ok(None)
}

pub(crate) fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let thumb_sel = parse_selector("img.manga-thumb")?;
    let thumbnail_url = doc
        .select(&thumb_sel)
        .next()
        .map(|img| abs_url(base, img, "src"));
    let genre_sel = parse_selector("span.genre-list-item")?;
    let genre: Vec<String> = doc.select(&genre_sel).map(jsoup_text).collect();
    let status = match meta_value(doc, "Status")?.map(|value| value.to_lowercase()) {
        Some(value) if value == "ongoing" => 1,
        Some(value) if value == "completed" => 2,
        Some(value) if value == "hiatus" => 6,
        _ => 0,
    };
    Ok(SManga {
        url: "/".to_owned(),
        title: Some("Horimiya".to_owned()),
        artist: meta_value(doc, "Artist(s)")?,
        author: meta_value(doc, "Author(s)")?,
        description: select_first_text(doc, "span.desc")?,
        genre: Some(genre.join(", ")),
        status,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = parse_selector("div#chapter-list a.chapter-list-item")?;
    let name_sel = parse_selector("span.chapter-name")?;
    let date_sel = parse_selector("span.chapter-date")?;
    let mut chapters = Vec::new();
    for link in doc.select(&link_sel) {
        let name = link
            .select(&name_sel)
            .next()
            .map_or_else(|| jsoup_text(link), jsoup_text);
        let date_upload = link
            .select(&date_sel)
            .next()
            .map_or(0, |el| parse_date(&jsoup_text(el)));
        chapters.push(SChapter {
            url: crate::strip_domain(&abs_url(base, link, "href")),
            name,
            chapter_number: -1.0,
            date_upload,
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://read-horimiya.online/").unwrap()
    }

    #[test]
    fn details_read_the_labelled_meta_rows() {
        let html = r#"
            <img class="manga-thumb" src="https://cdn.example/cover.jpg">
            <span class="genre-list-item">Romance</span>
            <span class="genre-list-item">Comedy</span>
            <span class="desc">  A long   story
                about two students. </span>
            <div class="extra-manga-info-left">
              <p>Status: <span>ongoing</span></p>
              <p>Author(s): <span>HERO</span></p>
              <p>Artist(s): <span>Daisuke</span></p>
            </div>
        "#;
        let doc = Html::parse_document(html);
        let manga = parse_details(&doc, &base()).unwrap();
        assert_eq!(manga.status, 1);
        assert_eq!(manga.author.as_deref(), Some("HERO"));
        assert_eq!(manga.artist.as_deref(), Some("Daisuke"));
        assert_eq!(manga.genre.as_deref(), Some("Romance, Comedy"));
        assert_eq!(
            manga.description.as_deref(),
            Some("A long story about two students.")
        );
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://cdn.example/cover.jpg")
        );
    }

    #[test]
    fn chapter_links_keep_their_path_and_date() {
        let html = r#"
            <div id="chapter-list">
              <a href="/comic/chapter-12/" class="d-block chapter-list-item">
                <span class="chapter-name">Chapter 12</span>
                <span class="chapter-date">March 5, 2020</span>
              </a>
              <a href="/comic/chapter-11/" class="d-block chapter-list-item">Chapter 11</a>
            </div>
        "#;
        let doc = Html::parse_document(html);
        let chapters = parse_chapters(&doc, &base()).unwrap();
        assert_eq!(chapters.first().unwrap().url, "/comic/chapter-12/");
        assert_ne!(chapters.first().unwrap().date_upload, 0);
        assert_eq!(chapters.get(1).unwrap().name, "Chapter 11");
        assert_eq!(chapters.get(1).unwrap().date_upload, 0);
    }
}
