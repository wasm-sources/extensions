#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod nextjs;

use std::sync::Arc;

use async_trait::async_trait;
use dto::{ComicDto, ComicListDto, ComicPageDto};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://8muses.xxx";
const SOURCE_ID: i64 = 2_505_371_998_253_764_970;

pub struct EightMusesXxx {
    info: SourceInfo,
    net: Net,
}

fn is_comic_list(value: &Value) -> bool {
    value.get("items").is_some()
}

fn is_comic_page(value: &Value) -> bool {
    value.get("comic").is_some()
}

impl EightMusesXxx {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "8Muses (unoriginal)".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("8Muses (unoriginal) ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn base() -> Result<Url, SourceError> {
        Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url {BASE_URL}: {error}")))
    }

    fn list_url(path: &str, page: i32) -> Result<String, SourceError> {
        let mut url = Self::base()?;
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("base url cannot hold segments".to_owned()))?;
            segments.extend(path.split('/'));
            if page > 1 {
                segments.extend(["page", &page.to_string()]);
            }
        }
        Ok(url.into())
    }

    fn search_url(query: &str, page: i32) -> Result<String, SourceError> {
        let mut url = Self::base()?;
        if page > 1 {
            url.path_segments_mut()
                .map_err(|()| SourceError::Other("base url cannot hold segments".to_owned()))?
                .extend(["page", &page.to_string()]);
        }
        url.query_pairs_mut().append_pair("s", query);
        Ok(url.into())
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/comics/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/comics/{}", chapter.url)
    }

    fn rsc_url(url: &str) -> String {
        if url.contains('?') {
            format!("{url}&_rsc")
        } else {
            format!("{url}?_rsc")
        }
    }

    async fn get_comic_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let body = response.text();
        let doc = Html::parse_document(&body);
        let mangas = nextjs::extract_nextjs_html(&body, &is_comic_list)?
            .and_then(|value| serde_json::from_value::<ComicListDto>(value).ok())
            .map_or_else(Vec::new, |list| {
                list.items.iter().map(ComicDto::to_manga).collect()
            });
        let has_next_page = doc.select(&parse_selector()?).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn get_comic_page(&self, url: String) -> Result<ComicPageDto, SourceError> {
        let request = Request::get(Self::rsc_url(&url)).header("RSC", "1");
        let response = self.net.send(request).await?.success()?;
        let content_type = response
            .header("content-type")
            .unwrap_or_default()
            .to_owned();
        let body = response.text();
        let found = nextjs::extract_nextjs_response(&content_type, &body, &is_comic_page)?;
        found
            .and_then(|value| serde_json::from_value::<ComicPageDto>(value).ok())
            .ok_or_else(|| SourceError::Other("missing comic page payload".to_owned()))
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

fn parse_selector() -> Result<scraper::Selector, SourceError> {
    scraper::Selector::parse(
        "nav.pagination a.pagination-direction[aria-disabled=false]:last-child",
    )
    .map_err(|error| SourceError::Other(format!("invalid selector: {error}")))
}

#[async_trait]
impl Source for EightMusesXxx {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        }])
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
        self.get_comic_list(Self::list_url("comics", page)?).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            return self.get_comic_list(Self::list_url("comics", page)?).await;
        }
        self.get_comic_list(Self::search_url(query.trim(), page)?)
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let comic = self.get_comic_page(Self::manga_url(&manga)).await?.comic;
        let mut details = comic.to_manga();
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: comic.to_chapters(),
            related: None,
        })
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
        let comic = self.get_comic_page(Self::chapter_url(chapter)).await?.comic;
        Ok(comic
            .pages
            .iter()
            .filter(|page| page.label == "page")
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.image_url.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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

    #[test]
    fn list_urls_add_the_page_segment_above_the_first() {
        assert_eq!(
            EightMusesXxx::list_url("comics", 1).unwrap(),
            "https://8muses.xxx/comics"
        );
        assert_eq!(
            EightMusesXxx::list_url("comics", 2).unwrap(),
            "https://8muses.xxx/comics/page/2"
        );
        assert_eq!(
            EightMusesXxx::list_url("category/some-slug", 1).unwrap(),
            "https://8muses.xxx/category/some-slug"
        );
    }

    #[test]
    fn search_urls_carry_the_query_and_page() {
        assert_eq!(
            EightMusesXxx::search_url("love", 1).unwrap(),
            "https://8muses.xxx/?s=love"
        );
        assert_eq!(
            EightMusesXxx::search_url("love", 2).unwrap(),
            "https://8muses.xxx/page/2?s=love"
        );
    }

    #[test]
    fn rsc_urls_get_an_empty_parameter() {
        assert_eq!(
            EightMusesXxx::rsc_url("https://8muses.xxx/comics/adopted"),
            "https://8muses.xxx/comics/adopted?_rsc"
        );
        assert_eq!(
            EightMusesXxx::rsc_url("https://8muses.xxx/comics/adopted?s=1"),
            "https://8muses.xxx/comics/adopted?s=1&_rsc"
        );
    }

    #[test]
    fn comics_become_mangas_and_reversed_chapters() {
        let comic: ComicDto = serde_json::from_value(serde_json::json!({
            "slug": "adopted",
            "name": "Adopted",
            "categories": ["sex comics", "porn comics"],
            "page_count": 11,
            "pages": [
                {"label": "cover", "image_url": "https://img/cover.jpg"},
                {"label": "page", "image_url": "https://img/1.jpg"}
            ],
            "chapters": [
                {"slug": "issue-1", "name": "Issue 1"},
                {"slug": "issue-2", "name": "Issue 2"}
            ]
        }))
        .unwrap();
        let manga = comic.to_manga();
        assert_eq!(manga.url, "adopted");
        assert_eq!(manga.title.as_deref(), Some("Adopted"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://img/cover.jpg")
        );
        assert_eq!(manga.genres, ["sex comics", "porn comics"]);
        assert_eq!(manga.description, None);
        assert_eq!(
            manga.extra_info.first().map(|f| f.value.as_str()),
            Some("11")
        );
        let chapters = comic.to_chapters();
        assert_eq!(chapters.first().unwrap().url, "adopted/issue-2");
        assert_eq!(chapters.first().unwrap().name, "Issue 2");
        assert_eq!(chapters.get(1).unwrap().url, "adopted/issue-1");
    }
}
