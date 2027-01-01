use ext_common::api::{SChapter, SManga, SourceError};
use scraper::{ElementRef, Html};
use serde_json::Map;
use url::Url;

use crate::dto::MediaSource;
use crate::html::{
    abs_url, attr_or_null, jsoup_text, own_text, parse_selector, strip_domain, whole_text,
};
use crate::markdown::{Builder, element_to_markdown};

const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

const STATUSES: &[(&str, i32)] = &[
    ("berjalan", STATUS_ONGOING),
    ("tamat", STATUS_COMPLETED),
    ("hiatus", STATUS_ON_HIATUS),
];

pub(crate) fn parse_trending(doc: &Html, base: &str) -> Result<Vec<SManga>, SourceError> {
    let card_selector = parse_selector("a.trending-card")?;
    let title_selector = parse_selector("h3")?;
    let image_selector = parse_selector("img")?;

    let mut mangas = Vec::new();
    for card in doc.select(&card_selector) {
        let title = card
            .select(&title_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing trending title".to_owned()))?;
        let thumbnail_url = card
            .select(&image_selector)
            .next()
            .map(|image| abs_url(base, image, "src"));
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, card, "href")),
            title: Some(jsoup_text(title)),
            thumbnail_url,
            ..SManga::default()
        });
    }
    Ok(mangas)
}

pub(crate) fn parse_catalog(
    doc: &Html,
    base: &str,
    by_genre: bool,
) -> Result<Vec<SManga>, SourceError> {
    let mut mangas = Vec::new();
    if by_genre {
        let row_selector = parse_selector("article.story-row")?;
        let link_selector = parse_selector("a.story-cover")?;
        let title_selector = parse_selector("h2")?;
        let image_selector = parse_selector("img")?;
        for row in doc.select(&row_selector) {
            let link = row
                .select(&link_selector)
                .next()
                .ok_or_else(|| SourceError::Other("missing story cover".to_owned()))?;
            let title = row
                .select(&title_selector)
                .next()
                .ok_or_else(|| SourceError::Other("missing story title".to_owned()))?;
            let thumbnail_url = row
                .select(&image_selector)
                .next()
                .map(|image| abs_url(base, image, "src"));
            mangas.push(SManga {
                url: strip_domain(&abs_url(base, link, "href")),
                title: Some(jsoup_text(title)),
                thumbnail_url,
                ..SManga::default()
            });
        }
    } else {
        let card_selector = parse_selector(".home-grid-item > a.card")?;
        let title_selector = parse_selector("h3")?;
        let image_selector = parse_selector("img")?;
        for card in doc.select(&card_selector) {
            let title = card
                .select(&title_selector)
                .next()
                .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
            let thumbnail_url = card
                .select(&image_selector)
                .next()
                .map(|image| abs_url(base, image, "src"));
            mangas.push(SManga {
                url: strip_domain(&abs_url(base, card, "href")),
                title: Some(jsoup_text(title)),
                thumbnail_url,
                ..SManga::default()
            });
        }
    }
    Ok(mangas)
}

fn direct_child<'a>(element: ElementRef<'a>, name: &str) -> Option<ElementRef<'a>> {
    element
        .children()
        .filter_map(ElementRef::wrap)
        .find(|child| child.value().name() == name)
}

fn fact(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let div_selector = parse_selector(".detail-facts div")?;
    for row in doc.select(&div_selector) {
        let matches = direct_child(row, "dt").is_some_and(|term| own_text(term) == label);
        if matches {
            return Ok(direct_child(row, "dd").map(jsoup_text));
        }
    }
    Ok(None)
}

pub(crate) fn parse_details(doc: &Html, base: &str, path: &str) -> Result<SManga, SourceError> {
    let title_selector = parse_selector("h1.detail-title")?;
    let title = doc
        .select(&title_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;

    let thumbnail_url = doc
        .select(&parse_selector("img.detail-cover")?)
        .next()
        .map(|image| abs_url(base, image, "src"));

    let capsules: Vec<String> = doc
        .select(&parse_selector(".detail-capsules span")?)
        .map(jsoup_text)
        .collect();
    let mut types = Vec::new();
    let mut statuses = Vec::new();
    for capsule in capsules {
        if STATUSES
            .iter()
            .any(|(label, _)| *label == capsule.to_lowercase())
        {
            statuses.push(capsule);
        } else {
            types.push(capsule);
        }
    }
    let status = statuses
        .first()
        .and_then(|first| {
            STATUSES
                .iter()
                .find(|(label, _)| *label == first.to_lowercase())
                .map(|(_, value)| *value)
        })
        .unwrap_or(0);

    let original_language = types
        .first()
        .and_then(|kind| ext_common::metadata::comic_type_language(kind))
        .map(str::to_owned);

    types.extend(
        doc.select(&parse_selector(".detail-genres a")?)
            .map(jsoup_text),
    );
    let genre = if types.is_empty() {
        None
    } else {
        Some(types.join(", "))
    };

    let mut description = Builder::new();
    description.description(
        doc.select(&parse_selector("p.synopsis")?)
            .next()
            .map(|synopsis| element_to_markdown(synopsis, base, true)),
    );
    let alt_titles: Vec<String> = doc
        .select(&parse_selector(".detail-alternative")?)
        .next()
        .map_or_else(Vec::new, |alternative| {
            whole_text(alternative).lines().map(str::to_owned).collect()
        });
    description.alt_titles(&alt_titles, "Judul alternatif");

    Ok(SManga {
        url: path.to_owned(),
        title: Some(jsoup_text(title)),
        thumbnail_url,
        author: fact(doc, "Author")?,
        artist: fact(doc, "Artist")?,
        status,
        genre,
        description: description.build(),
        alt_titles,
        original_language,
        ..SManga::default()
    })
}

pub(crate) fn parse_chapters(doc: &Html, base: &str) -> Result<Vec<SChapter>, SourceError> {
    let row_selector = parse_selector("a.detail-chapter-row")?;
    let name_selector = parse_selector("strong")?;
    let time_selector = parse_selector("time")?;

    let mut chapters = Vec::new();
    for row in doc.select(&row_selector) {
        let name = row
            .select(&name_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        let date_upload = row
            .select(&time_selector)
            .next()
            .and_then(|time| time.attr("datetime"))
            .and_then(parse_iso)
            .unwrap_or(0);
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, row, "href")),
            name: jsoup_text(name),
            date_upload,
            memo: Map::new(),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn parse_iso(value: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value.trim())
        .ok()
        .map(|moment| moment.timestamp_millis())
}

pub(crate) fn parse_pages(doc: &Html, base: &str) -> Result<Vec<String>, SourceError> {
    let image_selector = parse_selector("#reader-images img")?;
    let mut pages = Vec::new();
    for image in doc.select(&image_selector) {
        let mut url = Url::parse(&abs_url(base, image, "src"))
            .map_err(|error| SourceError::Other(format!("invalid image url: {error}")))?;
        let alt_hosts: Vec<String> = attr_or_null(image, "data-media-sources")
            .and_then(|raw| serde_json::from_str::<Vec<MediaSource>>(&raw).ok())
            .unwrap_or_default()
            .iter()
            .filter_map(|source| Url::parse(&source.url).ok())
            .filter_map(|source| source.host_str().map(str::to_owned))
            .filter(|host| Some(host.as_str()) != url.host_str())
            .collect();
        if !alt_hosts.is_empty() {
            url.set_fragment(Some(&alt_hosts.join(",")));
        }
        pages.push(url.into());
    }
    Ok(pages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_dates_keep_their_offset() {
        assert_eq!(
            parse_iso("2026-11-29T10:01:27+00:00"),
            Some(1_795_946_487_000)
        );
        assert_eq!(parse_iso("not a date"), None);
    }

    #[test]
    fn capsule_statuses_are_matched_case_insensitively() {
        assert_eq!(
            STATUSES
                .iter()
                .find(|(label, _)| *label == "Berjalan".to_lowercase())
                .map(|(_, value)| *value),
            Some(STATUS_ONGOING)
        );
    }
}
