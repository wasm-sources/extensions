use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{MangaUpdate, Page, SChapter, SManga, SourceError};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use url::{Position, Url};

use crate::{markdown, other};

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct Latest {
    pub books: Vec<Book>,
    pub total: i32,
}

#[derive(Deserialize)]
pub(crate) struct Book {
    #[serde(rename = "book_name")]
    title: String,
    id: i32,
    cover_url: String,
}

impl Book {
    pub(crate) fn manga(self, host: &str) -> SManga {
        SManga {
            title: Some(self.title),
            url: format!("/book/{}", self.id),
            thumbnail_url: Some(format!("{host}{}", self.cover_url)),
            ..SManga::default()
        }
    }
}

pub(crate) fn select(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|error| other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_ascii_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn missing() -> SourceError {
    other("java.lang.NullPointerException: null")
}

pub(crate) fn document_base(doc: &Html, url: &str) -> Result<Url, SourceError> {
    let base = Url::parse(url).map_err(other)?;
    Ok(doc
        .select(&select("base[href]")?)
        .find_map(|element| element.attr("href").and_then(|href| base.join(href).ok()))
        .unwrap_or(base))
}

fn absolute(base: &Url, el: ElementRef<'_>, attr: &str) -> Option<Url> {
    el.attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| base.join(value).ok())
}

fn path(base: &Url, el: ElementRef<'_>) -> String {
    absolute(base, el, "href").map_or_default(|url| url[Position::BeforePath..].to_owned())
}

fn image(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    absolute(base, el, attr).map_or_default(Into::into)
}

pub(crate) fn popular(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let img = select("img")?;
    doc.select(&select("#rankList_2 > a")?)
        .map(|element| {
            let title = element
                .attr("title")
                .filter(|title| !title.is_empty())
                .ok_or_else(missing)?;
            Ok(SManga {
                title: Some(title.to_owned()),
                url: path(base, element),
                thumbnail_url: element
                    .select(&img)
                    .next()
                    .map(|img| image(base, img, "data-original")),
                ..SManga::default()
            })
        })
        .collect()
}

pub(crate) fn search(
    doc: &Html,
    base: &Url,
    book_list: bool,
) -> Result<(Vec<SManga>, bool), SourceError> {
    let (entries, titles, attr) = if book_list {
        ("ul.manga-list-2 > li", "p.manga-list-2-title", "src")
    } else {
        (
            "ul.book-list > li",
            "p.book-list-info-title",
            "data-original",
        )
    };
    let titles = select(titles)?;
    let links = select("a")?;
    let images = select("img")?;
    let mangas = doc
        .select(&select(entries)?)
        .map(|item| {
            Ok(SManga {
                title: Some(text(item.select(&titles).next().ok_or_else(missing)?)),
                url: path(base, item.select(&links).next().ok_or_else(missing)?),
                thumbnail_url: item
                    .select(&images)
                    .next()
                    .map(|img| image(base, img, attr)),
                ..SManga::default()
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let next = doc
        .select(&select("ul.pagination2 > li")?)
        .next_back()
        .is_some_and(|item| text(item) == "下一页");
    Ok((mangas, next))
}

pub(crate) fn update(doc: &Html, base: &Url, manga: SManga) -> Result<MangaUpdate, SourceError> {
    let title = doc
        .select(&select(".detail-main-info-title")?)
        .next()
        .ok_or_else(missing)?;
    let thumbnail_url = doc
        .select(&select("div.detail-main-cover > img")?)
        .next()
        .map(|img| image(base, img, "data-original"));
    let author = doc
        .select(&select(
            "p.detail-main-info-author > span.detail-main-info-value > a",
        )?)
        .map(text)
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let author = (!author.is_empty()).then_some(author);
    let status_value = select("span.detail-main-info-value")?;
    let status = doc
        .select(&select("p.detail-main-info-author")?)
        .filter(|row| text(*row).contains("更新状态"))
        .flat_map(|row| row.select(&status_value))
        .map(text)
        .collect::<Vec<_>>()
        .join(" ");
    let status = match status.as_str() {
        "连载中" => 1,
        "已完结" => 2,
        _ => 0,
    };
    let genre = doc
        .select(&select("div.detail-main-info-class > a.info-tag")?)
        .map(text)
        .collect::<Vec<_>>()
        .join(", ");
    let description = doc
        .select(&select("#detail > p.detail-desc")?)
        .next()
        .map(|description| markdown::to_markdown(description, Some(base), false))
        .filter(|description| !description.is_empty());
    let mut chapters: Vec<_> = doc
        .select(&select("ul#detail-list-select > li > a")?)
        .map(|chapter| SChapter {
            name: text(chapter),
            url: path(base, chapter),
            ..SChapter::default()
        })
        .collect();
    chapters.reverse();
    if let Some(newest) = chapters.first_mut() {
        newest.date_upload = doc
            .select(&select(".detail-list-title-3")?)
            .next()
            .and_then(|element| chapter_date(text(element).split("更新").next()?))
            .unwrap_or_default();
    }
    Ok(MangaUpdate {
        manga: SManga {
            url: manga.url,
            title: Some(text(title)),
            thumbnail_url,
            author,
            artist: None,
            status,
            genre: Some(genre),
            description,
            initialized: true,
            ..SManga::default()
        },
        chapters,
        related: None,
    })
}

pub(crate) fn pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    doc.select(&select("#cp_img > div.img-content > img[data-r-src]")?)
        .enumerate()
        .map(|(index, img)| {
            Ok(Page {
                index: i32::try_from(index).map_err(other)?,
                url: String::new(),
                image_url: Some(image(base, img, "data-r-src")),
                music_key: None,
            })
        })
        .collect()
}

fn chapter_date(value: &str) -> Option<i64> {
    let mut parts = value.split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u32 = parts.next()?.parse().ok()?;
    let day: u32 = parts.next()?.parse().ok()?;
    if year < 1 || !(1..=31).contains(&day) || parts.next().is_some() {
        return None;
    }
    let date = (1..=day)
        .rev()
        .find_map(|day| NaiveDate::from_ymd_opt(year, month, day))?;
    let zone = FixedOffset::east_opt(7 * 3600)?;
    Some(
        zone.from_local_datetime(&date.and_hms_opt(0, 0, 0)?)
            .single()?
            .timestamp_millis(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_uses_local_midnight_and_java_smart_resolution() {
        assert_eq!(chapter_date("1970-1-1"), Some(-25_200_000));
        assert_eq!(chapter_date("2023-2-31"), chapter_date("2023-2-28"));
        assert_eq!(chapter_date("2023-2-32"), None);
    }
}
