#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod dto;
mod markdown;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterProps, ComicProps, ComicsProps, InertiaPage, Paginated};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://skrolls.alkhariqun.com";
const BASE_HOST: &str = "skrolls.alkhariqun.com";
const SOURCE_ID: i64 = 7_404_661_068_058_856_786;
const SOURCE_NAME: &str = "Alkhariqun";
const FILTER_HINT: &str = "اضغط على 'إعادة تعيين' لتحميل الفلاتر";

pub struct Alkhariqun {
    info: SourceInfo,
    net: Net,
}

impl Alkhariqun {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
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

    async fn inertia_props<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        parse_inertia(&response.text())
    }
}

fn parse_inertia<T: DeserializeOwned>(body: &str) -> Result<T, SourceError> {
    let document = Html::parse_document(body);
    let selector = Selector::parse("#app")
        .map_err(|error| SourceError::Other(format!("invalid selector: {error}")))?;
    let element = document
        .select(&selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing #app element".to_owned()))?;
    let raw = element.attr("data-page").unwrap_or_default();
    let page: InertiaPage<T> = serde_json::from_str(raw)
        .map_err(|error| SourceError::Other(format!("invalid inertia data: {error}")))?;
    Ok(page.props)
}

fn comics_url(query: &str, author: Option<&str>, page: i32) -> Result<String, SourceError> {
    let mut url = Url::parse(&format!("{BASE_URL}/comics"))
        .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
    {
        let mut pairs = url.query_pairs_mut();
        if !query.trim().is_empty() {
            pairs.append_pair("title", query);
        }
        if let Some(author) = author.filter(|author| !author.trim().is_empty()) {
            pairs.append_pair("author", author);
        }
        pairs.append_pair("page", &page.to_string());
    }
    Ok(url.into())
}

fn mangas_page(paginated: &Paginated) -> MangasPage {
    MangasPage {
        mangas: paginated
            .data
            .iter()
            .map(crate::dto::ComicListDto::to_smanga)
            .collect(),
        has_next_page: paginated.has_next_page(),
    }
}

#[async_trait]
impl Source for Alkhariqun {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Text {
                name: "Author".to_owned(),
                default: String::new(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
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
        self.search(page, "", &[]).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            return self.mangas_by_url(&url, page).await;
        }
        let author = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.text_state.as_deref());
        let props: ComicsProps = self.inertia_props(comics_url(query, author, page)?).await?;
        Ok(mangas_page(&props.comics))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let props: ComicProps = self.inertia_props(Self::manga_url(&manga)).await?;
        let mut details = props.comic.to_smanga();
        details.initialized = true;
        let chapters = props.comic.to_chapters(&props.locale);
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
        let props: ChapterProps = self.inertia_props(Self::chapter_url(chapter)).await?;
        Ok(props
            .chapter_images
            .iter()
            .enumerate()
            .map(|(index, path)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{BASE_URL}/storage/{path}")),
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

impl Alkhariqun {
    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some(BASE_HOST) {
            return Ok(None);
        }
        let mut segments = url.path_segments().into_iter().flatten();
        let Some(first) = segments.next() else {
            return Ok(None);
        };
        if first != "comics" && first != "share" {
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

    async fn mangas_by_url(&self, url: &Url, _page: i32) -> Result<MangasPage, SourceError> {
        let mangas = self.manga_by_url(url).await?.into_iter().collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }
}
