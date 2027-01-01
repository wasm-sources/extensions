mod dto;
mod parse;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{CategoryDto, PostDto, PostLinkDto, details_from_category};
use crate::parse::{decoded_segments, document_base, parse_manga_list, parse_pages};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manga-d.com";
const MANGA_LIST_NAME: &str = "รายชื่อมังงะ";

pub struct MangaD {
    info: SourceInfo,
    net: Net,
}

impl MangaD {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 6_245_266_023_917_302_493,
                name: "MANGA-D".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MANGA-D ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url, Response), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = document_base(&doc, &response.url)?;
        Ok((doc, base, response))
    }

    fn manga_list_url() -> String {
        Url::parse(&format!("{BASE_URL}/{MANGA_LIST_NAME}/"))
            .map_or_else(|_| format!("{BASE_URL}/{MANGA_LIST_NAME}/"), Into::into)
    }

    async fn get_manga_list(&self) -> Result<Vec<SManga>, SourceError> {
        let (doc, base, _) = self.get_document(Self::manga_list_url()).await?;
        parse_manga_list(&doc, &base)
    }

    fn api_url(path: &str) -> String {
        Url::parse(&format!("{BASE_URL}/wp-json/wp/v2/{path}"))
            .map_or_else(|_| format!("{BASE_URL}/wp-json/wp/v2/{path}"), Into::into)
    }

    fn category_slug(manga: &SManga) -> Option<String> {
        let url = Url::parse(&format!("{BASE_URL}{}", manga.url)).ok()?;
        url.path_segments().and_then(|segments| {
            segments
                .rev()
                .find(|segment| !segment.is_empty())
                .map(str::to_owned)
        })
    }

    async fn fetch_category(&self, manga: &SManga) -> Result<CategoryDto, SourceError> {
        let slug = Self::category_slug(manga)
            .ok_or_else(|| SourceError::Other("manga URL has no slug".to_owned()))?;
        let url = format!(
            "{}?slug={slug}&_fields=id%2Cname%2Cdescription",
            Self::api_url("categories")
        );
        let response = self.net.send(Request::get(url)).await?.success()?;
        let categories: Vec<CategoryDto> = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid category JSON: {error}")))?;
        categories.into_iter().next().ok_or_else(|| {
            SourceError::Other("java.util.NoSuchElementException: List is empty.".to_owned())
        })
    }

    async fn fetch_chapters(&self, category_id: i64) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = Vec::new();
        let mut page = 1_u32;
        loop {
            let url = format!(
                "{}?categories={category_id}&per_page=100&page={page}&_fields=date_gmt%2Ctitle%2Clink",
                Self::api_url("posts")
            );
            let response = self.net.send(Request::get(url)).await?.success()?;
            let total_pages = response
                .headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("x-wp-totalpages"))
                .and_then(|(_, value)| value.parse::<u32>().ok())
                .unwrap_or(1);
            let posts: Vec<PostDto> = serde_json::from_str(&response.text())
                .map_err(|error| SourceError::Other(format!("invalid post JSON: {error}")))?;
            chapters.extend(posts.iter().map(PostDto::to_s_chapter));
            page += 1;
            if page > total_pages {
                break;
            }
        }
        Ok(chapters)
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let host = url.host_str().unwrap_or_default();
        if host.strip_prefix("www.").unwrap_or(host) != "manga-d.com" {
            return Ok(None);
        }
        let segments = decoded_segments(url);
        let index = match (
            segments.first().map(String::as_str),
            segments.get(1).map(String::as_str),
        ) {
            (Some("category"), Some(MANGA_LIST_NAME)) => 2,
            (Some(MANGA_LIST_NAME), _) => 1,
            _ => return Ok(None),
        };
        let Some(slug) = segments.get(index).filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/category/{MANGA_LIST_NAME}/{slug}/"),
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

fn is_web_url(query: &str) -> Option<Url> {
    Url::parse(query)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

fn normalized(value: &str) -> String {
    value
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect::<String>()
        .to_lowercase()
}

#[async_trait]
impl Source for MangaD {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: self.get_manga_list().await?,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}?per_page=100&_fields=link", Self::api_url("posts"));
        let response = self.net.send(Request::get(url)).await?.success()?;
        let posts: Vec<PostLinkDto> = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid post JSON: {error}")))?;
        let mut series_urls: Vec<String> = Vec::new();
        for post in &posts {
            let url = post.series_url();
            if !series_urls.contains(&url) {
                series_urls.push(url);
            }
        }
        let series = self.get_manga_list().await?;
        let mangas = series_urls
            .iter()
            .filter_map(|url| series.iter().find(|manga| &manga.url == url).cloned())
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = is_web_url(query) {
            let mangas = self.get_manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let terms = normalized(query);
        let mangas = self
            .get_manga_list()
            .await?
            .into_iter()
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .is_some_and(|title| normalized(title).contains(&terms))
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let has_memo_id = manga.memo.contains_key("id");
        let category = if fetch_details || !has_memo_id {
            Some(self.fetch_category(&manga).await?)
        } else {
            None
        };
        let details = match &category {
            Some(category) => {
                let mut details = details_from_category(&manga, category);
                if details.thumbnail_url.is_none() {
                    details.thumbnail_url = self
                        .get_manga_list()
                        .await?
                        .into_iter()
                        .find(|item| item.url == manga.url)
                        .and_then(|item| item.thumbnail_url);
                }
                details
            }
            None => manga.clone(),
        };
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: details,
                chapters,
                related: None,
            });
        }
        let category_id = category
            .map(|category| category.id)
            .or_else(|| manga.memo.get("id").and_then(serde_json::Value::as_i64))
            .ok_or_else(|| SourceError::Other("manga memo has no category id".to_owned()))?;
        let chapters = self.fetch_chapters(category_id).await?;
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base, _) = self
            .get_document(format!("{BASE_URL}{}", chapter.url))
            .await?;
        parse_pages(&doc, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}
