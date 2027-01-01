use chrono::Months;
use ext_common::api::{MangasPage, SChapter, SManga, SourceError};
use scraper::{Element, Html};

use crate::BASE_URL;
use crate::html::{
    abs_url, attr_or_null, elements_text, jsoup_text, parse_selector, strip_domain, url_encode,
};

fn missing(what: &str) -> SourceError {
    SourceError::Other(format!("missing {what}"))
}

pub(crate) fn decrypt_url(id: &str) -> String {
    format!("{BASE_URL}/decrypt?id={}", url_encode(id))
}

pub(crate) fn parse_mangas(doc: &Html, base: &str) -> Result<MangasPage, SourceError> {
    let card_sel = parse_selector("article.series-card")?;
    let link_sel = parse_selector("a.series-card__link")?;
    let title_sel = parse_selector(".series-card__title")?;
    let image_sel = parse_selector("img.series-card__image")?;
    let last_sel = parse_selector("ul.pagination a.lastpage")?;

    let mut mangas = Vec::new();
    for card in doc.select(&card_sel) {
        let link = card
            .select(&link_sel)
            .next()
            .ok_or_else(|| missing("series card link"))?;
        let title = card
            .select(&title_sel)
            .next()
            .ok_or_else(|| missing("series card title"))?;
        let mut manga = SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(title)),
            ..SManga::default()
        };
        if let Some(id) = card
            .select(&image_sel)
            .next()
            .and_then(|image| attr_or_null(image, "data-cover-id"))
        {
            manga.thumbnail_url = Some(decrypt_url(&id));
        }
        mangas.push(manga);
    }

    let has_next_page = doc.select(&last_sel).next().is_some_and(|last| {
        !last
            .attr("href")
            .unwrap_or_default()
            .starts_with("javascript")
    });

    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn parse_details(doc: &Html, response_url: &str) -> Result<SManga, SourceError> {
    let title_sel = parse_selector("h1.manga-detail__title")?;
    let title = doc
        .select(&title_sel)
        .next()
        .ok_or_else(|| missing("manga title"))?;

    let mut manga = SManga {
        url: strip_domain(response_url),
        title: Some(jsoup_text(title)),
        ..SManga::default()
    };

    let description_sel = parse_selector("div.details-dectiontion p")?;
    manga.description = Some(elements_text(doc.select(&description_sel)));

    if let Some(id) = cover_script_id(doc)? {
        manga.thumbnail_url = Some(decrypt_url(&id));
    }

    manga.author = author(doc)?;
    manga.status = status(doc)?;

    let genre_sel = parse_selector("div.manga-detail__genres a")?;
    let genres: Vec<String> = doc.select(&genre_sel).map(jsoup_text).collect();
    if !genres.is_empty() {
        manga.genre = Some(genres.join(", "));
    }

    Ok(manga)
}

fn cover_script_id(doc: &Html) -> Result<Option<String>, SourceError> {
    let sel = parse_selector("div#mangaKapakRes script")?;
    let Some(script) = doc.select(&sel).next() else {
        return Ok(None);
    };
    let data: String = script.text().collect();
    let id = between(&data, "\"id\": '", "'");
    if id.is_empty() {
        Ok(None)
    } else {
        Ok(Some(id))
    }
}

fn between(raw: &str, start: &str, end: &str) -> String {
    let after = raw.split_once(start).map_or(raw, |(_, rest)| rest);
    after
        .split_once(end)
        .map_or(after, |(head, _)| head)
        .to_owned()
}

fn author(doc: &Html) -> Result<Option<String>, SourceError> {
    let dt_sel = parse_selector("dl.manga-detail__facts dt")?;
    for term in doc.select(&dt_sel) {
        if !jsoup_text(term).to_lowercase().contains("yazar") {
            continue;
        }
        if let Some(value) = term.next_sibling_element()
            && value.value().name() == "dd"
        {
            return Ok(Some(jsoup_text(value)));
        }
    }
    Ok(None)
}

fn status(doc: &Html) -> Result<i32, SourceError> {
    let badge_sel = parse_selector("div.manga-detail__badges span")?;
    let badges = elements_text(doc.select(&badge_sel)).to_lowercase();
    Ok(if badges.contains("devam ediyor") {
        1
    } else if badges.contains("tamamlandı") {
        2
    } else {
        0
    })
}

pub(crate) fn parse_chapters(
    doc: &Html,
    base: &str,
    manga_title: &str,
    now: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let row_sel = parse_selector("div.plylist-single")?;
    let link_sel = parse_selector(".plylist-single-content > a")?;
    let span_sel = parse_selector("span")?;
    let date_sel = parse_selector(".manga-detail__chapter-date")?;

    let mut chapters = Vec::new();
    for row in doc.select(&row_sel) {
        let Some(link) = row.select(&link_sel).next() else {
            continue;
        };
        let text = jsoup_text(link);
        let chapter_name = text
            .strip_prefix(manga_title)
            .unwrap_or(&text)
            .trim()
            .to_owned();
        let is_vip = row
            .select(&span_sel)
            .any(|span| jsoup_text(span).to_lowercase().contains("vip"));
        let name = if is_vip {
            format!("[VIP] {chapter_name}")
        } else {
            chapter_name
        };
        let date_upload = row
            .select(&date_sel)
            .next()
            .map_or(0, |date| parse_date(&jsoup_text(date), now));
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name,
            chapter_number: -1.0,
            date_upload,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn script_selector() -> Result<scraper::Selector, SourceError> {
    parse_selector("div.reading-content script, div.reading-content-manga script")
}

fn image_selector() -> Result<scraper::Selector, SourceError> {
    parse_selector(
        "div.reading-content img#mangaOkuResim, div.reading-content-manga img#mangaOkuResim",
    )
}

pub(crate) fn parse_pages(doc: &Html, base: &str) -> Result<Vec<String>, SourceError> {
    let mut urls = Vec::new();
    for script in doc.select(&script_selector()?) {
        let data: String = script.text().collect();
        if !data.to_lowercase().contains("sifrecoz") {
            continue;
        }
        let id = between(&data, "\"id\": '", "'");
        if !id.is_empty() {
            urls.push(decrypt_url(&id));
        }
    }
    for image in doc.select(&image_selector()?) {
        let src = abs_url(base, image, "src");
        if !src.to_lowercase().contains("/content/img/") {
            urls.push(src);
        }
    }
    Ok(urls)
}

pub(crate) fn parse_date(text: &str, now: i64) -> i64 {
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    let num = i64::from(digits.parse::<u32>().unwrap_or(1));
    let lower = text.to_lowercase();
    if lower.contains("dakika") {
        now - num * 60_000
    } else if lower.contains("saat") {
        now - num * 3_600_000
    } else if lower.contains("gün") {
        now - num * 86_400_000
    } else if lower.contains("hafta") {
        now - num * 7 * 86_400_000
    } else if lower.contains("ay") {
        months_before(now, num)
    } else if lower.contains("yıl") {
        months_before(now, num.saturating_mul(12))
    } else {
        now
    }
}

fn months_before(now_ms: i64, months: i64) -> i64 {
    let Some(moment) = chrono::DateTime::from_timestamp_millis(now_ms) else {
        return now_ms;
    };
    let Ok(months) = u32::try_from(months) else {
        return now_ms;
    };
    moment
        .naive_utc()
        .checked_sub_months(Months::new(months))
        .map_or(now_ms, |shifted| shifted.and_utc().timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> i64 {
        chrono::NaiveDate::parse_from_str(text, "%Y-%m-%dT%H:%M:%S")
            .unwrap()
            .and_hms_opt(12, 0, 0)
            .unwrap()
            .and_utc()
            .timestamp_millis()
    }

    #[test]
    fn relative_dates_subtract_the_unit() {
        let now = at("2026-12-07T00:00:00");
        assert_eq!(parse_date("5 dakika önce", now), now - 5 * 60_000);
        assert_eq!(parse_date("3 saat önce", now), now - 3 * 3_600_000);
        assert_eq!(parse_date("2 gün önce", now), now - 2 * 86_400_000);
        assert_eq!(parse_date("1 hafta önce", now), now - 7 * 86_400_000);
    }

    #[test]
    fn relative_months_and_years_are_calendar_based() {
        let now = at("2026-12-07T00:00:00");
        assert_eq!(parse_date("4 ay önce", now), at("2026-08-07T00:00:00"));
        assert_eq!(parse_date("6 yıl önce", now), at("2020-12-07T00:00:00"));
    }

    #[test]
    fn unknown_text_keeps_the_current_time() {
        let now = at("2026-12-07T00:00:00");
        assert_eq!(parse_date("az önce", now), now);
        assert_eq!(parse_date("", now), now);
        assert_eq!(parse_date("bugün", now), now - 86_400_000);
    }

    #[test]
    fn month_subtraction_clamps_the_day() {
        let now = at("2026-03-31T00:00:00");
        assert_eq!(parse_date("1 ay önce", now), at("2026-02-28T00:00:00"));
    }

    #[test]
    fn between_keeps_the_text_when_a_delimiter_is_missing() {
        assert_eq!(between("abc", "\"id\": '", "'"), "abc");
        assert_eq!(between("x\"id\": 'v1'", "\"id\": '", "'"), "v1");
    }

    #[test]
    fn decrypt_urls_percent_encode_the_id() {
        assert_eq!(
            decrypt_url("a+/="),
            "https://mangabahcesi.com/decrypt?id=a%2B%2F%3D"
        );
    }
}
