use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use scraper::Html;
use serde::Deserialize;
use serde_json::Map;
use url::Url;

use crate::date::parse_date;
use crate::html::{abs_url, jsoup_text, lazy_image_url, own_text, parse_selector, strip_domain};

const ALT_NAME: &str = "Alternative Names:";

#[derive(Deserialize)]
struct BrowseDto {
    results_html: String,
    page: i32,
    num_pages: i32,
}

pub(crate) fn new_manga(url: String, title: String, thumbnail_url: Option<String>) -> SManga {
    SManga {
        url,
        title: Some(title),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

pub(crate) fn browse_page(body: &str, base: &Url) -> Result<MangasPage, SourceError> {
    let dto: BrowseDto =
        serde_json::from_str(body).map_err(|error| SourceError::Other(error.to_string()))?;
    let fragment = Html::parse_fragment(&dto.results_html);
    let card_selector = parse_selector(".comic-card")?;
    let title_selector = parse_selector(".comic-card__title a")?;
    let cover_selector = parse_selector(".comic-card__cover img")?;
    let link_selector = parse_selector("a")?;
    let mut mangas = Vec::new();
    for card in fragment.select(&card_selector) {
        let Some(title) = card.select(&title_selector).next().map(jsoup_text) else {
            return Err(SourceError::Other("missing comic card title".to_owned()));
        };
        let Some(link) = card.select(&link_selector).next() else {
            return Err(SourceError::Other("missing comic card link".to_owned()));
        };
        let thumbnail_url = card
            .select(&cover_selector)
            .next()
            .map(|img| lazy_image_url(base, img));
        mangas.push(new_manga(
            strip_domain(&abs_url(base, link, "href")),
            title,
            thumbnail_url,
        ));
    }
    Ok(MangasPage {
        mangas,
        has_next_page: dto.page < dto.num_pages,
    })
}

pub(crate) fn autocomplete_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_selector = parse_selector(".novel-item")?;
    let title_selector = parse_selector(".novel-title")?;
    let cover_selector = parse_selector(".novel-cover img")?;
    let link_selector = parse_selector("a")?;
    let mut mangas = Vec::new();
    for item in doc.select(&item_selector) {
        let Some(title) = item.select(&title_selector).next().map(jsoup_text) else {
            return Err(SourceError::Other("missing novel title".to_owned()));
        };
        let Some(link) = item.select(&link_selector).next() else {
            return Err(SourceError::Other("missing novel link".to_owned()));
        };
        let thumbnail_url = item
            .select(&cover_selector)
            .next()
            .map(|img| lazy_image_url(base, img));
        mangas.push(new_manga(
            strip_domain(&abs_url(base, link, "href")),
            title,
            thumbnail_url,
        ));
    }
    let paging_selector = parse_selector("nav.paging a")?;
    let has_next_page = doc
        .select(&paging_selector)
        .any(|link| jsoup_text(link).to_lowercase().contains("next"));
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn details(doc: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
    if doc
        .select(&parse_selector(".novel-header")?)
        .next()
        .is_none()
    {
        return Err(SourceError::Other("Page not found".to_owned()));
    }
    let author = doc
        .select(&parse_selector(".author a")?)
        .next()
        .and_then(|link| link.attr("title"))
        .map(str::trim)
        .filter(|title| title.to_lowercase() != "updating")
        .map(str::to_owned);
    let description = build_description(doc);
    let genre = genre(doc)?;
    let status = status(doc)?;
    let thumbnail_url = doc
        .select(&parse_selector(".cover img")?)
        .next()
        .map(|img| lazy_image_url(base, img));
    Ok(SManga {
        url: manga.url.clone(),
        title: manga.title.clone(),
        artist: None,
        author,
        description,
        alt_titles: doc
            .select(&parse_selector(".alternative-title")?)
            .next()
            .and_then(|title| alt_names(&own_text(title)))
            .unwrap_or_default(),
        genres: genre
            .as_deref()
            .map_or_else(Vec::new, |s| s.split(", ").map(str::to_owned).collect()),
        genre,
        status,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn build_description(doc: &Html) -> Option<String> {
    let mut out = String::new();
    if let Some(text) = doc
        .select(&parse_selector(".description").ok()?)
        .next()
        .map(jsoup_text)
    {
        out.push_str(
            text.split_once("Summary is")
                .map_or(text.as_str(), |(_, rest)| rest),
        );
    }
    if let Some(names) = doc
        .select(&parse_selector(".alternative-title").ok()?)
        .next()
        .and_then(|title| alt_names(&own_text(title)))
    {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(ALT_NAME);
        for name in names {
            out.push_str("\n- ");
            out.push_str(&name);
        }
    }
    Some(out)
}

fn alt_names(raw: &str) -> Option<Vec<String>> {
    if raw.is_empty() {
        return None;
    }
    let bulleted = raw.contains('•') || raw.contains(';');
    let names: Vec<String> = raw
        .split(|character| {
            if bulleted {
                character == '•' || character == ';'
            } else {
                character == ','
            }
        })
        .map(str::trim)
        .filter(|name| !name.is_empty() && name.to_lowercase() != "updating")
        .map(str::to_owned)
        .collect();
    (!names.is_empty()).then_some(names)
}

fn genre(doc: &Html) -> Result<Option<String>, SourceError> {
    let selector = parse_selector(".categories a[href*=genre]")?;
    let names: Vec<String> = doc
        .select(&selector)
        .map(|link| title_case(&own_text(link)))
        .collect();
    Ok((!names.is_empty()).then(|| names.join(", ")))
}

fn title_case(text: &str) -> String {
    text.split(' ')
        .map(|word| {
            let lower = word.to_lowercase();
            let mut characters = lower.chars();
            match characters.next() {
                Some(first) => first.to_uppercase().collect::<String>() + characters.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn status(doc: &Html) -> Result<i32, SourceError> {
    if doc
        .select(&parse_selector("div.header-stats strong.completed")?)
        .next()
        .is_some()
    {
        return Ok(2);
    }
    if doc
        .select(&parse_selector("div.header-stats strong.ongoing")?)
        .next()
        .is_some()
    {
        return Ok(1);
    }
    Ok(0)
}

pub(crate) fn chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let item_selector = parse_selector("ul.chapter-list > li")?;
    let link_selector = parse_selector("a")?;
    let name_selector = parse_selector(".chapter-title, .chapter-number")?;
    let date_selector = parse_selector(".chapter-update")?;
    let mut chapters = Vec::new();
    for item in doc.select(&item_selector) {
        let link = item
            .select(&link_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        let name = item
            .select(&name_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        let chapter_name = own_text(name);
        let chapter_name = chapter_name
            .strip_suffix("-eng-li")
            .unwrap_or(&chapter_name)
            .to_owned();
        let date_upload = item
            .select(&date_selector)
            .next()
            .and_then(|time| time.attr("datetime"))
            .map_or(0, parse_date);
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name: format!("Chapter {chapter_name}"),
            chapter_number: -1.0,
            scanlator: None,
            date_upload,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let selector = parse_selector("#chapter-reader img")?;
    Ok(doc
        .select(&selector)
        .filter_map(|img| {
            let url = abs_url(base, img, "src");
            (!url.contains("credits-mgeko.png")).then_some(url)
        })
        .enumerate()
        .map(|(index, url)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(url),
            music_key: None,
        })
        .collect())
}

#[must_use]
pub(crate) fn image_url(page: &Page) -> Option<&str> {
    page.image_url.as_deref().filter(|url| !url.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card_html() -> String {
        r#"<article class="comic-card"><div class="comic-card__cover"><a href="/manga/x/"><img src="https://img/x.jpg"></a></div><h3 class="comic-card__title"><a href="/manga/x/">X Title</a></h3></article>"#.to_owned()
    }

    #[test]
    fn reads_browse_cards_and_the_next_page_flag() {
        let body = format!(
            r#"{{"results_html": "{}", "page": 1, "num_pages": 3}}"#,
            card_html().replace('"', "\\\"")
        );
        let base = Url::parse("https://www.mgeko.cc").unwrap();
        let page = browse_page(&body, &base).expect("page");
        assert_eq!(page.mangas.len(), 1);
        assert_eq!(page.mangas.first().unwrap().url, "/manga/x/");
        assert_eq!(
            page.mangas.first().unwrap().title.as_deref(),
            Some("X Title")
        );
        assert!(page.has_next_page);
    }

    #[test]
    fn title_cases_each_word() {
        assert_eq!(title_case("Martial arts"), "Martial Arts");
        assert_eq!(title_case("Sci fi"), "Sci Fi");
        assert_eq!(title_case("Action"), "Action");
        assert_eq!(title_case(""), "");
    }

    #[test]
    fn splits_alternative_names_on_bullets_commas_or_semicolons() {
        assert_eq!(
            alt_names("Carp Reborn, Devil Housekeeper , Updating"),
            Some(vec![
                "Carp Reborn".to_owned(),
                "Devil Housekeeper".to_owned()
            ])
        );
        assert_eq!(
            alt_names("A • B;C"),
            Some(vec!["A".to_owned(), "B".to_owned(), "C".to_owned()])
        );
        assert_eq!(alt_names(" , "), None);
        assert_eq!(alt_names(""), None);
    }
}
