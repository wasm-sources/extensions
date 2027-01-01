#[cfg(target_arch = "wasm32")]
mod wasm;

mod filters;
mod html;
mod parse;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::Fetched;
use ext_common::api::{
    Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter, SManga,
    Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

use crate::filters::Categories;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.xasiat.com";
const LIST_BLOCK: &str = "list_albums_common_albums_list";
const SEARCH_BLOCK: &str = "list_albums_albums_list_search_result";
const CATEGORY_POSITION: i32 = 2;
const CHAPTER_NAME: &str = "Photobook";

pub struct Xasiatalbums {
    info: SourceInfo,
    net: Net,
    now: Clock,
    categories: Mutex<Categories>,
}

impl Xasiatalbums {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 7_187_893_778_775_685_546,
                name: "XAsiat Albums".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("XAsiat Albums ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            categories: Mutex::new(Categories::initial()),
        }
    }

    fn category_choices(&self) -> Vec<(String, String)> {
        self.categories
            .lock()
            .map_or_else(|_| Vec::new(), |categories| categories.choices())
    }

    fn register_tags(&self, tags: &[parse::Tag]) {
        if let Ok(mut categories) = self.categories.lock() {
            for tag in tags.iter().filter(|tag| !tag.path.trim().is_empty()) {
                categories.register(&tag.name, &tag.path);
            }
        }
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let request = Request::get(url).header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("response url: {error}")))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn search_query(
        &self,
        path: &str,
        block_id: &str,
        page: i32,
        params: &[(&str, &str)],
    ) -> Result<MangasPage, SourceError> {
        let offset = (i64::from(page) - 1) * page_size() + 1;
        let offset = offset.to_string();
        let mut query: Vec<(String, String)> = vec![
            ("mode".to_owned(), "async".to_owned()),
            ("function".to_owned(), "get_block".to_owned()),
            ("block_id".to_owned(), block_id.to_owned()),
            ("from".to_owned(), offset.clone()),
        ];
        if block_id.contains("search") {
            query.push(("from_albums".to_owned(), offset));
        }
        query.extend(
            params
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned())),
        );
        query.push(("_".to_owned(), (self.now)().to_string()));
        let encoded = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(query)
            .finish();
        let (doc, base) = self
            .get_document(format!("{BASE_URL}/{}?{encoded}", trim_path(path)))
            .await?;
        parse::listing(&doc, &base)
    }

    fn adjusted_chapter_path(request_url: &str) -> String {
        request_url
            .strip_prefix(BASE_URL)
            .unwrap_or(request_url)
            .to_owned()
    }
}

fn page_size() -> i64 {
    i64::try_from(parse::ITEMS_PER_PAGE).unwrap_or(i64::MAX)
}

fn trim_path(path: &str) -> &str {
    let trimmed = path.strip_prefix('/').unwrap_or(path);
    trimmed.strip_suffix('/').unwrap_or(trimmed)
}

fn resolve_url(url: &str) -> String {
    if url.starts_with("http") {
        url.to_owned()
    } else if let Some(rest) = url.strip_prefix("//") {
        format!("https://{rest}")
    } else {
        format!("{BASE_URL}{url}")
    }
}

fn select_state(filters: &[FilterChange]) -> usize {
    filters
        .iter()
        .find(|change| change.position == CATEGORY_POSITION)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

#[async_trait]
impl Source for Xasiatalbums {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let choices = self.category_choices();
        Ok(vec![
            Filter::Header {
                name: "Tags update dynamically after opening albums".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Category".to_owned(),
                values: choices.into_iter().map(|(name, _)| name).collect(),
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
        self.search_query(
            "albums/",
            LIST_BLOCK,
            page,
            &[("sort_by", "album_viewed_week")],
        )
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_query("albums/", LIST_BLOCK, page, &[("sort_by", "post_date")])
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            return self
                .search_query("search/search/", SEARCH_BLOCK, page, &[("q", query)])
                .await;
        }
        let state = select_state(filters);
        if state == 0 {
            return self.latest(page).await;
        }
        let path = self
            .category_choices()
            .get(state)
            .map(|(_, path)| path.clone())
            .ok_or_else(|| SourceError::Other(format!("category {state} is out of range")))?;
        self.search_query(&path, LIST_BLOCK, page, &[]).await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_document(resolve_url(&manga.url)).await?;
        if let Some(title) = parse::entry_title(&doc)? {
            manga.title = Some(title);
        }
        manga.description = Some(parse::meta_content(&doc, "og:description")?.unwrap_or_default());
        manga.thumbnail_url = parse::meta_content(&doc, "og:image")?;
        let tags = parse::tags(&doc, &base)?;
        self.register_tags(&tags);
        let names: Vec<String> = tags.into_iter().map(|tag| tag.name).collect();
        manga.genre = (!names.is_empty()).then(|| names.join(", "));
        manga.status = 2;
        manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
        manga.initialized = true;
        let chapter = SChapter {
            url: Self::adjusted_chapter_path(base.as_str()),
            name: CHAPTER_NAME.to_owned(),
            date_upload: (self.now)(),
            chapter_number: -1.0,
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        };
        Ok(MangaUpdate {
            manga,
            chapters: vec![chapter],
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
        let (doc, base) = self.get_document(resolve_url(&chapter.url)).await?;
        let pages = parse::images(&doc, &base)?
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect();
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("page has no image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_thumbnail(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
