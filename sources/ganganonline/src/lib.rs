#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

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

use crate::dto::{MangaDetailDto, MangaDto, MangaListDto, NextData, PageListDto, PixivPageDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.ganganonline.com";
const SOURCE_ID: i64 = 1_467_355_738_916_791_140;
const SOURCE_NAME: &str = "Gangan Online";

const CATEGORIES: &[(&str, &str)] = &[
    ("連載作品", "/rensai"),
    ("連載終了作品", "/finish"),
    ("ガンガンpixiv", "/pixiv"),
    ("ガンガンGA", "/ga"),
];

pub struct GanganOnline {
    info: SourceInfo,
    net: Net,
}

impl GanganOnline {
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

    async fn get(&self, url: String) -> Result<(Html, String), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        Ok((document, response.url))
    }

    async fn list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (document, final_url) = self.get(url).await?;
        parse_manga_list(&document, &final_url)
    }
}

fn next_data<T: DeserializeOwned>(document: &Html) -> Result<T, SourceError> {
    let selector = Selector::parse("script#__NEXT_DATA__")
        .map_err(|error| SourceError::Other(format!("invalid selector: {error}")))?;
    let script = document
        .select(&selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing __NEXT_DATA__".to_owned()))?;
    let data: String = script.text().collect();
    let parsed: NextData<T> = serde_json::from_str(&data)
        .map_err(|error| SourceError::Other(format!("invalid __NEXT_DATA__: {error}")))?;
    Ok(parsed.props.page_props.data)
}

fn mangas(mut list: Vec<MangaDto>) -> Vec<SManga> {
    list.retain(|manga| !manga.is_novel());
    list.iter().map(MangaDto::to_smanga).collect()
}

fn parse_manga_list(document: &Html, url: &str) -> Result<MangasPage, SourceError> {
    let mangas = if url.contains("/search/result") {
        next_data::<MangaListDto>(document)?
            .sections
            .map(|sections| {
                sections
                    .into_iter()
                    .flat_map(|section| section.title_links)
                    .collect::<Vec<_>>()
            })
            .map(mangas)
    } else if url.contains("/rensai") || url.contains("/finish") {
        next_data::<MangaListDto>(document)?
            .title_sections
            .map(|sections| {
                sections
                    .into_iter()
                    .flat_map(|section| section.titles)
                    .collect::<Vec<_>>()
            })
            .map(mangas)
    } else if url.contains("/ga") {
        let data = next_data::<MangaListDto>(document)?;
        let ongoing = data
            .ongoing_title_section
            .ok_or_else(|| SourceError::Other("missing ongoing titles".to_owned()))?;
        let finished = data
            .finished_title_section
            .ok_or_else(|| SourceError::Other("missing finished titles".to_owned()))?;
        let mut titles = ongoing.titles;
        titles.extend(finished.titles);
        Some(mangas(titles))
    } else if url.contains("/pixiv") {
        next_data::<PixivPageDto>(document)?
            .gangan_titles
            .map(mangas)
    } else {
        None
    };
    Ok(MangasPage {
        mangas: mangas
            .ok_or_else(|| SourceError::Other("unsupported manga list page".to_owned()))?,
        has_next_page: false,
    })
}

#[async_trait]
impl Source for GanganOnline {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Category".to_owned(),
            values: CATEGORIES
                .iter()
                .map(|(name, _)| (*name).to_owned())
                .collect(),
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
        self.list(format!("{BASE_URL}/rensai")).await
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
        if !query.trim().is_empty() {
            let mut url = Url::parse(&format!("{BASE_URL}/search/result"))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            url.query_pairs_mut().append_pair("keyword", query);
            return self.list(url.into()).await;
        }
        let mut selected = 0;
        for change in filters {
            if change.position == 0
                && let Some(state) = change.select_state.and_then(|s| usize::try_from(s).ok())
            {
                selected = state;
            }
        }
        let path = CATEGORIES
            .get(selected)
            .map_or("rensai", |(_, path)| path.trim_start_matches('/'));
        let mut url =
            Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("cannot build url".to_owned()))?
            .extend(path.split('/'));
        self.list(url.into()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, final_url) = self.get(Self::manga_url(&manga)).await?;
        let manga_url = final_url
            .split("/chapter")
            .next()
            .unwrap_or(&final_url)
            .split(BASE_URL)
            .last()
            .unwrap_or_default()
            .to_owned();
        let data: MangaDetailDto = next_data(&document)?;
        let mut details = data.to_smanga();
        details.initialized = true;
        let chapters = data.to_chapters(&manga_url);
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
        let (document, _) = self.get(Self::chapter_url(chapter)).await?;
        let data: PageListDto = next_data(&document)?;
        let pages = data.pages;
        Ok(pages
            .iter()
            .enumerate()
            .map(|(index, page)| {
                let url = page
                    .image_url()
                    .ok_or_else(|| SourceError::Other("missing page image".to_owned()))?;
                Ok(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(format!("{BASE_URL}{url}")),
                    music_key: None,
                })
            })
            .collect::<Result<Vec<_>, SourceError>>()?)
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
