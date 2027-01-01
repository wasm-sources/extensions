use ext_common::api::{Page, SChapter, SManga, SourceError};
use percent_encoding::percent_decode_str;
use scraper::{ElementRef, Html, Selector};
use serde_json::{Map, Value};
use url::{Position, Url};

pub(crate) const BASE_URL: &str = "https://kirapo.jp";

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn document_base(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let url = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid URL: {error}")))?;
    let base = doc
        .select(&selector("base[href]")?)
        .filter_map(|element| element.attr("href"))
        .find_map(|href| url.join(href).ok());
    Ok(base.unwrap_or(url))
}

pub(crate) fn text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn text_or_null(element: ElementRef<'_>) -> Option<String> {
    let value = text(element);
    (!value.is_empty()).then_some(value)
}

fn absolute(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    let Some(value) = element
        .attr(attribute)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return String::new();
    };
    if Url::parse(value).is_ok() {
        return value.to_owned();
    }
    base.join(value)
        .map_or_else(|_| value.to_owned(), Into::into)
}

fn without_domain(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    let raw = element.attr(attribute).unwrap_or_default();
    let absolute = absolute(base, element, attribute);
    let parsed = Url::parse(&absolute).map_or_else(
        |_| raw.to_owned(),
        |url| url[Position::BeforePath..].to_owned(),
    );
    percent_decode_str(&parsed).decode_utf8_lossy().into_owned()
}

pub(crate) fn parse_cards(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let cards = selector("#titles-container a, .content-container .grid-group .w-auto a")?;
    let images = selector("img")?;
    doc.select(&cards)
        .map(|card| {
            let image = card
                .select(&images)
                .next()
                .ok_or_else(|| SourceError::Other("card has no image".to_owned()))?;
            Ok(SManga {
                url: without_domain(base, card, "href"),
                title: Some(image.attr("alt").unwrap_or_default().to_owned()),
                thumbnail_url: Some(absolute(base, image, "src")),
                ..SManga::default()
            })
        })
        .collect()
}

pub(crate) fn read_at(doc: &Html) -> Result<Option<String>, SourceError> {
    Ok(doc
        .select(&selector("#more_titles_button")?)
        .next()
        .and_then(|button| button.attr("data-read-at").map(str::to_owned)))
}

pub(crate) fn parse_details(doc: &Html) -> Result<(SManga, Vec<SChapter>), SourceError> {
    let title = doc
        .select(&selector("main h2")?)
        .next()
        .map(text)
        .ok_or_else(|| SourceError::Other("title is missing".to_owned()))?;
    let author = join_texts(doc, "a[href*=\"/authors/\"]")?;
    let description = doc
        .select(&selector("#plot + div")?)
        .next()
        .and_then(text_or_null);
    let genre = join_texts(doc, "div.pt-5 a.button-gray")?;
    let details = SManga {
        title: Some(title),
        author: Some(author),
        description,
        genre: Some(genre),
        ..SManga::default()
    };

    let mut chapters = Vec::new();
    for item in doc.select(&selector(".episodes-container .episode-item")?) {
        if text(item).contains("未公開話") {
            continue;
        }
        if let Some(link) = item.select(&selector("a")?).next()
            && let Some((url, memo)) = chapter_identity(link)
        {
            let name = item
                .select(&selector(".episode-item-left")?)
                .next()
                .map(text)
                .ok_or_else(|| SourceError::Other("chapter name is missing".to_owned()))?;
            chapters.push(SChapter {
                url,
                name,
                memo,
                ..SChapter::default()
            });
        }
    }

    if chapters.is_empty()
        && let Some(link) = doc.select(&selector(".header-side a.episode-read")?).next()
        && let Some((url, memo)) = chapter_identity(link)
    {
        let name = doc
            .select(&selector(".latest-episode-title")?)
            .next()
            .map(text)
            .ok_or_else(|| SourceError::Other("latest episode title is missing".to_owned()))?;
        let date = doc
            .select(&selector(".last-update")?)
            .next()
            .map(text)
            .map(|value| value.split("更新").next().unwrap_or_default().to_owned())
            .map_or(0, |value| parse_tokyo_date(&value));
        chapters.push(SChapter {
            url,
            name,
            date_upload: date,
            memo,
            ..SChapter::default()
        });
    }

    Ok((details, chapters))
}

fn chapter_identity(link: ElementRef<'_>) -> Option<(String, Map<String, Value>)> {
    let url = Url::parse(link.attr("href")?).ok()?;
    let segments: Vec<String> = url.path_segments().map_or_else(Vec::new, |segments| {
        segments
            .map(|segment| percent_decode_str(segment).decode_utf8_lossy().into_owned())
            .collect()
    });
    let chapter_id = segments.get(3)?.clone();
    let label = segments.get(1)?.clone();
    let slug = segments.get(2)?.clone();
    let mut memo = Map::new();
    memo.insert("label".to_owned(), Value::from(label));
    memo.insert("slug".to_owned(), Value::from(slug));
    Some((chapter_id, memo))
}

fn join_texts(doc: &Html, css: &str) -> Result<String, SourceError> {
    Ok(doc
        .select(&selector(css)?)
        .map(text)
        .collect::<Vec<_>>()
        .join(", "))
}

fn parse_tokyo_date(raw: &str) -> i64 {
    let Some(rest) = raw.strip_suffix('日') else {
        return 0;
    };
    let Some((year, rest)) = rest.split_once('年') else {
        return 0;
    };
    let Some((month, day)) = rest.split_once('月') else {
        return 0;
    };
    let (Ok(year), Ok(month), Ok(day)) = (
        year.parse::<i32>(),
        month.parse::<u32>(),
        day.parse::<u32>(),
    ) else {
        return 0;
    };
    chrono::NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|date| {
            use chrono::TimeZone;
            chrono_tz::Asia::Tokyo.from_local_datetime(&date).earliest()
        })
        .map_or(0, |date| date.timestamp_millis())
}

pub(crate) fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let content = doc
        .select(&selector("#content")?)
        .next()
        .ok_or_else(|| SourceError::Other("#content is missing".to_owned()))?;
    if content.attr("data-ptbinb").is_some() {
        return Err(SourceError::Unsupported);
    }
    Ok(content
        .select(&selector("[data-ptimg]")?)
        .enumerate()
        .map(|(index, image)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(absolute(base, image, "data-ptimg")),
            music_key: None,
        })
        .collect())
}

pub(crate) fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
    let label = chapter
        .memo
        .get("label")
        .and_then(Value::as_str)
        .ok_or_else(|| SourceError::Other("chapter memo has no label".to_owned()))?;
    let slug = chapter
        .memo
        .get("slug")
        .and_then(Value::as_str)
        .ok_or_else(|| SourceError::Other("chapter memo has no slug".to_owned()))?;
    Ok(format!(
        "{BASE_URL}/pt/{label}/{slug}/{}/viewer",
        chapter.url
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokyo_dates_are_midnight_local_time() {
        assert_eq!(parse_tokyo_date("2026年12月4日"), 1_796_310_000_000);
        assert_eq!(parse_tokyo_date(""), 0);
        assert_eq!(parse_tokyo_date("not a date"), 0);
    }

    #[test]
    fn chapter_links_become_ids_and_memo_entries() {
        let doc = Html::parse_fragment(
            r#"<div class="episode-item">
                 <div class="episode-item-left">第16話</div>
                 <a href="https://kirapo.jp/pt/etoile/kawaiiwatashi/2023463/viewer">読む</a>
               </div>"#,
        );
        let item = doc
            .select(&Selector::parse("div.episode-item").unwrap())
            .next()
            .unwrap();
        let link = item.select(&Selector::parse("a").unwrap()).next().unwrap();
        let (url, memo) = chapter_identity(link).unwrap();
        assert_eq!(url, "2023463");
        assert_eq!(memo.get("label").and_then(Value::as_str), Some("etoile"));
        assert_eq!(
            memo.get("slug").and_then(Value::as_str),
            Some("kawaiiwatashi")
        );
    }

    #[test]
    fn cards_need_an_image_and_decode_the_path() {
        let doc = Html::parse_fragment(
            r#"<div id="titles-container">
                 <div class="w-auto"><a href="https://kirapo.jp/etoile/titles/kawaiiwatashi">
                   <img src="https://kirapo.jp/thumb.avif" alt="Title">
                 </a></div>
               </div>"#,
        );
        let base = Url::parse("https://kirapo.jp/titles").unwrap();
        let cards = parse_cards(&doc, &base).unwrap();
        assert_eq!(cards.len(), 1);
        assert_eq!(cards.first().unwrap().url, "/etoile/titles/kawaiiwatashi");
        assert_eq!(cards.first().unwrap().title.as_deref(), Some("Title"));
    }

    #[test]
    fn readers_with_ptimg_lists_use_their_attribute_urls() {
        let doc = Html::parse_fragment(
            r#"<div id="content">
                 <div data-ptimg="data/0001.ptimg.json"></div>
                 <div data-ptimg="data/0002.ptimg.json"></div>
               </div>"#,
        );
        let base = Url::parse("https://kirapo.jp/pt/etoile/kawaiiwatashi/2023463/viewer").unwrap();
        let pages = parse_pages(&doc, &base).unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages.first().unwrap().image_url.as_deref(),
            Some("https://kirapo.jp/pt/etoile/kawaiiwatashi/2023463/data/0001.ptimg.json")
        );
    }
}
