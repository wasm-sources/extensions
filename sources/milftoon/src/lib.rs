#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::to_markdown;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://milftoon.xxx";
const CDN_URL: &str = "https://fdc1.azhentai.com/";
const SOURCE_ID: i64 = 4_002_667_303_103_881_826;
const ROUTE_MARKER: &str = "window.__INITIAL_ROUTE_DATA__=";

const UNKNOWN: i32 = 0;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;

const fn one() -> i64 {
    1
}

const fn twenty_four() -> i64 {
    24
}

#[derive(Deserialize)]
struct RouteWrapper {
    data: ListData,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListData {
    #[serde(default)]
    items: Vec<ComicItem>,
    #[serde(default = "one")]
    page: i64,
    #[serde(default = "twenty_four")]
    page_size: i64,
    #[serde(default)]
    total: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ComicItem {
    slug: String,
    title: String,
    cover_path: Option<String>,
    author: Option<String>,
}

#[derive(Deserialize)]
struct DetailWrapper {
    data: DetailData,
    auxiliary: ComicDetail,
}

#[derive(Deserialize)]
struct PageWrapper {
    data: DetailData,
}

#[derive(Deserialize)]
struct DetailData {
    chapter: Option<ChapterDetail>,
    #[serde(default)]
    pages: Vec<PageDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ComicDetail {
    title: String,
    cover_path: Option<String>,
    synopsis_html: Option<String>,
    status: Option<String>,
    author: Option<String>,
    genres: Vec<Term>,
    tags: Vec<Term>,
    chapters: Vec<ChapterItem>,
}

#[derive(Deserialize)]
struct Term {
    name: String,
}

#[derive(Deserialize)]
struct ChapterDetail {
    slug: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterItem {
    slug: String,
    name: String,
    name_extend: Option<String>,
    published_at: Option<String>,
}

#[derive(Deserialize)]
struct PageDto {
    src: String,
}

pub struct Milftoon {
    info: SourceInfo,
    net: Net,
}

fn cdn(path: Option<&String>) -> Option<String> {
    path.map(|path| format!("{CDN_URL}{path}"))
}

fn parse_route_data<T: for<'de> Deserialize<'de>>(html: &str) -> Result<T, SourceError> {
    let not_found = || SourceError::Other("Route data not found".to_owned());
    let marker = html.find(ROUTE_MARKER).ok_or_else(not_found)?;
    let start = html[marker..]
        .find('{')
        .map(|index| marker + index)
        .ok_or_else(not_found)?;
    let mut depth: i32 = 0;
    let mut in_string = false;
    let mut escaped = false;
    let mut end = None;
    for (offset, character) in html[start..].char_indices() {
        let position = start + offset;
        if in_string && escaped {
            escaped = false;
            continue;
        }
        if in_string && character == '\\' {
            escaped = true;
            continue;
        }
        if in_string && character == '"' {
            in_string = false;
            continue;
        }
        if !in_string && character == '"' {
            in_string = true;
            continue;
        }
        if !in_string && character == '{' {
            depth += 1;
        }
        if !in_string && character == '}' {
            depth -= 1;
            if depth == 0 {
                end = Some(position + 1);
                break;
            }
        }
    }
    let end = end.ok_or_else(not_found)?;
    serde_json::from_str(&html[start..end]).map_err(|error| SourceError::Other(error.to_string()))
}

fn chapter_status(status: Option<&str>) -> i32 {
    match status {
        Some("ongoing") => ONGOING,
        Some("end") => COMPLETED,
        _ => UNKNOWN,
    }
}

fn chapter_name(chapter: &ChapterItem) -> String {
    std::iter::once(Some(chapter.name.as_str()))
        .chain([chapter.name_extend.as_deref()])
        .flatten()
        .filter(|part| !part.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

impl Milftoon {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Milftoon".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Milftoon ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn fetch_html(&self, url: &str) -> Result<String, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()).html())
    }

    async fn manga_list(&self, order_by: &str, page: i32) -> Result<MangasPage, SourceError> {
        let html = self
            .fetch_html(&format!(
                "{BASE_URL}/manga_list/all?orderby={order_by}&page={page}"
            ))
            .await?;
        parse_list(&html)
    }

    pub async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let mut segments = url.path_segments().into_iter().flatten();
        if segments.next() != Some("comics") {
            return Ok(None);
        }
        let Some(slug) = segments.next().filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/comics/{slug}"),
            ..SManga::default()
        };
        let update = self.manga_update(manga, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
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

fn parse_list(html: &str) -> Result<MangasPage, SourceError> {
    let data = parse_route_data::<RouteWrapper>(html)?.data;
    let mangas = data
        .items
        .iter()
        .map(|item| SManga {
            title: Some(item.title.clone()),
            author: item.author.clone(),
            url: format!("/comics/{}", item.slug),
            thumbnail_url: cdn(item.cover_path.as_ref()),
            ..SManga::default()
        })
        .collect();
    Ok(MangasPage {
        mangas,
        has_next_page: data.page * data.page_size < data.total,
    })
}

fn details_manga(details: &ComicDetail, manga_url: &str, base: &Url) -> SManga {
    let mut seen = std::collections::HashSet::new();
    let genre: Vec<&str> = details
        .genres
        .iter()
        .chain(details.tags.iter())
        .map(|term| term.name.as_str())
        .filter(|name| seen.insert(*name))
        .collect();
    let description = details
        .synopsis_html
        .as_deref()
        .map(|html| {
            let fragment = Html::parse_fragment(html);
            to_markdown(fragment.root_element(), Some(base), false)
        })
        .filter(|markdown| !markdown.is_empty());
    SManga {
        url: manga_url.to_owned(),
        title: Some(details.title.clone()),
        author: details.author.clone(),
        description,
        genre: (!genre.is_empty()).then(|| genre.join(", ")),
        status: chapter_status(details.status.as_deref()),
        thumbnail_url: cdn(details.cover_path.as_ref()),
        initialized: true,
        ..SManga::default()
    }
}

fn chapter_list(details: &ComicDetail, data: &DetailData, manga_url: &str) -> Vec<SChapter> {
    let landing = data.chapter.as_ref().map(|chapter| chapter.slug.as_str());
    let mut chapters: Vec<SChapter> = details
        .chapters
        .iter()
        .map(|chapter| SChapter {
            name: chapter_name(chapter),
            url: if Some(chapter.slug.as_str()) == landing {
                manga_url.to_owned()
            } else {
                format!("{manga_url}/{}", chapter.slug)
            },
            date_upload: chapter
                .published_at
                .as_deref()
                .and_then(|date| DateTime::parse_from_rfc3339(date).ok())
                .map_or(0, |date| date.timestamp_millis()),
            ..SChapter::default()
        })
        .collect();
    chapters.reverse();
    chapters
}

#[async_trait]
impl Source for Milftoon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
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
        self.manga_list("views", page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list("latest", page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            return self.latest(page).await;
        }
        let html = self
            .fetch_html(&format!(
                "{BASE_URL}/search_result?keyword={query}&page={page}"
            ))
            .await?;
        parse_list(&html)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let html = self.fetch_html(&format!("{BASE_URL}{}", manga.url)).await?;
        let route: DetailWrapper = parse_route_data(&html)?;
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        Ok(MangaUpdate {
            manga: details_manga(&route.auxiliary, &manga.url, &base),
            chapters: chapter_list(&route.auxiliary, &route.data, &manga.url),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let html = self
            .fetch_html(&format!("{BASE_URL}{}", chapter.url))
            .await?;
        let route: PageWrapper = parse_route_data(&html)?;
        Ok(route
            .data
            .pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.src.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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

    fn term(name: &str) -> Term {
        Term {
            name: name.to_owned(),
        }
    }

    #[test]
    fn route_data_is_read_between_matching_braces() {
        let html = r#"<script>window.__INITIAL_ROUTE_DATA__={"data":{"items":[{"slug":"a","title":"A"}],"page":1,"pageSize":24,"total":25}}</script>"#;
        let page = parse_list(html).unwrap();
        assert_eq!(page.mangas.len(), 1);
        assert_eq!(page.mangas.first().unwrap().url, "/comics/a");
        assert!(page.has_next_page);
    }

    #[test]
    fn missing_route_data_is_an_error() {
        assert!(parse_list("<html></html>").is_err());
    }

    #[test]
    fn genres_and_tags_are_distinct_and_joined() {
        let details = ComicDetail {
            title: "T".to_owned(),
            cover_path: None,
            synopsis_html: Some("<p>Party time</p>".to_owned()),
            status: Some("end".to_owned()),
            author: Some("Milftoon".to_owned()),
            genres: vec![term("Incest"), term("Milfs")],
            tags: vec![term("Milfs"), term("Porn")],
            chapters: Vec::new(),
        };
        let base = Url::parse(BASE_URL).unwrap();
        let manga = details_manga(&details, "/comics/t", &base);
        assert_eq!(manga.genre.as_deref(), Some("Incest, Milfs, Porn"));
        assert_eq!(manga.description.as_deref(), Some("Party time"));
        assert_eq!(manga.status, COMPLETED);
    }

    #[test]
    fn the_landing_chapter_keeps_the_bare_comic_url() {
        let details = ComicDetail {
            title: "T".to_owned(),
            cover_path: None,
            synopsis_html: None,
            status: None,
            author: None,
            genres: Vec::new(),
            tags: Vec::new(),
            chapters: vec![
                ChapterItem {
                    slug: "chapter-1".to_owned(),
                    name: "Chapter 1".to_owned(),
                    name_extend: Some(String::new()),
                    published_at: None,
                },
                ChapterItem {
                    slug: "chapter-2".to_owned(),
                    name: "Chapter 2".to_owned(),
                    name_extend: Some("Extra".to_owned()),
                    published_at: None,
                },
            ],
        };
        let data = DetailData {
            chapter: Some(ChapterDetail {
                slug: "chapter-1".to_owned(),
            }),
            pages: Vec::new(),
        };
        let chapters = chapter_list(&details, &data, "/comics/t");
        assert_eq!(chapters.first().unwrap().url, "/comics/t/chapter-2");
        assert_eq!(chapters.first().unwrap().name, "Chapter 2 Extra");
        assert_eq!(chapters.get(1).unwrap().url, "/comics/t");
        assert_eq!(chapters.get(1).unwrap().name, "Chapter 1");
    }
}
