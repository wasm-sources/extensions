use std::collections::HashSet;
use std::sync::LazyLock;

use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use regex::Regex;
use scraper::{ElementRef, Html};
use url::Url;

use crate::html::{
    abs_url, abs_url_or_none, attr_or_none, jsoup_text, parse_selector, strip_domain,
};
use crate::markdown::Description;

pub(crate) const PAGE_SELECTOR: &str = "a.slideshowGalleryImage";

static DATE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^\d{4}-\d{2}-\d{2}$").ok());

pub(crate) fn parse_listing(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_selector = parse_selector(".main-content__cards .main-content__tumba")?;
    let link_selector = parse_selector("a.main-content__card-link[href*=\"/galleries/\"]")?;
    let image_selector = parse_selector("img")?;
    let next_selector = parse_selector("a.paginations__next[rel=next]")?;
    let mut mangas = Vec::new();
    for card in doc.select(&card_selector) {
        let Some(link) = card.select(&link_selector).next() else {
            continue;
        };
        let image = link
            .select(&image_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing img in a gallery card".to_owned()))?;
        let title = attr_or_none(image, "alt")
            .ok_or_else(|| SourceError::Other("missing img alt in a gallery card".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(title),
            thumbnail_url: abs_url_or_none(base, image, "src"),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_selector).next().is_some(),
    })
}

struct Aside<'a> {
    paysite: Option<ElementRef<'a>>,
    paysite_name: Option<String>,
    models: Vec<(String, String)>,
    genres: Vec<String>,
    dates: Vec<String>,
    counts: Vec<String>,
    liked: Option<String>,
    votes: Option<String>,
}

fn parse_aside<'a>(aside: ElementRef<'a>, base: &Url) -> Result<Aside<'a>, SourceError> {
    let paysite_selector = parse_selector(".aside-setting__chapter--paysite a")?;
    let paysite_text_selector = parse_selector(".aside-link-text")?;
    let models_selector = parse_selector(".aside-setting__chapter--models a")?;
    let strong_selector = parse_selector("strong")?;
    let views_selector = parse_selector(".aside-setting__views-item span:last-child")?;
    let category_selector = parse_selector(".aside-setting__chapter--categories a")?;
    let tag_selector = parse_selector("a.aside-setting__category-link")?;
    let progress_selector = parse_selector("progress")?;
    let votes_selector = parse_selector(".bs-vote-count")?;

    let paysite = aside.select(&paysite_selector).next();
    let paysite_name = paysite
        .and_then(|link| link.select(&paysite_text_selector).next())
        .map(jsoup_text);

    let models = aside
        .select(&models_selector)
        .filter_map(|link| {
            let name = link.select(&strong_selector).next().map(jsoup_text)?;
            Some((name, abs_url(base, link, "href")))
        })
        .collect();

    let mut genres: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for link in aside
        .select(&category_selector)
        .chain(aside.select(&tag_selector))
    {
        let text = jsoup_text(link);
        if text.is_empty() {
            continue;
        }
        if seen.insert(text.to_lowercase()) {
            genres.push(text);
        }
    }

    let mut dates = Vec::new();
    let mut counts = Vec::new();
    for span in aside.select(&views_selector) {
        let text = jsoup_text(span);
        if DATE_RE.as_ref().is_some_and(|re| re.is_match(&text)) {
            dates.push(text);
        } else {
            counts.push(text);
        }
    }

    Ok(Aside {
        paysite,
        paysite_name,
        models,
        genres,
        dates,
        counts,
        liked: aside
            .select(&progress_selector)
            .next()
            .map(|progress| format!("{}% liked", progress.attr("value").unwrap_or_default())),
        votes: aside.select(&votes_selector).next().map(jsoup_text),
    })
}

pub(crate) fn parse_details(
    doc: &Html,
    base: &Url,
    manga: &SManga,
) -> Result<(SManga, SChapter), SourceError> {
    let aside_selector = parse_selector("aside.aside-setting")?;
    let title_selector = parse_selector("title")?;
    let page_image_selector = parse_selector(&format!("{PAGE_SELECTOR} img"))?;
    let page_selector = parse_selector(PAGE_SELECTOR)?;

    let aside = doc
        .select(&aside_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing aside.aside-setting".to_owned()))?;
    let details = parse_aside(aside, base)?;

    let raw_title = doc
        .select(&title_selector)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let title = match raw_title.rfind(" | ") {
        Some(index) => raw_title.get(..index).unwrap_or(&raw_title).to_owned(),
        None => raw_title,
    };

    let mut description = Description::default();
    description.info(&[
        details.liked.clone(),
        details.votes.clone(),
        details.counts.first().map(|count| format!("{count} views")),
        Some(format!("{} photos", doc.select(&page_selector).count())),
    ]);
    if let (Some(name), Some(paysite)) = (&details.paysite_name, details.paysite) {
        description.links(
            "Paysite",
            &[(name.clone(), Some(abs_url(base, paysite, "href")))],
        );
    }
    let model_links: Vec<(String, Option<String>)> = details
        .models
        .iter()
        .map(|(name, url)| (name.clone(), Some(url.clone())))
        .collect();
    description.links("Models", &model_links);

    let genre = (!details.genres.is_empty()).then(|| details.genres.join(", "));
    let author = (!details.models.is_empty()).then(|| {
        details
            .models
            .iter()
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>()
            .join(", ")
    });
    let thumbnail_url = manga.thumbnail_url.clone().or_else(|| {
        doc.select(&page_image_selector)
            .next()
            .map(|image| abs_url(base, image, "src"))
    });

    let smanga = SManga {
        url: manga.url.clone(),
        title: Some(title),
        author,
        artist: details.paysite_name.clone(),
        genre,
        description: description.build(),
        rating: details
            .liked
            .as_deref()
            .and_then(|text| text.strip_suffix("% liked"))
            .and_then(|value| value.parse::<f64>().ok())
            .and_then(|value| {
                let votes = details.votes.as_deref().and_then(|v| {
                    let digits: String = v.chars().filter(char::is_ascii_digit).collect();
                    digits.parse::<i32>().ok()
                });
                ext_common::metadata::rating_from_scale(value, 100.0, votes)
            }),
        stats: ext_common::api::MangaStats {
            views: details.counts.first().and_then(|value| parse_count(value)),
            ..Default::default()
        },
        thumbnail_url,
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: true,
        ..SManga::default()
    };
    let chapter = SChapter {
        url: manga.url.clone(),
        name: "Gallery".to_owned(),
        date_upload: details.dates.first().map_or(0, |date| parse_day(date)),
        ..SChapter::default()
    };
    Ok((smanga, chapter))
}

pub(crate) fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let page_selector = parse_selector(PAGE_SELECTOR)?;
    Ok(doc
        .select(&page_selector)
        .enumerate()
        .map(|(index, link)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: abs_url_or_none(base, link, "href"),
            music_key: None,
        })
        .collect())
}

fn parse_day(date: &str) -> i64 {
    NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .ok()
        .and_then(|day| day.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn parse_count(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let raw = text.get(start..)?;
    let end = raw
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, ',' | '.'))
        .unwrap_or(raw.len());
    let digits = raw.get(..end)?;
    let scale = match raw
        .get(end..)?
        .trim_start()
        .chars()
        .next()
        .unwrap_or(' ')
        .to_ascii_lowercase()
    {
        'k' => 3,
        'm' => 6,
        'b' => 9,
        _ => 0,
    };
    if scale == 0 {
        return digits.replace([',', '.'], "").parse().ok();
    }
    let (whole, fraction) = digits.split_once([',', '.']).unwrap_or((digits, ""));
    let padded = format!("{fraction:0<scale$}");
    format!("{whole}{}", padded.get(..scale)?).parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_day_reads_a_date_only_value() {
        let parsed = parse_day("2024-05-01");
        assert!(parsed > 1_700_000_000_000, "{parsed}");
        assert_eq!(parse_day("not a date"), 0);
        assert_eq!(parse_day("yesterday"), 0);
    }

    #[test]
    fn parse_pages_keeps_absolute_hrefs_verbatim() -> Result<(), Box<dyn std::error::Error>> {
        let doc = Html::parse_document(
            "<a class=\"slideshowGalleryImage\" href=\"https://babesource.com/media/a b 01.jpg\"></a>\
             <a class=\"slideshowGalleryImage\" href=\"/media/02.jpg\"></a>",
        );
        let base = Url::parse("https://babesource.com/galleries/x.html")?;
        let pages = parse_pages(&doc, &base)?;
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages
                .first()
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://babesource.com/media/a b 01.jpg")
        );
        assert_eq!(
            pages
                .get(1)
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://babesource.com/media/02.jpg")
        );
        Ok(())
    }
}
