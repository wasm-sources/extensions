use std::sync::LazyLock;

use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError};
use regex::Regex;
use scraper::Html;
use serde_json::Map;
use url::Url;

use crate::html::{abs_url, elements_text, jsoup_text, parse_selector, strip_domain};

static DESCRIPTION_PREFIX_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r":.*").ok());

const NEXT_PAGE: &str = "ul.ne-pe li.next:not(.disabled)";

pub(crate) fn parse_manga_list(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let preview = parse_selector("div.preview")?;
    let name = parse_selector("div.name")?;
    let anchor = parse_selector("a")?;
    let image = parse_selector("img")?;
    let mut mangas = Vec::new();
    for element in document.select(&preview) {
        if element.select(&name).next().is_none() {
            continue;
        }
        let mut manga = SManga::default();
        if let Some(link) = element
            .select(&anchor)
            .find(|link| link.select(&image).next().is_some())
        {
            manga.url = strip_domain(&abs_url(base, link, "href"));
            manga.title = Some(jsoup_text(link));
            manga.thumbnail_url = link
                .select(&image)
                .next()
                .map(|img| abs_url(base, img, "src"));
        }
        mangas.push(manga);
    }
    let next = parse_selector(NEXT_PAGE)?;
    Ok(MangasPage {
        mangas,
        has_next_page: document.select(&next).next().is_some(),
    })
}

pub(crate) fn parse_manga_update(
    document: &Html,
    base: &Url,
    response_url: &str,
    mut manga: SManga,
    now_ms: i64,
) -> Result<(SManga, SChapter), SourceError> {
    let cover = parse_selector("div.grid div.image img")?;
    manga.thumbnail_url = document
        .select(&cover)
        .next()
        .map(|image| full_size_image(base, image));
    manga.description = Some(description(document)?);
    manga.initialized = true;

    let chapter = SChapter {
        url: strip_domain(response_url),
        name: "Chapter".to_owned(),
        chapter_number: -1.0,
        scanlator: None,
        date_upload: uploaded_at(document, now_ms)?,
        memo: Map::new(),
        ..Default::default()
    };
    Ok((manga, chapter))
}

pub(crate) fn parse_pages(document: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let image = parse_selector("div.grid div.image img")?;
    Ok(document
        .select(&image)
        .enumerate()
        .map(|(index, element)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(full_size_image(base, element)),
            music_key: None,
        })
        .collect())
}

fn full_size_image(base: &Url, image: scraper::ElementRef<'_>) -> String {
    abs_url(base, image, "src").replace("thumb300_", "")
}

fn description(document: &Html) -> Result<String, SourceError> {
    let list = parse_selector("div.links ul")?;
    let span = parse_selector("span")?;
    let anchor = parse_selector("a")?;
    let parts = document
        .select(&list)
        .map(|element| {
            let prefix = elements_text(element.select(&span));
            let prefix = DESCRIPTION_PREFIX_RE.as_ref().map_or_else(
                || prefix.clone(),
                |regex| regex.replace_all(&prefix, ": ").into_owned(),
            );
            let links = element
                .select(&anchor)
                .map(jsoup_text)
                .collect::<Vec<_>>()
                .join(", ");
            format!("{prefix}{links}")
        })
        .collect::<Vec<_>>();
    Ok(parts.join("\n"))
}

fn uploaded_at(document: &Html, now_ms: i64) -> Result<i64, SourceError> {
    let item = parse_selector("div.info > div.meta li")?;
    let days = document
        .select(&item)
        .map(jsoup_text)
        .find(|text| text.to_lowercase().contains("days ago"))
        .and_then(|text| text.split(' ').next()?.parse::<i64>().ok());
    Ok(days.map_or(0, |days| {
        now_ms.saturating_sub(days.saturating_mul(86_400_000))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://eggporncomics.com/comics/1/one-hurricane").expect("url")
    }

    #[test]
    fn only_previews_with_a_name_are_listed() {
        let html = r#"<div class="preview"><ins class="ad"></ins></div>
            <div class="preview"><a href="/comics/1/one-hurricane"><div class="image">
            <img src="/images/postImg/1/thumb300_1.jpg"></div><div class="name">ONE-HURRICANE</div></a></div>
            <ul class="ne-pe"><li class="next"><a href="?page=2">2</a></li></ul>"#;
        let document = Html::parse_document(html);
        let page = parse_manga_list(&document, &base()).expect("list");
        assert_eq!(page.mangas.len(), 1);
        assert!(page.has_next_page);
        let manga = page.mangas.first().expect("manga");
        assert_eq!(manga.url, "/comics/1/one-hurricane");
        assert_eq!(manga.title.as_deref(), Some("ONE-HURRICANE"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://eggporncomics.com/images/postImg/1/thumb300_1.jpg")
        );
    }

    #[test]
    fn images_drop_the_thumbnail_prefix() {
        let html = r#"<div class="grid"><div class="image"><img src="/images/postImg/1/thumb300_1.jpg"></div></div>"#;
        let document = Html::parse_document(html);
        let pages = parse_pages(&document, &base()).expect("pages");
        assert_eq!(
            pages.first().and_then(|page| page.image_url.as_deref()),
            Some("https://eggporncomics.com/images/postImg/1/1.jpg")
        );
    }

    #[test]
    fn days_ago_uses_the_injected_clock() {
        let html =
            r#"<div class="info"><div class="meta"><ul><li>2840 days ago</li></ul></div></div>"#;
        let document = Html::parse_document(html);
        assert_eq!(
            uploaded_at(&document, 1_796_572_490_122).expect("date"),
            1_551_196_490_122
        );
    }
}
