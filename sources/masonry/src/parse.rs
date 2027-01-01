use ext_common::api::{MangasPage, Page, SManga, SourceError, UpdateStrategy};
use scraper::{ElementRef, Html, Selector};
use url::Url;

use crate::filters::Tag;
use crate::html::{abs_url, jsoup_text, parse_selector, strip_domain};
use crate::markdown::description;

const PAGE_SIZE: usize = 20;

pub(crate) fn parse_listing(doc: &Html, base: &Url, grid: bool) -> Result<MangasPage, SourceError> {
    let figures = parse_selector(if grid {
        "figure"
    } else {
        ".list-gallery:not(.static) figure"
    })?;
    let video = parse_selector(".icon-play")?;
    let model = parse_selector(r#"a[href*="/model/"]"#)?;
    let link = parse_selector("a")?;
    let image = parse_selector("img")?;
    let mut count = 0;
    let mut mangas = Vec::new();
    for card in doc.select(&figures) {
        count += 1;
        if card.select(&video).next().is_some() {
            continue;
        }
        let anchor = required(card, &link, "gallery link")?;
        let title = anchor
            .attr("title")
            .filter(|title| !title.is_empty())
            .map_or_else(|| joined_text(card, &model), str::to_owned);
        if !title.is_empty() {
            mangas.push(SManga {
                url: strip_domain(&abs_url(base, anchor.attr("href").unwrap_or_default())),
                title: Some(title),
                thumbnail_url: card.select(&image).next().map(|img| image_url(img, base)),
                ..SManga::default()
            });
        }
    }
    let has_next_page = if grid {
        count >= PAGE_SIZE
    } else {
        doc.select(&parse_selector(".pagination-a li.next")?)
            .next()
            .is_some()
    };
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn required<'a>(
    element: ElementRef<'a>,
    selector: &Selector,
    label: &str,
) -> Result<ElementRef<'a>, SourceError> {
    element
        .select(selector)
        .next()
        .ok_or_else(|| SourceError::Other(format!("missing {label}")))
}

fn joined_text(element: ElementRef<'_>, selector: &Selector) -> String {
    element
        .select(selector)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn image_url(img: ElementRef<'_>, base: &Url) -> String {
    if let Some(srcset) = img.attr("srcset") {
        let first = srcset
            .trim_start()
            .split_once(' ')
            .map_or(srcset, |(first, _)| first);
        return abs_url(base, first);
    }
    let value = ["data-cfsrc", "data-src", "data-lazy-src", "src"]
        .into_iter()
        .find_map(|attr| img.attr(attr))
        .unwrap_or_default();
    abs_url(base, value)
}

pub(crate) fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let mut manga = SManga {
        description: doc
            .select(&parse_selector("#content > p")?)
            .next()
            .and_then(|element| description(element, base)),
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: true,
        ..SManga::default()
    };
    if let Some(links) = doc.select(&parse_selector("p.link-btn")?).next() {
        manga.artist = Some(joined_text(
            links,
            &parse_selector(r#"a[href*="/model/"]"#)?,
        ));
        manga.genre = Some(joined_text(links, &parse_selector(r#"a[href*="/tag/"]"#)?));
        manga.author = links.select(&parse_selector("a")?).next().map(jsoup_text);
    }
    Ok(manga)
}

pub(crate) fn gallery_links(doc: &Html) -> Result<Vec<ElementRef<'_>>, SourceError> {
    Ok(doc
        .select(&parse_selector(r#".list-gallery a[href^="https://cdn."]"#)?)
        .collect())
}

pub(crate) fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    Ok(gallery_links(doc)?
        .into_iter()
        .enumerate()
        .map(|(index, link)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_url(base, link.attr("href").unwrap_or_default())),
            music_key: None,
        })
        .collect())
}

pub(crate) fn parse_tags(doc: &Html) -> Result<Vec<Tag>, SourceError> {
    let labels = parse_selector(r#"#filter-a section[data-slot="tags"] label"#)?;
    let text = parse_selector(".txt")?;
    let input = parse_selector("input")?;
    doc.select(&labels)
        .map(|label| {
            Ok(Tag {
                name: jsoup_text(required(label, &text, "tag name")?),
                value: required(label, &input, "tag input")?
                    .attr("value")
                    .unwrap_or_default()
                    .to_owned(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_counts_video_cards_and_uses_models_for_untitled_galleries() {
        let videos = "<figure><i class='icon-play'></i></figure>".repeat(19);
        let html = Html::parse_document(&format!(
            "{videos}<figure><a href='/gallery/?p=1#top'></a><a href='/model/a/'> A </a>\
            <a href='/model/b/'>B</a><img srcset='/large.jpg 2x' data-src='/small.jpg'></figure>"
        ));
        let base = Url::parse("https://example.com").unwrap();
        let page = parse_listing(&html, &base, true).unwrap();
        assert!(page.has_next_page);
        let [manga] = page.mangas.as_slice() else {
            panic!("expected one gallery")
        };
        assert_eq!(manga.title.as_deref(), Some("A, B"));
        assert_eq!(manga.url, "/gallery/?p=1#top");
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://example.com/large.jpg")
        );
    }
}
