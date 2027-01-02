use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.extrafabulouscomics.com";
const POSTS_PER_QUERY: usize = 100;
const BLOG_APP_ID: &str = "14bcded7-0066-7c35-14d7-466cb3f09103";
const MEDIA_URL: &str = "https://static.wixstatic.com/media";
const AUTHOR: &str = "Zach M. Stafford";
const DESCRIPTION: &str = "comics from hell and beyond, beyond hell, the field beyond hell where they \
grow corn and shit. Shit comics from the cornfield beyond hell";

#[derive(Deserialize)]
struct AccessTokensDto {
    apps: HashMap<String, AppDto>,
}

#[derive(Deserialize)]
struct AppDto {
    instance: String,
}

#[derive(Deserialize)]
struct PostsDto {
    posts: Vec<PostDto>,
    #[serde(rename = "pagingMetadata")]
    paging_metadata: PagingMetadataDto,
}

#[derive(Deserialize)]
struct PagingMetadataDto {
    total: usize,
}

#[derive(Deserialize)]
struct PostDto {
    title: String,
    slug: String,
    #[serde(rename = "firstPublishedDate")]
    first_published_date: String,
}

#[derive(Deserialize)]
struct PostPageDto {
    #[serde(rename = "postPage")]
    post_page: PostPageDataDto,
}

#[derive(Deserialize)]
struct PostPageDataDto {
    post: PostContentDto,
}

#[derive(Deserialize)]
struct PostContentDto {
    #[serde(rename = "richContent")]
    rich_content: RichContentDto,
}

#[derive(Deserialize)]
struct RichContentDto {
    nodes: Vec<NodeDto>,
}

#[derive(Deserialize)]
struct NodeDto {
    #[serde(rename = "imageData")]
    image_data: Option<ImageDataDto>,
}

#[derive(Deserialize)]
struct ImageDataDto {
    image: ImageDto,
}

#[derive(Deserialize)]
struct ImageDto {
    src: ImageSrcDto,
}

#[derive(Deserialize)]
struct ImageSrcDto {
    id: String,
}

pub struct ExtraFabulousComics {
    info: SourceInfo,
    net: Net,
}

impl ExtraFabulousComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let display_name = format!("Extra Fabulous Comics ({})", lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: 633_679_469_952_676_219,
                name: "Extra Fabulous Comics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name,
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn create_manga(&self) -> SManga {
        SManga {
            url: "/archive".to_owned(),
            title: Some(self.info.name.clone()),
            author: Some(AUTHOR.to_owned()),
            artist: Some(AUTHOR.to_owned()),
            description: Some(DESCRIPTION.to_owned()),
            thumbnail_url: Some(format!(
                "{MEDIA_URL}/904535_d7187dcb8545431db8f80865f59ef376~mv2.png"
            )),
            ..SManga::default()
        }
    }

    async fn api_headers(&self) -> Result<String, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/_api/v1/access-tokens")))
            .await?
            .success()?;
        let tokens: AccessTokensDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        tokens
            .apps
            .get(BLOG_APP_ID)
            .map(|app| app.instance.clone())
            .ok_or_else(|| SourceError::Other("missing blog access token".to_owned()))
    }

    async fn query_posts(
        &self,
        authorization: &str,
        offset: usize,
    ) -> Result<PostsDto, SourceError> {
        let body = format!(
            "{{\"query\":{{\"paging\":{{\"offset\":{offset},\"limit\":{POSTS_PER_QUERY}}}}}}}"
        );
        let request = Request::post(
            format!("{BASE_URL}/_api/communities-blog-node-api/v3/posts/query"),
            body.into_bytes(),
        )
        .header("Content-Type", "application/json")
        .header("Authorization", authorization);
        let response = self.net.send(request).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_chapter_list(&self) -> Result<Vec<SChapter>, SourceError> {
        let authorization = self.api_headers().await?;
        let first = self.query_posts(&authorization, 0).await?;
        let total = first.paging_metadata.total;
        let mut posts = first.posts;
        let mut offset = posts.len();
        while offset < total {
            let more = self.query_posts(&authorization, offset).await?;
            posts.extend(more.posts);
            offset += POSTS_PER_QUERY;
        }
        let count = posts.len();
        Ok(posts
            .into_iter()
            .enumerate()
            .map(|(index, post)| SChapter {
                url: format!("/{}", post.slug),
                name: post.title,
                number: Some((count - index).to_string()),
                chapter_number: chapter_number(count - index),
                scanlator: None,
                date_upload: parse_date(&post.first_published_date),
                memo: Map::new(),
                ..Default::default()
            })
            .collect())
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

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "SChapter.chapter_number is f32 (ADR-010)"
)]
fn chapter_number(value: usize) -> f32 {
    value as f32
}

fn parse_date(text: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(text.trim()).map_or(0, |value| value.timestamp_millis())
}

#[async_trait]
impl Source for ExtraFabulousComics {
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
            mangas: vec![self.create_manga()],
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let manga = self.create_manga();
        let needle = query.trim().to_lowercase();
        let matched = manga
            .title
            .as_deref()
            .is_some_and(|title| title.to_lowercase().contains(&needle));
        Ok(MangasPage {
            mangas: matched.then_some(manga).into_iter().collect(),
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
        let details = if fetch_details {
            let mut details = self.create_manga();
            details.initialized = true;
            details
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            self.fetch_chapter_list().await?
        } else {
            chapters
        };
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
        let authorization = self.api_headers().await?;
        let slug = chapter.url.rsplit('/').next().unwrap_or_default();
        let request = Request::get(format!(
            "{BASE_URL}/_api/blog-frontend-adapter-public/v2/post-page/{slug}?languageCode=en"
        ))
        .header("Authorization", authorization);
        let response = self.net.send(request).await?.success()?;
        let post: PostPageDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(post
            .post_page
            .post
            .rich_content
            .nodes
            .iter()
            .filter_map(|node| {
                node.image_data
                    .as_ref()
                    .map(|data| data.image.src.id.clone())
            })
            .enumerate()
            .map(|(index, id)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{MEDIA_URL}/{id}")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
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
    fn parses_iso_instants() {
        assert_eq!(parse_date("2021-11-30T19:05:38.739Z"), 1_638_299_138_739);
        assert_eq!(parse_date("garbage"), 0);
    }

    #[test]
    fn titles_match_case_insensitively() {
        let needle = " LOVE ".trim().to_lowercase();
        assert!(!"Extra Fabulous Comics".to_lowercase().contains(&needle));
        assert!("Love and Rockets".to_lowercase().contains(&needle));
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
