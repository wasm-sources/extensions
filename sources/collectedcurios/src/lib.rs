mod parse;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::parse::{chapter_list, last_chapter, parse_image_page};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.collectedcurios.com";
const SOURCE_ID: i64 = 1_896_428_900_030_795_228;
const AUTHOR_NAME: &str = "Jolly Jack aka Phillip M Jackson";

const SERIES: &[(&str, &str, &str, &str)] = &[
    (
        "Sequential Art",
        "/sequentialart.php",
        "Sequential Art webcomic.",
        "https://www.collectedcurios.com/images/CC_2011_Sequential_Art_Button.jpg",
    ),
    (
        "Battle Bunnies",
        "/battlebunnies.php",
        "Battle Bunnies webcomic.",
        "https://www.collectedcurios.com/images/CC_2011_Battle_Bunnies_Button.jpg",
    ),
    (
        "Spider and Scorpion",
        "/spiderandscorpion.php",
        "Spider and Scorpion webcomic.",
        "https://www.collectedcurios.com/images/CC_2011_Spider_And_Scorpion_Button.jpg",
    ),
];

pub struct Collectedcurios {
    info: SourceInfo,
    net: Net,
}

impl Collectedcurios {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Collected Curios".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Collected Curios ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn series() -> Vec<SManga> {
        SERIES
            .iter()
            .map(|(title, url, description, thumbnail)| SManga {
                url: (*url).to_owned(),
                title: Some((*title).to_owned()),
                artist: Some(AUTHOR_NAME.to_owned()),
                author: Some(AUTHOR_NAME.to_owned()),
                description: Some((*description).to_owned()),
                genre: None,
                status: 1,
                thumbnail_url: Some((*thumbnail).to_owned()),
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: Map::new(),
                ..Default::default()
            })
            .collect()
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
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

#[async_trait]
impl Source for Collectedcurios {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: Self::series(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        _query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.popular(1).await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        manga.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let (doc, _) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
        let last = last_chapter(&doc)?;
        let chapters = chapter_list(&manga.url, last);
        Ok(MangaUpdate {
            manga,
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
        Ok(vec![Page {
            index: 0,
            url: format!("{BASE_URL}{}", chapter.url),
            image_url: None,
            music_key: None,
        }])
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        let url = page.url.clone();
        let (doc, base) = self.get_doc(url.clone()).await?;
        let pages = parse_image_page(&doc, &base, &url)?;
        pages
            .into_iter()
            .next()
            .and_then(|page| page.image_url)
            .ok_or_else(|| SourceError::Other("Could not find the image".to_owned()))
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

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_matches_the_extension() {
        let source = Collectedcurios::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.info().id, SOURCE_ID);
        assert!(!source.info().supports_latest);
        assert_eq!(Collectedcurios::series().len(), 3);
    }
}
