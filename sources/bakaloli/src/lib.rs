mod dto;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::cmp::Ordering;
use std::sync::Arc;

use async_trait::async_trait;
use dto::{ItemDto, ListDto, ListRequest};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://bakaloli.eu";
const SOURCE_ID: i64 = 7_462_325_147_698_255_725;
const ONESHOT: &str = "Oneshot";
const IMAGE_EXTENSIONS: &[&str] = &[".png", ".jpg", ".jpeg", ".webp", ".gif", ".avif"];

pub struct Bakaloli {
    info: SourceInfo,
    net: Net,
}

impl Bakaloli {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Bakaloli".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Bakaloli ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn list(&self, href: &str) -> Result<Vec<ItemDto>, SourceError> {
        let body = serde_json::to_vec(&ListRequest::get(href))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let request =
            Request::post(format!("{BASE_URL}/"), body).header("Content-Type", "application/json");
        let response = self.net.send(request).await?.success()?;
        let list: ListDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(list.items)
    }

    async fn series(&self) -> Result<Vec<ItemDto>, SourceError> {
        Ok(self
            .list("/")
            .await?
            .into_iter()
            .skip(1)
            .filter(ItemDto::is_folder)
            .collect())
    }

    async fn series_mangas(&self) -> Result<Vec<SManga>, SourceError> {
        self.series()
            .await?
            .iter()
            .map(|item| item.to_smanga(BASE_URL))
            .collect()
    }

    async fn page_items(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let mut images = Vec::new();
        for item in self.list(&chapter.url).await?.into_iter().skip(1) {
            if item.is_folder() || !has_image_extension(&item.href) {
                continue;
            }
            let number = item.number(BASE_URL)?;
            let name = item.name(BASE_URL)?;
            images.push((number, name, item.href));
        }
        images.sort_by(|left, right| {
            compare_numbers(left.0, right.0).then_with(|| left.1.cmp(&right.1))
        });
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, (_, _, href))| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{BASE_URL}{href}")),
                music_key: None,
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

fn has_image_extension(href: &str) -> bool {
    let lower = href.to_lowercase();
    IMAGE_EXTENSIONS
        .iter()
        .any(|extension| lower.ends_with(extension))
}

fn compare_numbers(left: Option<f32>, right: Option<f32>) -> Ordering {
    match (left, right) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Less,
        (Some(_), None) => Ordering::Greater,
        (Some(left), Some(right)) => left.total_cmp(&right),
    }
}

#[async_trait]
impl Source for Bakaloli {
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: self.series_mangas().await?,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mut series = self.series().await?;
        series.sort_by_key(|item| std::cmp::Reverse(item.last_modified));
        let mangas = series
            .iter()
            .map(|item| item.to_smanga(BASE_URL))
            .collect::<Result<_, _>>()?;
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
        let needle = query.trim().to_lowercase();
        let mangas = self
            .series_mangas()
            .await?
            .into_iter()
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .is_some_and(|title| title.to_lowercase().contains(&needle))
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
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut items = self.list(&manga.url).await?.into_iter();
        let folder = items
            .next()
            .ok_or_else(|| SourceError::Other("empty folder listing".to_owned()))?;
        let chapter_folders: Vec<ItemDto> = items.filter(ItemDto::is_folder).collect();
        let chapters = if chapter_folders.is_empty() {
            let mut oneshot = folder.to_schapter(BASE_URL)?;
            ONESHOT.clone_into(&mut oneshot.name);
            oneshot.chapter_number = 1.0;
            vec![oneshot]
        } else {
            let mut chapters = chapter_folders
                .iter()
                .map(|item| item.to_schapter(BASE_URL))
                .collect::<Result<Vec<_>, _>>()?;
            chapters.sort_by(|left, right| right.chapter_number.total_cmp(&left.chapter_number));
            chapters
        };
        Ok(MangaUpdate {
            manga: folder.to_smanga(BASE_URL)?,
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
        self.page_items(chapter).await
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Err(SourceError::Unsupported),
        }
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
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
