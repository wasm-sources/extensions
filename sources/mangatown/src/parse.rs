use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use url::Url;

use crate::date::parse_date;
use crate::html::{
    abs_url, has_next_page, jsoup_text, own_text, parse_selector, strip_domain, text_or_none,
};

pub(crate) fn listing(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cover_selector = parse_selector("a.manga_cover")?;
    let item_selector = parse_selector("li")?;
    let mut mangas = Vec::new();
    for item in doc.select(&item_selector) {
        if item.select(&cover_selector).next().is_none() {
            continue;
        }
        mangas.push(manga_from_element(item, base)?);
    }
    Ok(MangasPage {
        mangas,
        has_next_page: has_next_page(doc),
    })
}

fn manga_from_element(element: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link_selector = parse_selector("p.title a")?;
    let link = element
        .select(&link_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
    let url = strip_domain(&abs_url(base, link, "href"));
    let title = jsoup_text(link);
    let thumbnail_url = element
        .select(&parse_selector("img")?)
        .next()
        .map(|img| abs_url(base, img, "src"));
    Ok(SManga {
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
    })
}

pub(crate) fn details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let info = doc
        .select(&parse_selector("div.article_content")?)
        .next()
        .ok_or_else(|| SourceError::Other("Page not found".to_owned()))?;
    let title = info
        .select(&parse_selector("h1")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let author = joined_links(info, "author")?;
    let artist = joined_links(info, "artist")?;
    let licensed = doc
        .select(&parse_selector("div.chapter_content")?)
        .any(|element| {
            jsoup_text(element)
                .to_lowercase()
                .contains("has been licensed")
        });
    let status = if licensed { 3 } else { status_of(info)? };
    let genre = joined_links(info, "genre")?;
    let description = doc
        .select(&parse_selector("span#show")?)
        .next()
        .and_then(text_or_none)
        .map(|text| text.strip_suffix("HIDE").unwrap_or(&text).to_owned());
    let thumbnail_url = doc
        .select(&parse_selector("div.detail_info img")?)
        .next()
        .map(|img| abs_url(base, img, "src"));
    Ok(SManga {
        url: String::new(),
        title: Some(title),
        artist,
        author,
        description,
        genre,
        status,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn joined_links(info: ElementRef<'_>, label: &str) -> Result<Option<String>, SourceError> {
    let item_selector = parse_selector("li")?;
    let bold_selector = parse_selector("b")?;
    let link_selector = parse_selector("a")?;
    let mut names = Vec::new();
    for item in info.select(&item_selector) {
        let matches = item
            .select(&bold_selector)
            .next()
            .is_some_and(|bold| own_text(bold).to_lowercase().contains(label));
        if !matches {
            continue;
        }
        names.extend(item.select(&link_selector).map(jsoup_text));
    }
    Ok((!names.is_empty()).then(|| names.join(", ")))
}

fn status_of(info: ElementRef<'_>) -> Result<i32, SourceError> {
    let item_selector = parse_selector("li")?;
    let bold_selector = parse_selector("b")?;
    let mut text = None;
    for item in info.select(&item_selector) {
        let matches = item
            .select(&bold_selector)
            .next()
            .is_some_and(|bold| own_text(bold).to_lowercase().contains("status"));
        if matches {
            text = text_or_none(item);
            break;
        }
    }
    let Some(text) = text else {
        return Ok(0);
    };
    let lower = text.to_lowercase();
    Ok(if lower.contains("ongoing") {
        1
    } else if lower.contains("completed") {
        2
    } else {
        0
    })
}

pub(crate) fn chapters(
    doc: &Html,
    base: &Url,
    now_millis: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let item_selector = parse_selector("ul.chapter_list li")?;
    let link_selector = parse_selector("a")?;
    let extra_selector = parse_selector("span")?;
    let time_selector = parse_selector("span.time")?;
    let mut chapters = Vec::new();
    for item in doc.select(&item_selector) {
        let link = item
            .select(&link_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        let extras: Vec<String> = item
            .select(&extra_selector)
            .filter(|span| {
                span.value().attr("class").is_none_or(|class| {
                    !class
                        .split(' ')
                        .any(|token| token == "time" || token == "new")
                })
            })
            .map(jsoup_text)
            .collect();
        let name = format!("{} {}", jsoup_text(link), extras.join(" "));
        let date_text = item
            .select(&time_selector)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(" ");
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name,
            chapter_number: -1.0,
            scanlator: None,
            date_upload: parse_date(&date_text, now_millis),
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let option_selector = parse_selector("select#top_chapter_list ~ div.page_select option")?;
    let options: Vec<ElementRef<'_>> = doc
        .select(&option_selector)
        .filter(|option| !jsoup_text(*option).to_lowercase().contains("featured"))
        .collect();
    if !options.is_empty() {
        return Ok(options
            .into_iter()
            .enumerate()
            .map(|(index, option)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: abs_url(base, option, "value"),
                image_url: None,
                music_key: None,
            })
            .collect());
    }
    let viewer_selector = parse_selector("div#viewer img")?;
    Ok(doc
        .select(&viewer_selector)
        .enumerate()
        .map(|(index, img)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_url(base, img, "src")),
            music_key: None,
        })
        .collect())
}

pub(crate) fn image_url(doc: &Html, base: &Url) -> Option<String> {
    let selector = Selector::parse("div#viewer img").ok()?;
    doc.select(&selector)
        .next()
        .map(|img| abs_url(base, img, "src"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_only_list_items_that_hold_a_cover_link() {
        let html = r#"
            <ul class="manga_pic_list">
              <li><a class="manga_cover" href="/manga/x/"><img src="//cdn/x.jpg"></a>
                  <P class="title"><a href="/manga/x/">X Title</a></P></li>
              <li>no cover here</li>
            </ul>"#;
        let doc = Html::parse_document(html);
        let base = Url::parse("https://www.mangatown.com/directory/0-0-0-0-0-0/1.htm").unwrap();
        let page = listing(&doc, &base).expect("page");
        assert_eq!(page.mangas.len(), 1);
        assert_eq!(page.mangas.first().unwrap().url, "/manga/x/");
        assert_eq!(
            page.mangas.first().unwrap().title.as_deref(),
            Some("X Title")
        );
        assert_eq!(
            page.mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://cdn/x.jpg")
        );
    }

    #[test]
    fn builds_chapter_names_and_reads_dates() {
        let html = r#"
            <ul class="chapter_list">
              <li><a href="/manga/x/c1/">X Title 1</a>
                  <span class="new">new</span>
                  <span class="time">Today Dec 06,2026</span></li>
            </ul>"#;
        let doc = Html::parse_document(html);
        let base = Url::parse("https://www.mangatown.com/manga/x/").unwrap();
        let chapters = chapters(&doc, &base, 1_800_000_000_000).expect("chapters");
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().name, "X Title 1 ");
        assert_eq!(chapters.first().unwrap().url, "/manga/x/c1/");
        assert_eq!(chapters.first().unwrap().date_upload, 1_800_000_000_000);
    }

    #[test]
    fn reads_page_options_from_the_page_select() {
        let html = r#"
            <select id="top_chapter_list"><option value="/manga/x/c1/">Ch.1</option></select>
            <div class="page_select">
              <select>
                <option value="/manga/x/c1/">01</option>
                <option value="/manga/x/c1/2.html">02</option>
                <option value="/manga/x/c1/featured">featured</option>
              </select>
            </div>"#;
        let doc = Html::parse_document(html);
        let base = Url::parse("https://www.mangatown.com/manga/x/c1/").unwrap();
        let pages = pages(&doc, &base).expect("pages");
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages.first().unwrap().url,
            "https://www.mangatown.com/manga/x/c1/"
        );
        assert_eq!(
            pages.get(1).unwrap().url,
            "https://www.mangatown.com/manga/x/c1/2.html"
        );
        assert!(pages.first().unwrap().image_url.is_none());
    }
}
