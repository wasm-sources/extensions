use chrono::{NaiveDate, NaiveDateTime, TimeZone};
use chrono_tz::Europe::Paris;
use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError};
use scraper::{ElementRef, Html, Selector};
use url::{Position, Url};

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn failure(message: &str) -> SourceError {
    SourceError::Other(message.to_owned())
}

pub(crate) fn document_base(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let url = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid response URL: {error}")))?;
    let base = doc
        .select(&selector("base[href]")?)
        .filter_map(|element| element.attr("href"))
        .find_map(|href| url.join(href).ok());
    Ok(base.unwrap_or(url))
}

fn text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    element
        .children()
        .filter_map(|child| match child.value() {
            scraper::Node::Text(text) => Some(text.text.as_ref()),
            scraper::Node::Element(node) if node.name() == "br" => Some(" "),
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Element(_)
            | scraper::Node::ProcessingInstruction(_) => None,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn absolute_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    element
        .attr(attribute)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| base.join(value).ok())
        .map_or_else(String::new, Into::into)
}

fn without_domain(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    let absolute = absolute_url(base, element, attribute);
    Url::parse(&absolute).map_or(absolute, |url| url[Position::BeforePath..].to_owned())
}

pub(crate) fn parse_catalogue(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let articles = selector("article.ap-rel")?;
    let title_selector = selector("a.ap-rel__title")?;
    let cover_selector = selector("img.dsc-cover-img")?;
    let pager_selector = selector("a.dsc-cat__pager-btn[href]")?;

    let mut mangas = Vec::new();
    for article in doc.select(&articles) {
        let title_element = article
            .select(&title_selector)
            .next()
            .ok_or_else(|| failure("Title is empty"))?;
        let title = text(title_element);
        if title.is_empty() {
            return Err(failure("Title is empty"));
        }
        let thumbnail = article
            .select(&cover_selector)
            .next()
            .map_or_default(|cover| absolute_url(base, cover, "src"));
        mangas.push(SManga {
            url: without_domain(base, title_element, "href"),
            title: Some(title),
            thumbnail_url: Some(thumbnail),
            ..SManga::default()
        });
    }

    let has_next_page = doc
        .select(&pager_selector)
        .any(|button| text(button).to_lowercase().contains("suivant"));

    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn parse_details(
    doc: &Html,
    base: &Url,
    response_url: &str,
) -> Result<SManga, SourceError> {
    let url = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid response URL: {error}")))?;
    let heading = doc
        .select(&selector("h1")?)
        .next()
        .map(text)
        .filter(|title| !title.is_empty())
        .ok_or_else(|| failure("Manga title is missing"))?;
    let description = doc
        .select(&selector(".dsc-mf__synopsis-text")?)
        .next()
        .map(text);
    let genre = doc
        .select(&selector(".dsc-mf__tags a.dsc-mf__tag")?)
        .map(text)
        .collect::<Vec<_>>()
        .join(", ");
    let thumbnail = doc
        .select(&selector(".dsc-mf__cover img")?)
        .next()
        .map(|cover| absolute_url(base, cover, "src"));

    Ok(SManga {
        url: url[Position::BeforePath..].to_owned(),
        title: Some(heading),
        description,
        genre: Some(genre),
        thumbnail_url: thumbnail,
        ..SManga::default()
    })
}

pub(crate) fn parse_chapters(
    doc: &Html,
    base: &Url,
    hide_premium: bool,
) -> Result<Vec<SChapter>, SourceError> {
    let blocks = selector("div.dsc-manga-chapter-block")?;
    let inscription = selector("a[href*=\"/inscription/\"]")?;
    let premium = selector(".dsc-ch-hl__access--premium, a.is-locked")?;
    let link_selector = selector("a.dsc-manga-chapter-block__title-link")?;
    let chapter_title = selector(".chapter-title")?;
    let chapter_info = selector(".chapter-info")?;

    let mut chapters = Vec::new();
    for element in doc.select(&blocks) {
        if element.select(&inscription).next().is_some() {
            continue;
        }
        let is_premium =
            has_class(&element, "chapter--locked") || element.select(&premium).next().is_some();
        if is_premium && hide_premium {
            continue;
        }
        let link = element
            .select(&link_selector)
            .next()
            .ok_or_else(|| failure("Chapter link is missing"))?;
        let name = element
            .select(&chapter_title)
            .next()
            .map_or_else(|| text(link), own_text);
        let name = if is_premium {
            format!("\u{1f512} {name}")
        } else {
            name
        };
        let date = element.select(&chapter_info).next().map_or_default(text);
        chapters.push(SChapter {
            url: without_domain(base, link, "href"),
            name,
            date_upload: parse_chapter_date(&date),
            ..SChapter::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

fn has_class(element: &ElementRef<'_>, class: &str) -> bool {
    element
        .attr("class")
        .is_some_and(|value| value.split_whitespace().any(|token| token == class))
}

pub(crate) fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let images = selector("#dsc-chapter-reader-content .dsc-chapter-strip-img")?;
    Ok(doc
        .select(&images)
        .enumerate()
        .map(|(index, image)| {
            let image_url = match absolute_url(base, image, "data-src") {
                url if url.is_empty() => absolute_url(base, image, "src"),
                url => url,
            };
            Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            }
        })
        .collect())
}

const MONTHS: [&str; 12] = [
    "janvier",
    "février",
    "mars",
    "avril",
    "mai",
    "juin",
    "juillet",
    "août",
    "septembre",
    "octobre",
    "novembre",
    "décembre",
];

pub(crate) fn parse_chapter_date(raw: &str) -> i64 {
    let raw = raw.trim();
    if raw.contains('à') {
        parse_local_date_time(raw).unwrap_or(0)
    } else {
        parse_local_date(raw).unwrap_or(0)
    }
}

fn parse_local_date(raw: &str) -> Option<i64> {
    let mut parts = raw.split('/');
    let day = parts.next()?.trim().parse::<u32>().ok()?;
    let month = parts.next()?.trim().parse::<u32>().ok()?;
    let year = parts.next()?.trim().parse::<i32>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    paris_millis(date.and_hms_opt(0, 0, 0)?)
}

fn parse_local_date_time(raw: &str) -> Option<i64> {
    let (date_part, time_part) = raw.split_once('à')?;
    let mut fields = date_part.split_whitespace();
    let day = fields.next()?.parse::<u32>().ok()?;
    let month_name = fields.next()?.to_lowercase();
    let month = MONTHS.iter().position(|name| *name == month_name)?;
    let month = u32::try_from(month + 1).ok()?;
    let year = fields.next()?.parse::<i32>().ok()?;
    if fields.next().is_some() {
        return None;
    }
    let mut time_fields = time_part.split(':');
    let hour = time_fields.next()?.trim().parse::<u32>().ok()?;
    let minute = time_fields.next()?.trim().parse::<u32>().ok()?;
    if time_fields.next().is_some() {
        return None;
    }
    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    paris_millis(date.and_hms_opt(hour, minute, 0)?)
}

fn paris_millis(naive: NaiveDateTime) -> Option<i64> {
    Paris
        .from_local_datetime(&naive)
        .earliest()
        .map(|date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dates_and_times_in_paris() {
        assert_eq!(parse_chapter_date("21/11/2026"), 1_795_215_600_000);
        assert_eq!(parse_chapter_date("18/07/2026"), 1_784_325_600_000);
        assert_eq!(
            parse_chapter_date("5 décembre 2026 à 18:00"),
            1_796_490_000_000
        );
        assert_eq!(parse_chapter_date("Il y a 17 heures"), 0);
        assert_eq!(parse_chapter_date(""), 0);
    }

    #[test]
    fn catalogue_entries_keep_the_path_and_normalize_the_title() {
        let doc = Html::parse_document(
            r#"<article class="ap-rel">
              <a class="ap-rel__cover" href="https://dassouscan.com/manga/a"><img class="dsc-cover-img" src="/c.webp"></a>
              <a class="ap-rel__title" href="https://dassouscan.com/manga/a"> A
                story </a>
            </article>
            <a class="dsc-cat__pager-btn" href="?page=2">Suivant →</a>"#,
        );
        let base = Url::parse("https://dassouscan.com/catalogue").unwrap();
        let page = parse_catalogue(&doc, &base).unwrap();
        assert_eq!(page.mangas.len(), 1);
        assert_eq!(page.mangas.first().unwrap().url, "/manga/a");
        assert_eq!(
            page.mangas.first().unwrap().title.as_deref(),
            Some("A story")
        );
        assert_eq!(
            page.mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://dassouscan.com/c.webp")
        );
        assert!(page.has_next_page);
    }

    #[test]
    fn locked_chapters_are_dropped_and_the_list_is_oldest_first() {
        let doc = Html::parse_document(
            r#"<div class="dsc-manga-chapter-block chapter--locked">
                 <a class="dsc-manga-chapter-block__title-link is-locked" href="https://dassouscan.com/manga/a/chapitre-2">
                   <span class="chapter-title">Chapitre 2</span>
                 </a>
                 <time class="chapter-info">Accès anticipé VIP</time>
               </div>
               <div class="dsc-manga-chapter-block">
                 <a class="dsc-manga-chapter-block__title-link" href="https://dassouscan.com/manga/a/chapitre-1">
                   <span class="chapter-title"><span>Nouveau</span> Chapitre 1</span>
                 </a>
                 <time class="chapter-info">18/07/2026</time>
               </div>"#,
        );
        let base = Url::parse("https://dassouscan.com/manga/a").unwrap();
        let chapters = parse_chapters(&doc, &base, true).unwrap();
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().url, "/manga/a/chapitre-1");
        assert_eq!(chapters.first().unwrap().name, "Chapitre 1");
        assert_eq!(chapters.first().unwrap().date_upload, 1_784_325_600_000);
    }
}
