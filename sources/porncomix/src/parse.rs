use ext_common::api::{MangasPage, Page, SManga, SourceError, UpdateStrategy};
use scraper::{ElementRef, Html};
use serde_json::Map;
use url::Url;

use crate::html::{abs_url, jsoup_text, parse_selector, strip_domain};

fn lazy_src(base: &Url, img: ElementRef<'_>) -> String {
    let pagespeed = abs_url(base, img, "data-pagespeed-lazy-src");
    if !pagespeed.is_empty() {
        return pagespeed;
    }
    let data_src = abs_url(base, img, "data-src");
    if !data_src.is_empty() {
        return data_src;
    }
    abs_url(base, img, "src")
}

fn manga_thumbnail(el: ElementRef<'_>, base: &Url) -> Result<Option<String>, SourceError> {
    let sel = parse_selector("img")?;
    Ok(el.select(&sel).next().map(|img| lazy_src(base, img)))
}

pub(crate) fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_sel = parse_selector("#loops-wrapper article")?;
    let anchor_sel = parse_selector("h2.post-title a")?;
    let mut mangas = Vec::new();
    for element in doc.select(&item_sel) {
        let anchor = element
            .select(&anchor_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing post title link".to_owned()))?;
        let url = strip_domain(anchor.attr("href").unwrap_or(""));
        let title = jsoup_text(anchor);
        let thumbnail_url = manga_thumbnail(element, base)?;
        mangas.push(SManga {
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
        });
    }
    let next_sel = parse_selector("a.nextp")?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

pub(crate) fn parse_details(
    doc: &Html,
    base: &Url,
    mut manga: SManga,
) -> Result<SManga, SourceError> {
    let title_sel = parse_selector("h1.post-title, h1.entry-title")?;
    let title = doc
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    manga.title = Some(jsoup_text(title));

    let cover_sel = parse_selector("div.post-inner img, div.entry-content img, article img")?;
    manga.thumbnail_url = doc.select(&cover_sel).next().map(|img| lazy_src(base, img));

    let description_sel = parse_selector("div.entry-content p, div.post-content p")?;
    manga.description = doc.select(&description_sel).next().map(jsoup_text);

    let tag_sel = parse_selector("a[rel=tag], .post-tags a, .tags-links a")?;
    let tags: Vec<String> = doc
        .select(&tag_sel)
        .map(jsoup_text)
        .filter(|tag| !tag.is_empty())
        .collect();
    if !tags.is_empty() {
        manga.genre = Some(tags.join(", "));
    }

    manga.status = 2;
    manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
    Ok(manga)
}

pub(crate) fn parse_page_list(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let item_sel = parse_selector(".pswp-gallery__item")?;
    let items: Vec<ElementRef<'_>> = doc.select(&item_sel).collect();
    if !items.is_empty() {
        return Ok(items
            .into_iter()
            .enumerate()
            .map(|(index, element)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(base, element, "data-pswp-src")),
                music_key: None,
            })
            .collect());
    }
    let img_sel = parse_selector("div.entry-content img")?;
    Ok(doc
        .select(&img_sel)
        .enumerate()
        .map(|(index, img)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(lazy_src(base, img)),
            music_key: None,
        })
        .collect())
}
