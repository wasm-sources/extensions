mod dto;
mod filters;
mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{NaiveDateTime, TimeZone, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::{Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{DETAILS_FIELDS, LIST_FIELDS, PostContentDto, PostDetailsDto, PostDto};
use crate::filters::{LANGUAGES, filters};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://baramangaonline.com";
const PER_PAGE: i32 = 24;
const EXCLUDED_CATEGORIES: &[i32] = &[115, 146, 345];

pub struct BaraMangaOnline {
    info: SourceInfo,
    net: Net,
}

impl BaraMangaOnline {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 4_820_009_787_408_102_796,
                name: "Bara Manga Online".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Bara Manga Online ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_posts(&self, page: i32, extra: &str) -> Result<MangasPage, SourceError> {
        let excluded = EXCLUDED_CATEGORIES
            .iter()
            .map(i32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let url = format!(
            "{BASE_URL}/wp-json/wp/v2/posts?per_page={PER_PAGE}&page={page}&categories_exclude={}&_fields={}{extra}",
            encode_query(&excluded),
            encode_query(LIST_FIELDS)
        );
        let response = self.net.send(Request::get(url)).await?.success()?;
        let total_pages = header_value(&response, "X-WP-TotalPages")
            .ok_or_else(|| SourceError::Other("missing X-WP-TotalPages".to_owned()))?
            .trim()
            .parse::<i32>()
            .map_err(|error| SourceError::Other(format!("invalid X-WP-TotalPages: {error}")))?;
        let posts: Vec<PostDto> = parse_json(&response.text())?;
        Ok(MangasPage {
            mangas: posts.iter().map(PostDto::to_s_manga).collect(),
            has_next_page: page < total_pages,
        })
    }

    fn details_url(id: &str) -> String {
        format!(
            "{BASE_URL}/wp-json/wp/v2/posts/{id}?_embed={}&_fields={}",
            encode_query("wp:term"),
            encode_query(DETAILS_FIELDS)
        )
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn parse_json<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, SourceError> {
    serde_json::from_str(text).map_err(|error| SourceError::Other(format!("invalid JSON: {error}")))
}

fn header_value<'a>(response: &'a Response, name: &str) -> Option<&'a str> {
    response
        .headers
        .iter()
        .find(|(header, _)| header.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from(b"0123456789ABCDEF"[usize::from(byte >> 4)]));
            out.push(char::from(b"0123456789ABCDEF"[usize::from(byte & 0x0f)]));
        }
    }
    out
}

fn filter_id(change: Option<&FilterChange>, table: &[(&str, i32)]) -> Option<i32> {
    let state = change
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0);
    if state == 0 {
        return None;
    }
    table.get(state - 1).map(|(_, id)| *id)
}

fn search_extra(query: &str, changes: &[FilterChange]) -> String {
    let mut extra = String::new();
    if !query.trim().is_empty() {
        extra.push_str("&search=");
        extra.push_str(&encode_query(query.trim()));
    }
    let categories: Vec<i32> = [
        filter_id(
            changes.iter().find(|change| change.position == 0),
            LANGUAGES,
        ),
        filter_id(
            changes.iter().find(|change| change.position == 1),
            crate::dto::TYPES,
        ),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !categories.is_empty() {
        let terms = categories
            .iter()
            .map(i32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        extra.push_str("&categories%5Bterms%5D=");
        extra.push_str(&encode_query(&terms));
        extra.push_str("&categories%5Boperator%5D=AND");
    }
    extra
}

fn parse_date(raw: &str) -> i64 {
    NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%.f")
        .map_or(0, |date| Utc.from_utc_datetime(&date).timestamp_millis())
}

fn parse_pages(text: &str) -> Result<Vec<Page>, SourceError> {
    let content: PostContentDto = parse_json(text)?;
    let document = Html::parse_document(content.content.rendered());
    let base = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    let selector = Selector::parse("img")
        .map_err(|error| SourceError::Other(format!("invalid selector img: {error}")))?;
    Ok(document
        .select(&selector)
        .enumerate()
        .map(|(index, image)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(resolve_src(&base, image.attr("src").unwrap_or(""))),
            music_key: None,
        })
        .collect())
}

fn resolve_src(base: &Url, value: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        return String::new();
    }
    if Url::parse(value).is_ok() {
        return value.to_owned();
    }
    if let Some(rest) = value.strip_prefix("//") {
        return format!("{}://{rest}", base.scheme());
    }
    let Some(joined) = base.join(value).ok().map(Into::<String>::into) else {
        return String::new();
    };
    if value.is_ascii() {
        return joined;
    }
    percent_encoding::percent_decode_str(&joined)
        .decode_utf8_lossy()
        .into_owned()
}

#[async_trait]
impl Source for BaraMangaOnline {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_posts(page, "").await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.get_posts(page, &search_extra(query, changes)).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::details_url(&manga.url)))
            .await?
            .success()?;
        let post: PostDetailsDto = parse_json(&response.text())?;
        let mut details = post.to_s_manga();
        details.initialized = true;
        let chapter = SChapter {
            url: post.to_s_manga().url,
            name: "Chapter".to_owned(),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: parse_date(post.date_gmt()),
            memo: Map::new(),
            ..Default::default()
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/?p={}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/?p={}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!(
                "{BASE_URL}/wp-json/wp/v2/posts/{}?_fields=content",
                chapter.url
            )))
            .await?
            .success()?;
        parse_pages(&response.text())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("page has no image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _ = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_search_url_with_categories() {
        assert_eq!(
            search_extra(
                " love ",
                &[
                    FilterChange {
                        position: 0,
                        select_state: Some(2),
                        ..FilterChange::default()
                    },
                    FilterChange {
                        position: 1,
                        select_state: Some(3),
                        ..FilterChange::default()
                    },
                ]
            ),
            "&search=love&categories%5Bterms%5D=3%2C300&categories%5Boperator%5D=AND"
        );
    }

    #[test]
    fn ignores_all_category_filters() {
        assert_eq!(search_extra("", &[]), "");
    }

    #[test]
    fn parses_wordpress_dates_as_utc() {
        assert_eq!(parse_date("2026-12-05T04:52:06"), 1_796_446_326_000);
        assert_eq!(parse_date("not a date"), 0);
    }
}
