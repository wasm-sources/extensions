use chrono::TimeZone as _;
use chrono_tz::Europe::Istanbul;
use ext_common::api::{Page, SChapter, SManga, SourceError};
use scraper::Html;
use serde_json::Map;
use url::Url;

use crate::html::{abs_url, jsoup_text, parse_selector, strip_domain};
use crate::markdown::MarkdownDescription;

pub(crate) fn parse_results(document: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let card = parse_selector("article.bw-card, article.result-card")?;
    let heading = parse_selector("h3 a")?;
    let image = parse_selector("img")?;
    let mut mangas = Vec::new();
    for element in document.select(&card) {
        let link = element
            .select(&heading)
            .next()
            .ok_or_else(|| SourceError::Other("missing card link".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(link)),
            thumbnail_url: element
                .select(&image)
                .next()
                .map(|img| abs_url(base, img, "src")),
            ..SManga::default()
        });
    }
    Ok(mangas)
}

pub(crate) fn has_next_page(document: &Html) -> Result<bool, SourceError> {
    let selector =
        parse_selector(".bw-pagination .fa-chevron-right, .pagination .fa-chevron-right")?;
    Ok(document.select(&selector).next().is_some())
}

pub(crate) fn parse_details(document: &Html, base: &Url, url: &str) -> Result<SManga, SourceError> {
    let title_selector = parse_selector("h1.manga-title-minimal")?;
    let status_text = meta_item(document, "fa-info-circle")?;
    let cover = parse_selector(".manga-cover-minimal img")?;
    let genre = parse_selector(".manga-genres-minimal a")?;
    let description_selector = parse_selector(".manga-description-minimal")?;
    let source = parse_selector(".manga-source-box .source-name")?;
    let genres = document
        .select(&genre)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    Ok(SManga {
        url: url.to_owned(),
        title: Some(jsoup_text(
            document
                .select(&title_selector)
                .next()
                .ok_or_else(|| SourceError::Other("missing title".to_owned()))?,
        )),
        artist: meta_item(document, "fa-palette")?,
        author: meta_item(document, "fa-pen")?,
        description: MarkdownDescription::default()
            .description(document.select(&description_selector).next())
            .field(
                "Kaynak",
                document
                    .select(&source)
                    .next()
                    .map(jsoup_text)
                    .as_deref()
                    .map(str::trim),
            )
            .build(),
        genre: (!genres.is_empty()).then_some(genres),
        status: parse_status(status_text.as_deref()),
        thumbnail_url: document
            .select(&cover)
            .next()
            .map(|img| abs_url(base, img, "src")),
        ..SManga::default()
    })
}

pub(crate) fn parse_chapters(document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let item = parse_selector("#chaptersList a.chapter-item-minimal")?;
    let heading = parse_selector("h4")?;
    let date = parse_selector(".chapter-meta-minimal span:has(.fa-calendar)")?;
    let mut chapters = Vec::new();
    for element in document.select(&item) {
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, element, "href")),
            name: jsoup_text(
                element
                    .select(&heading)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing chapter title".to_owned()))?,
            ),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: element
                .select(&date)
                .next()
                .map(jsoup_text)
                .as_deref()
                .map_or(0, parse_date),
            memo: Map::new(),
            ..Default::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

pub(crate) fn parse_pages(document: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let image = parse_selector(".pages-container .reader-page img")?;
    Ok(document
        .select(&image)
        .enumerate()
        .map(|(index, element)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_url(base, element, "src")),
            music_key: None,
        })
        .collect())
}

fn meta_item(document: &Html, icon: &str) -> Result<Option<String>, SourceError> {
    let selector = parse_selector(".manga-meta-item")?;
    let icon_selector = parse_selector(&format!("i.{icon}"))?;
    let text = document
        .select(&selector)
        .find(|element| element.select(&icon_selector).next().is_some())
        .map(jsoup_text)
        .filter(|text| !text.is_empty());
    Ok(text)
}

fn parse_status(status: Option<&str>) -> i32 {
    let Some(status) = status else {
        return 0;
    };
    let text = status.to_lowercase();
    if text.contains("ongoing") || text.contains("devam") {
        1
    } else if text.contains("completed") || text.contains("tamamlan") {
        2
    } else if text.contains("hiatus") || text.starts_with("ara") {
        3
    } else {
        0
    }
}

pub(crate) fn parse_date(value: &str) -> i64 {
    let parts: Vec<&str> = value.split('.').collect();
    let [first, second, third] = parts.as_slice() else {
        return 0;
    };
    let (Ok(day), Ok(month), Ok(year)) = (
        first.parse::<u32>(),
        second.parse::<u32>(),
        third.parse::<i32>(),
    ) else {
        return 0;
    };
    chrono::NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|date| Istanbul.from_local_datetime(&date).single())
        .map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_the_start_of_the_day_in_istanbul() {
        let expected = Istanbul
            .with_ymd_and_hms(2026, 12, 6, 0, 0, 0)
            .single()
            .expect("date")
            .timestamp_millis();
        assert_eq!(parse_date("06.12.2026"), expected);
        assert_eq!(parse_date("6.12.2026"), expected);
        assert_eq!(parse_date("nope"), 0);
    }

    #[test]
    fn statuses_match_both_site_languages() {
        assert_eq!(parse_status(Some("Ongoing")), 1);
        assert_eq!(parse_status(Some("Devam Ediyor")), 1);
        assert_eq!(parse_status(Some("Completed")), 2);
        assert_eq!(parse_status(Some("Tamamlandı")), 2);
        assert_eq!(parse_status(Some("Ara Verildi")), 3);
        assert_eq!(parse_status(Some("Hiatus")), 3);
        assert_eq!(parse_status(None), 0);
    }

    #[test]
    fn results_read_the_card() {
        let html = r#"<article class="bw-card"><div class="cover"><img src="/uploads/c.jpg"></div>
            <h3><a href="https://mangamac.com/manga/one-piece">One Piece</a></h3></article>"#;
        let base = Url::parse("https://mangamac.com/mangalar?sort=popular&page=1").expect("url");
        let document = Html::parse_document(html);
        let mangas = parse_results(&document, &base).expect("results");
        let manga = mangas.first().expect("manga");
        assert_eq!(manga.url, "/manga/one-piece");
        assert_eq!(manga.title.as_deref(), Some("One Piece"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://mangamac.com/uploads/c.jpg")
        );
    }
}
