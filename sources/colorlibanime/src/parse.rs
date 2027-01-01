use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError};
use percent_encoding::percent_decode_str;
use scraper::{ElementRef, Html, Selector};
use url::{Position, Url};

pub(crate) fn url(raw: &str) -> Result<Url, SourceError> {
    Url::parse(raw).map_err(|error| SourceError::Other(error.to_string()))
}

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|error| SourceError::Other(error.to_string()))
}

fn text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn selected_text(element: ElementRef<'_>, css: &str) -> Result<String, SourceError> {
    Ok(element
        .select(&selector(css)?)
        .map(text)
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(" "))
}

fn resolve(base: &Url, value: Option<&str>) -> Option<Url> {
    base.join(value.filter(|value| !value.is_empty())?).ok()
}

fn path(url: &Url) -> String {
    percent_decode_str(&url[Position::BeforePath..])
        .decode_utf8_lossy()
        .into_owned()
}

fn thumbnail(element: ElementRef<'_>, base: &Url) -> Result<String, SourceError> {
    let raw = element
        .select(&selector(".set-bg")?)
        .find_map(|el| el.attr("data-setbg"));
    Ok(resolve(base, raw).map_or_else(String::new, |url| {
        let url = url.as_str();
        url.rsplit_once('?')
            .map_or(url, |(head, _)| head)
            .to_owned()
    }))
}

pub(crate) fn listing(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cards = selector(".product__page__content > [style]:has(.col-6) .product__item")?;
    let links = selector("a.img-link")?;
    let mangas = doc
        .select(&cards)
        .map(|card| {
            let href = card.select(&links).find_map(|el| el.attr("href"));
            Ok(SManga {
                url: resolve(base, href).as_ref().map_or_else(String::new, path),
                title: Some(selected_text(card, "h5")?),
                thumbnail_url: Some(thumbnail(card, base)?),
                ..SManga::default()
            })
        })
        .collect::<Result<_, SourceError>>()?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&selector(".fa-angle-right")?).next().is_some(),
    })
}

pub(crate) fn details(doc: &Html, base: &Url) -> Result<Option<SManga>, SourceError> {
    let Some(element) = doc.select(&selector(".anime__details__content")?).next() else {
        return Ok(None);
    };
    let status = element
        .select(&selector("li")?)
        .map(text)
        .filter(|value| value.to_lowercase().contains("status"))
        .collect::<Vec<_>>()
        .join(" ");
    let status = match status.split_once(' ').map(|(_, value)| value) {
        Some("Ongoing") => 1,
        Some("Complete") => 2,
        _ => 0,
    };
    Ok(Some(SManga {
        title: Some(selected_text(element, "h3")?),
        author: Some(selected_text(element, "h3 + span")?),
        description: Some(selected_text(element, "p")?),
        thumbnail_url: Some(thumbnail(element, base)?),
        status,
        initialized: true,
        ..SManga::default()
    }))
}

pub(crate) fn chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let time = regex::Regex::new(r"Date\((\d+)\)")
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let date = doc
        .select(&selector("script")?)
        .map(|el| el.text().collect::<String>())
        .filter(|script| script.contains("lastUpdated"))
        .find_map(|script| time.captures(&script)?.get(1)?.as_str().parse::<i64>().ok())
        .unwrap_or_default();
    Ok(doc
        .select(&selector(".anime__details__episodes a")?)
        .enumerate()
        .map(|(index, element)| SChapter {
            url: resolve(base, element.attr("href"))
                .as_ref()
                .map_or_else(String::new, path),
            name: text(element),
            date_upload: if index == 0 { date } else { 0 },
            ..SChapter::default()
        })
        .collect())
}

pub(crate) fn pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    Ok(doc
        .select(&selector(".container .read-img > img")?)
        .enumerate()
        .map(|(index, element)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(
                resolve(base, element.attr("src")).map_or_else(String::new, Into::into),
            ),
            music_key: None,
        })
        .collect())
}
