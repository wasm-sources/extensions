mod proto;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::proto::ApiTitle;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://zerosumonline.com";
const SOURCE_ID: i64 = 8_525_996_702_535_864_887;

const SORTS: &[(&str, &str)] = &[
    ("更新日が新しい順", "date"),
    ("作品名順", "title"),
    ("著者名順", "author"),
];

pub struct ZerosumOnline {
    info: SourceInfo,
    net: Net,
}

impl ZerosumOnline {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Zerosum Online".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Zerosum Online ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn api_url() -> Result<Url, SourceError> {
        let host = Url::parse(BASE_URL)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .ok_or_else(|| SourceError::Other("invalid base url".to_owned()))?;
        Url::parse(&format!("https://api.{host}/api/v1"))
            .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))
    }

    fn api_path(path: &str, pairs: &[(&str, &str)]) -> Result<String, SourceError> {
        let mut url = Self::api_url()?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("api url cannot hold paths".to_owned()))?
            .push(path);
        if !pairs.is_empty() {
            let mut query = url.query_pairs_mut();
            for (name, value) in pairs {
                query.append_pair(name, value);
            }
        }
        Ok(url.into())
    }

    async fn get_bytes(&self, url: String) -> Result<Vec<u8>, SourceError> {
        Ok(self.net.send(Request::get(url)).await?.success()?.body)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn manga_page(&self, url: String) -> Result<MangasPage, SourceError> {
        let body = self.get_bytes(url).await?;
        let titles = proto::parse_titles(&body)?;
        Ok(MangasPage {
            mangas: titles.iter().map(title_to_manga).collect(),
            has_next_page: false,
        })
    }
}

fn title_to_manga(title: &ApiTitle) -> SManga {
    let mut description = title.description.clone().unwrap_or_default();
    if let Some(alt) = title.alt_title.as_ref().filter(|alt| !alt.is_empty()) {
        description.push_str("\n\nAlternative Title: ");
        description.push_str(alt);
    }
    SManga {
        url: format!("/detail/{}", title.slug),
        title: Some(title.name.clone()),
        artist: None,
        author: title.authors.clone(),
        description: Some(description),
        alt_titles: title.alt_title.iter().cloned().collect(),
        genre: None,
        status: 0,
        thumbnail_url: title.thumbnail.clone(),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

#[async_trait]
impl Source for ZerosumOnline {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Sort by".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::api_path("list", &[("category", "series"), ("sort", "date")])?;
        self.manga_page(url).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .and_then(|state| SORTS.get(state))
            .map_or("date", |(_, value)| *value);
        let url = if query.trim().is_empty() {
            Self::api_path("list", &[("category", "series"), ("sort", sort)])?
        } else {
            Self::api_path("search", &[("keyword", query)])?
        };
        self.manga_page(url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let tag = manga.url.rsplit('/').next().unwrap_or("");
        let url = Self::api_path("title", &[("tag", tag)])?;
        let body = self.get_bytes(url).await?;
        let (title, chapters) = proto::parse_detail(&body)?;
        let mut details = title_to_manga(&title);
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: chapters
                .iter()
                .map(|chapter| SChapter {
                    url: format!("/detail/{}/{}", title.slug, chapter.id),
                    name: chapter.name.clone(),
                    chapter_number: -1.0,
                    scanlator: None,
                    date_upload: chapter.published_at.saturating_mul(1000),
                    memo: Map::new(),
                    ..Default::default()
                })
                .collect(),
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
            .map(|chapter| {
                let head = chapter
                    .url
                    .rsplit_once('/')
                    .map_or(chapter.url.as_str(), |(head, _)| head);
                Some(format!("{BASE_URL}{head}"))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let id = chapter.url.rsplit('/').next().unwrap_or("");
        let url = Self::api_path("viewer", &[("chapter_id", id)])?;
        let response = self
            .net
            .send(Request::post(url, Vec::new()))
            .await?
            .success()?;
        let pages = proto::parse_pages(&response.body)?;
        Ok(pages
            .into_iter()
            .filter(|url| !url.is_empty())
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
    fn info_matches_the_extension() {
        let source = ZerosumOnline::new("ja", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.info().id, SOURCE_ID);
        assert_eq!(source.info().display_name, "Zerosum Online (JA)");
        assert!(!source.info().supports_latest);
    }

    #[test]
    fn api_urls_use_the_api_host() {
        assert_eq!(
            ZerosumOnline::api_path("list", &[("category", "series"), ("sort", "date")]).unwrap(),
            "https://api.zerosumonline.com/api/v1/list?category=series&sort=date"
        );
        assert_eq!(
            ZerosumOnline::api_path("search", &[("keyword", "love")]).unwrap(),
            "https://api.zerosumonline.com/api/v1/search?keyword=love"
        );
    }

    #[test]
    fn alt_titles_are_appended_to_the_description() {
        let title = ApiTitle {
            slug: "s".to_owned(),
            name: "n".to_owned(),
            alt_title: Some("alt".to_owned()),
            authors: None,
            description: Some("text".to_owned()),
            thumbnail: None,
        };
        let manga = title_to_manga(&title);
        assert_eq!(
            manga.description.as_deref(),
            Some("text\n\nAlternative Title: alt")
        );
        assert_eq!(manga.url, "/detail/s");
    }
}
