use std::sync::LazyLock;

use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use scraper::Html;
use serde_json::Map;
use url::Url;

use crate::html::{abs_url, jsoup_text, parse_selector, strip_domain};

static BACKGROUND_IMAGE_RE: LazyLock<Option<regex::Regex>> =
    LazyLock::new(|| regex::Regex::new(r"url\((.+?)\)").ok());
static DATE_PUBLISHED_RE: LazyLock<Option<regex::Regex>> =
    LazyLock::new(|| regex::Regex::new(r#""datePublished":"([^"]+)""#).ok());

pub(crate) fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_sel = parse_selector("div.thumb > a[href][title]")?;
    let image_sel = parse_selector(".image")?;
    let host = base.host_str().unwrap_or("");
    let mut mangas = Vec::new();
    for anchor in doc.select(&item_sel) {
        let href = abs_url(base, anchor, "href");
        let matches_host = Url::parse(&href)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .is_some_and(|url_host| url_host == host);
        if !matches_host {
            continue;
        }
        let thumbnail_url = anchor.select(&image_sel).next().and_then(|image| {
            let style = image.attr("style").unwrap_or("");
            BACKGROUND_IMAGE_RE
                .as_ref()
                .and_then(|re| re.captures(style))
                .and_then(|caps| caps.get(1))
                .map(|group| group.as_str().to_owned())
        });
        mangas.push(SManga {
            url: strip_domain(&href),
            title: Some(anchor.attr("title").unwrap_or("").to_owned()),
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
    let next_sel = parse_selector("a.next.page-numbers")?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

pub(crate) fn parse_details(doc: &Html, url: String) -> Result<SManga, SourceError> {
    let article_sel = parse_selector("#cn-article")?;
    let article = doc
        .select(&article_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing article".to_owned()))?;
    let title_sel = parse_selector("h1")?;
    let title = article
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing article title".to_owned()))?;
    let og_sel = parse_selector(r#"meta[property="og:image"]"#)?;
    let thumbnail_url = doc
        .select(&og_sel)
        .next()
        .and_then(|meta| meta.attr("content").map(str::to_owned));
    let category_sel = parse_selector(".category a")?;
    let genres: Vec<String> = article.select(&category_sel).map(jsoup_text).collect();
    let description_sel = parse_selector(".description > p")?;
    let description = article.select(&description_sel).next().map(jsoup_text);
    Ok(SManga {
        url,
        title: Some(jsoup_text(title)),
        artist: None,
        author: None,
        description,
        genre: Some(genres.join(", ")),
        status: 2,
        thumbnail_url,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) fn parse_chapter_date(doc: &Html) -> i64 {
    let Ok(sel) = parse_selector("script.yoast-schema-graph") else {
        return 0;
    };
    let data = doc
        .select(&sel)
        .next()
        .map_or_default(|script| script.text().collect::<String>());
    DATE_PUBLISHED_RE
        .as_ref()
        .and_then(|re| re.captures(&data))
        .and_then(|caps| caps.get(1))
        .map(|group| group.as_str())
        .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
        .map_or(0, |date| date.timestamp_millis())
}

pub(crate) fn parse_page_list(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let img_sel = parse_selector("#cn-article .description .gallery img")?;
    Ok(doc
        .select(&img_sel)
        .enumerate()
        .map(|(index, img)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_url(base, img, "src")),
            music_key: None,
        })
        .collect())
}

pub(crate) fn chapter_of(manga: &SManga, date_upload: i64) -> SChapter {
    SChapter {
        url: manga.url.clone(),
        name: "Capítulo único".to_owned(),
        chapter_number: -1.0,
        scanlator: None,
        date_upload,
        memo: Map::new(),
        ..Default::default()
    }
}
