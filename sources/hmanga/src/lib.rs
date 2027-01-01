#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod markdown;
mod parse;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{Post, TermId};
use crate::parse::parse_page_urls;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hmanga.asia";
const API_URL: &str = "https://hmanga.asia/wp-json";
const BASE_HOST: &str = "hmanga.asia";
const SOURCE_ID: i64 = 6_583_644_309_098_281_299;
const SOURCE_NAME: &str = "HManga";
const PAGE_SIZE: i32 = 24;
const FILTER_HINT: &str = "Pulse 'Restablecer' para cargar los filtros";
const LIST_FIELDS: &str = "slug,title,_links,_embedded";
const LIST_EMBED: &str = "wp:featuredmedia";
const DETAILS_FIELDS: &str = "slug,title,date_gmt,_links,_embedded";
const DETAILS_EMBED: &str = "wp:featuredmedia,wp:term";

pub struct HManga {
    info: SourceInfo,
    net: Net,
}

impl HManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_json<T: DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<(T, Vec<(String, String)>), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let parsed = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((parsed, response.headers))
    }

    async fn posts(&self, page: i32, params: &[(&str, String)]) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/wp/v2/posts"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &page.to_string());
            pairs.append_pair("per_page", &PAGE_SIZE.to_string());
            for (key, value) in params {
                pairs.append_pair(key, value);
            }
            pairs.append_pair("_fields", LIST_FIELDS);
            pairs.append_pair("_embed", LIST_EMBED);
        }
        let (posts, headers): (Vec<Post>, _) = self.get_json(url.into()).await?;
        let total_pages = header(&headers, "x-wp-totalpages")
            .and_then(|value| value.parse::<i32>().ok())
            .ok_or_else(|| SourceError::Other("missing X-WP-TotalPages".to_owned()))?;
        Ok(MangasPage {
            mangas: posts.iter().map(Post::to_smanga).collect(),
            has_next_page: page < total_pages,
        })
    }

    async fn post(
        &self,
        slug: &str,
        fields: &str,
        embed: Option<&str>,
    ) -> Result<Option<Post>, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/wp/v2/posts"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("slug", slug);
            pairs.append_pair("_fields", fields);
            if let Some(embed) = embed {
                pairs.append_pair("_embed", embed);
            }
        }
        let (posts, _): (Vec<Post>, _) = self.get_json(url.into()).await?;
        Ok(posts.into_iter().next())
    }

    async fn manga_by_url_page(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let segments: Vec<&str> = url
            .path_segments()
            .into_iter()
            .flatten()
            .filter(|segment| !segment.is_empty())
            .collect();
        if segments.len() != 1 || !is_site(url) {
            return Ok(None);
        }
        Ok(self
            .post(
                segments.first().ok_or(SourceError::NotFound)?,
                DETAILS_FIELDS,
                Some(DETAILS_EMBED),
            )
            .await?
            .map(|post| post.to_smanga_details()))
    }

    async fn mangas_by_url(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        let segments: Vec<&str> = url
            .path_segments()
            .into_iter()
            .flatten()
            .filter(|segment| !segment.is_empty())
            .collect();
        let taxonomy = segments.first().and_then(|segment| taxonomy(segment));
        let (Some(taxonomy), true) = (taxonomy, is_site(url)) else {
            let mangas = self
                .manga_by_url_page(url)
                .await?
                .into_iter()
                .collect::<Vec<_>>();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        };
        if segments.len() < 2 {
            let mangas = self
                .manga_by_url_page(url)
                .await?
                .into_iter()
                .collect::<Vec<_>>();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let mut term_url = Url::parse(&format!("{API_URL}/wp/v2/{taxonomy}"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = term_url.query_pairs_mut();
            pairs.append_pair("slug", segments.get(1).ok_or(SourceError::NotFound)?);
            pairs.append_pair("_fields", "id");
        }
        let (terms, _): (Vec<TermId>, _) = self.get_json(term_url.into()).await?;
        let Some(term) = terms.first() else {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        };
        self.posts(page, &[(taxonomy, term.id.to_string())]).await
    }
}

fn is_site(url: &Url) -> bool {
    url.host_str()
        .is_some_and(|host| host.trim_start_matches("www.") == BASE_HOST)
}

fn taxonomy(segment: &str) -> Option<&'static str> {
    match segment {
        "autor" => Some("tags"),
        "tags" => Some("categories"),
        "series" => Some("series"),
        _ => None,
    }
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

#[async_trait]
impl Source for HManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: FILTER_HINT.to_owned(),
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
        let mut url = Url::parse(&format!(
            "{API_URL}/wordpress-popular-posts/v1/popular-posts"
        ))
        .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("range", "last7days");
            pairs.append_pair("limit", &PAGE_SIZE.to_string());
            pairs.append_pair("offset", &((page - 1) * PAGE_SIZE).to_string());
            pairs.append_pair("_fields", LIST_FIELDS);
            pairs.append_pair("_embed", LIST_EMBED);
        }
        let (posts, _): (Vec<Post>, _) = self.get_json(url.into()).await?;
        Ok(MangasPage {
            has_next_page: posts.len() == usize::try_from(PAGE_SIZE).unwrap_or(0),
            mangas: posts.iter().map(Post::to_smanga).collect(),
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.posts(page, &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            return self.mangas_by_url(&url, page).await;
        }
        let mut params = Vec::new();
        if !query.trim().is_empty() {
            params.push(("search", query.trim().to_owned()));
            params.push(("orderby", "relevance".to_owned()));
        }
        self.posts(page, &params).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga.url.trim_matches('/');
        let post = self
            .post(slug, DETAILS_FIELDS, Some(DETAILS_EMBED))
            .await?
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?;
        let mut details = post.to_smanga_details();
        details.initialized = true;
        let chapters = vec![post.to_schapter()];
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let slug = chapter.url.trim_matches('/');
        let post = self
            .post(slug, "slug,title,content", None)
            .await?
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?;
        let content = post
            .content
            .as_ref()
            .map(|content| content.rendered.as_str())
            .ok_or_else(|| SourceError::Other("missing content".to_owned()))?;
        Ok(parse_page_urls(content)?
            .iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url.clone()),
                music_key: None,
            })
            .collect())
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
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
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
