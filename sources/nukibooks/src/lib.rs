mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::Builder;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://nukibooks.com";
const NAME: &str = "ヌキブックス";
const SOURCE_ID: i64 = 5_179_763_109_109_786_309;
const PAGE_SELECTOR: &str = ".article-page-list > img";
const DETAIL_ROWS: &[&str] = &["作者", "サークル", "内容"];
const LIST_TYPES: &[&str] = &[
    "categories",
    "tags",
    "artists",
    "groups",
    "parodies",
    "characters",
];
const ARTICLE_LISTS: &[&str] = &["rank", "trend", "search"];

const LISTS: &[(&str, &str); 6] = &[
    ("人気 TOP100", "articles/rank"),
    ("トレンド TOP100", "articles/trend"),
    ("エロ漫画", "categories/4"),
    ("エロ同人誌", "categories/2"),
    ("アーティストCG", "categories/1"),
    ("画像集", "categories/6"),
];

pub struct NukiBooks {
    info: SourceInfo,
    net: Net,
}

impl NukiBooks {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((document, base))
    }

    async fn gallery_list(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        let mut page_url = url.clone();
        if page > 1 {
            page_url
                .query_pairs_mut()
                .append_pair("page", &page.to_string());
        }
        let (document, base) = self.get_doc(page_url.as_str()).await?;
        let item_selector = selector(".gallery-list > a.gallery-item")?;
        let next_selector = selector("a.next")?;
        let mut mangas = Vec::new();
        for item in document.select(&item_selector) {
            mangas.push(to_smanga(item, &base)?);
        }
        Ok(MangasPage {
            mangas,
            has_next_page: document.select(&next_selector).next().is_some(),
        })
    }

    async fn fetch_details(&self, manga: SManga) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        let tags = detail_tags(&document)?;
        let page_selector = selector(PAGE_SELECTOR)?;
        let pages: Vec<ElementRef<'_>> = document.select(&page_selector).collect();
        let title_selector = selector("h1.detail-ttl")?;
        let title = document
            .select(&title_selector)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing detail title".to_owned()))?;
        let mut description = Builder::new();
        description.info(&[format!("{}ページ", pages.len())]);
        for (label, names) in &tags {
            if !DETAIL_ROWS.contains(&label.as_str()) {
                description.field(label, names);
            }
        }
        let thumbnail_url = manga
            .thumbnail_url
            .clone()
            .or_else(|| pages.first().map(|image| abs_url(&base, *image, "src")));
        let details = SManga {
            url: manga.url.clone(),
            title: Some(title),
            artist: tag_names(&tags, "作者"),
            author: tag_names(&tags, "サークル").or_else(|| tag_names(&tags, "作者")),
            description: description.build(),
            genre: tag_names(&tags, "内容"),
            status: 2,
            thumbnail_url,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        };
        let chapter = SChapter {
            url: manga.url,
            name: "Chapter".to_owned(),
            ..SChapter::default()
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
            related: None,
        })
    }

    pub async fn mangas_by_url(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        if url.host_str() != Some(HOST) {
            return Ok(empty_page());
        }
        let segments = path_segments(url);
        let is_list = segments.len() == 2
            && (is_numeric_list(
                segments.first().ok_or(SourceError::NotFound)?,
                segments.get(1).ok_or(SourceError::NotFound)?,
            ) || (*segments.first().ok_or(SourceError::NotFound)? == "articles"
                && ARTICLE_LISTS
                    .contains(&segments.get(1).ok_or(SourceError::NotFound)?.as_str())));
        if !is_list {
            return Ok(empty_page());
        }
        let first_page = query_page(url);
        self.gallery_list(&without_page_query(url), first_page + page - 1)
            .await
    }

    pub async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some(HOST) {
            return Ok(None);
        }
        let segments = path_segments(url);
        if segments.len() != 2
            || *segments.first().ok_or(SourceError::NotFound)? != "articles"
            || !segments
                .get(1)
                .ok_or(SourceError::NotFound)?
                .chars()
                .all(|ch| ch.is_ascii_digit())
        {
            return Ok(None);
        }
        let manga = SManga {
            url: format!(
                "/articles/{}",
                *segments.get(1).ok_or(SourceError::NotFound)?
            ),
            ..SManga::default()
        };
        let update = self.fetch_details(manga).await?;
        Ok(Some(update.manga))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    fn list_url(path: &str) -> Result<Url, SourceError> {
        Url::parse(&format!("{BASE_URL}/{path}"))
            .map_err(|error| SourceError::Other(format!("invalid list url {path}: {error}")))
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

fn to_smanga(item: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let title_selector = selector(".gallery-item-ttl")?;
    let image_selector = selector("img")?;
    let title = item
        .select(&title_selector)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing gallery title".to_owned()))?;
    let thumbnail_url = item
        .select(&image_selector)
        .next()
        .map(|image| abs_url(base, image, "src"));
    Ok(SManga {
        url: strip_domain(&abs_url(base, item, "href")),
        title: Some(title),
        thumbnail_url,
        ..SManga::default()
    })
}

fn detail_tags(document: &Html) -> Result<Vec<(String, Vec<String>)>, SourceError> {
    let row_selector = selector(".detail-tags")?;
    let label_selector = selector(".tag-ttl")?;
    let tag_selector = selector("a.tag")?;
    let mut tags = Vec::new();
    for row in document.select(&row_selector) {
        let label = row
            .select(&label_selector)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing tag label".to_owned()))?;
        let names = row.select(&tag_selector).map(jsoup_text).collect();
        tags.push((label, names));
    }
    Ok(tags)
}

fn tag_names(tags: &[(String, Vec<String>)], label: &str) -> Option<String> {
    tags.iter()
        .find(|(row_label, _)| row_label == label)
        .map(|(_, names)| names.join(", "))
        .filter(|names| !names.is_empty())
}

fn list_path(index: usize) -> &'static str {
    LISTS.get(index).map_or(LISTS[0].1, |(_, path)| *path)
}

fn is_numeric_list(kind: &str, id: &str) -> bool {
    LIST_TYPES.contains(&kind) && id.chars().all(|ch| ch.is_ascii_digit())
}
#[async_trait]
impl Source for NukiBooks {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "A text search leaves the list out".to_owned(),
            },
            Filter::Select {
                name: "List".to_owned(),
                values: LISTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
        ])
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
        self.gallery_list(&Self::list_url("articles/rank")?, page)
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.gallery_list(&Self::list_url("categories/4")?, page)
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = if query.trim().is_empty() {
            let selected = filters
                .iter()
                .find(|change| change.position == 1)
                .and_then(|change| change.select_state)
                .and_then(|state| usize::try_from(state).ok())
                .unwrap_or(0);
            Self::list_url(list_path(selected))?
        } else {
            let mut url = Self::list_url("articles/search")?;
            url.query_pairs_mut().append_pair("keyword", query.trim());
            url
        };
        self.gallery_list(&url, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_details(manga).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self.get_doc(&Self::chapter_url(chapter)).await?;
        let page_selector = selector(PAGE_SELECTOR)?;
        Ok(document
            .select(&page_selector)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "src")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

const HOST: &str = "nukibooks.com";

fn empty_page() -> MangasPage {
    MangasPage {
        mangas: Vec::new(),
        has_next_page: false,
    }
}

fn path_segments(url: &Url) -> Vec<String> {
    url.path_segments().map_or_default(|segments| {
        segments
            .filter(|segment| !segment.is_empty())
            .map(str::to_owned)
            .collect()
    })
}

fn query_page(url: &Url) -> i32 {
    url.query_pairs()
        .find(|(key, _)| key == "page")
        .and_then(|(_, value)| value.parse::<i32>().ok())
        .unwrap_or(1)
}

fn without_page_query(url: &Url) -> Url {
    let mut cleaned = url.clone();
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| key != "page")
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    cleaned.set_query(None);
    if !pairs.is_empty() {
        let mut query = cleaned.query_pairs_mut();
        for (key, value) in pairs {
            query.append_pair(&key, &value);
        }
    }
    cleaned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_urls_have_no_trailing_slash() {
        assert_eq!(
            NukiBooks::list_url("articles/rank").unwrap().as_str(),
            "https://nukibooks.com/articles/rank"
        );
    }

    #[test]
    fn page_query_is_dropped_before_drilling() {
        let url = Url::parse("https://nukibooks.com/categories/4?page=3&foo=bar").unwrap();
        assert_eq!(
            without_page_query(&url).as_str(),
            "https://nukibooks.com/categories/4?foo=bar"
        );
        assert_eq!(query_page(&url), 3);
    }

    #[test]
    fn list_paths_follow_the_filter_order() {
        assert_eq!(list_path(0), "articles/rank");
        assert_eq!(list_path(2), "categories/4");
        assert_eq!(list_path(99), "articles/rank");
    }
}
