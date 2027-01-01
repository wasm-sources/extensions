use std::sync::LazyLock;

use chrono::TimeZone as _;
use chrono_tz::Europe::Istanbul;
use ext_common::api::{
    ChapterStats, ExtraInfo, MangaRating, MangaStats, Page, SChapter, SManga, SourceError,
};
use ext_common::metadata::rating_from_scale;
use regex::Regex;
use scraper::Html;
use serde_json::Map;
use url::Url;

use crate::html::{abs_url, jsoup_text, parse_selector, strip_domain};
use crate::markdown::MarkdownDescription;

static COUNT_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    #[expect(clippy::expect_used, reason = "static regex is valid")]
    Regex::new(r"(?i)(\d[\d.,]*)\s*(?:([KMB])\b)?").expect("count regex")
});

fn parse_count(raw: &str) -> Option<i64> {
    let caps = COUNT_REGEX.captures(raw)?;
    let number = caps.get(1)?.as_str();
    let suffix = caps.get(2).map(|m| m.as_str().to_ascii_uppercase());
    let multiplier = match suffix.as_deref() {
        Some("K") => 1_000.0,
        Some("M") => 1_000_000.0,
        Some("B") => 1_000_000_000.0,
        _ => {
            let digits: String = number.chars().filter(char::is_ascii_digit).collect();
            return digits.parse::<i64>().ok();
        }
    };
    let val = number.replace(',', ".").parse::<f64>().ok()?;
    let scaled = (val * multiplier).round();
    if !scaled.is_finite() {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "scaled count fits in i64"
    )]
    Some(scaled as i64)
}

fn stat_count(document: &Html, icon: &str) -> Result<Option<i64>, SourceError> {
    let selector = parse_selector(".stat-value-minimal")?;
    let icon_selector = parse_selector(&format!("i.{icon}"))?;
    Ok(document
        .select(&selector)
        .find(|el| el.select(&icon_selector).next().is_some())
        .and_then(|el| parse_count(&jsoup_text(el))))
}

fn parse_rating(document: &Html) -> Result<Option<MangaRating>, SourceError> {
    let card_sel = parse_selector(".stat-card-minimal")?;
    let star_sel = parse_selector("i.fa-star")?;
    let label_selector = parse_selector(".stat-label-minimal")?;
    let value_selector = parse_selector(".stat-value-minimal")?;
    let Some(card) = document
        .select(&card_sel)
        .rfind(|el| el.select(&star_sel).next().is_some())
    else {
        return Ok(None);
    };
    let Some(label_el) = card.select(&label_selector).next() else {
        return Ok(None);
    };
    let Some(votes_i64) = parse_count(&jsoup_text(label_el)).filter(|v| *v > 0) else {
        return Ok(None);
    };
    let Some(value_el) = card.select(&value_selector).next() else {
        return Ok(None);
    };
    let Ok(score) = jsoup_text(value_el).replace(',', ".").parse::<f64>() else {
        return Ok(None);
    };
    Ok(rating_from_scale(score, 5.0, i32::try_from(votes_i64).ok()))
}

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
    let genre_sel = parse_selector(".manga-genres-minimal a")?;
    let description_selector = parse_selector(".manga-description-minimal")?;
    let source = parse_selector(".manga-source-box .source-name")?;
    let genre_list: Vec<String> = document.select(&genre_sel).map(jsoup_text).collect();
    let genre_joined = genre_list.join(", ");
    let is_webtoon = url.starts_with("/webtoon/");
    let hearts = stat_count(document, "fa-heart")?;
    let mut extra_info = Vec::new();
    if let Some(src_name) = document
        .select(&source)
        .next()
        .map(jsoup_text)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
    {
        extra_info.push(ExtraInfo {
            label: "Kaynak".to_owned(),
            value: src_name,
        });
    }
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
            .build(),
        genre: (!genre_joined.is_empty()).then_some(genre_joined),
        genres: genre_list,
        rating: parse_rating(document)?,
        extra_info,
        stats: MangaStats {
            views: stat_count(document, "fa-eye")?,
            likes: if is_webtoon { None } else { hearts },
            followers: if is_webtoon {
                hearts
            } else {
                stat_count(document, "fa-star")?
            },
        },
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
    let span_sel = parse_selector(".chapter-meta-minimal span")?;
    let cal_sel = parse_selector(".fa-calendar")?;
    let eye_sel = parse_selector(".fa-eye")?;
    let mut chapters = Vec::new();
    for element in document.select(&item) {
        let date_upload = element
            .select(&span_sel)
            .find(|s| s.select(&cal_sel).next().is_some())
            .map(jsoup_text)
            .as_deref()
            .map_or(0, parse_date);
        let views = element
            .select(&span_sel)
            .find(|s| s.select(&eye_sel).next().is_some())
            .and_then(|s| parse_count(&jsoup_text(s)));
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
            date_upload,
            stats: ChapterStats { views, likes: None },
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
        6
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
        assert_eq!(parse_status(Some("Ara Verildi")), 6);
        assert_eq!(parse_status(Some("Hiatus")), 6);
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
