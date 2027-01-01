#[cfg(target_arch = "wasm32")]
mod wasm;

mod parse;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde_json::Value;
use tokio::sync::mpsc::Sender;

use crate::parse::{HManga, parse_manga, parse_manga_list};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://h-comic.com";
const IMG_URL: &str = "https://h-comic.link/api";
const SOURCE_ID: i64 = 984_224_034_780_344_743;
const SOURCE_NAME: &str = "H-Comic";

const TAGS: &[(&str, &str)] = &[
    ("全彩", "full color"),
    ("巨乳", "big breasts"),
    ("黑絲 / 白襪", "stockings"),
    ("NTR", "netorare"),
    ("足交 / 腳交", "footjob"),
    ("女學生", "schoolgirl uniform"),
    ("眼鏡控", "glasses"),
    ("口交", "blowjob"),
    ("正太控", "shotacon"),
    ("亂倫", "incest"),
    ("熟女 / 人妻", "milf"),
    ("同志 BL", "yaoi"),
    ("黑肉", "dark skin"),
    ("泳裝", "swimsuit"),
    ("手淫", "masturbation"),
    ("肌肉", "muscle"),
    ("姐姐 / 妹妹", "sister"),
    ("捆綁", "bondage"),
    ("調教", "femdom"),
    ("催眠", "mind control"),
    ("露出", "exhibitionism"),
    ("群交", "group"),
    ("肛交", "anal"),
    ("獸交", "bestiality"),
];

pub struct HComic {
    info: SourceInfo,
    net: Net,
}

impl HComic {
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

    async fn get(&self, url: String) -> Result<String, SourceError> {
        Ok(self.net.send(Request::get(url)).await?.success()?.text())
    }
}

#[async_trait]
impl Source for HComic {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "排序".to_owned(),
                values: ["最近更新", "隨機排序"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                default: 0,
            },
            Filter::Group {
                name: "人氣標籤".to_owned(),
                filters: TAGS
                    .iter()
                    .map(|(name, _)| Filter::CheckBox {
                        name: (*name).to_owned(),
                        default: false,
                    })
                    .collect(),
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let body = self.get(format!("{BASE_URL}/random/__data.json")).await?;
        let (mangas, _) = parse_manga_list(&body, 0)?;
        Ok(MangasPage {
            mangas: mangas.iter().map(HManga::to_smanga).collect(),
            has_next_page: true,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let body = self
            .get(format!("{BASE_URL}/__data.json?page={page}"))
            .await?;
        let (mangas, has_next_page) = parse_manga_list(&body, page)?;
        Ok(MangasPage {
            mangas: mangas.iter().map(HManga::to_smanga).collect(),
            has_next_page,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut selected = 0;
        let mut checks = vec![false; TAGS.len()];
        for change in filters {
            match change.position {
                0 => {
                    if let Some(state) = change.select_state.and_then(|s| usize::try_from(s).ok()) {
                        selected = state;
                    }
                }
                1 => {
                    if let Some(child) = change.group_change.as_deref()
                        && let Some(checked) = child.check_box_state
                        && let Ok(position) = usize::try_from(child.position)
                        && let Some(slot) = checks.get_mut(position)
                    {
                        *slot = checked;
                    }
                }
                _ => {}
            }
        }
        let tags = TAGS
            .iter()
            .zip(&checks)
            .filter(|(_, checked)| **checked)
            .map(|((_, value), _)| *value)
            .collect::<Vec<_>>()
            .join(",");
        let suffix = if selected == 1 { "/random" } else { "" };
        let mut url = format!("{BASE_URL}{suffix}/__data.json");
        url = append_query(
            &url,
            &[("tag", &tags), ("q", query), ("page", &page.to_string())],
        )?;
        let body = self.get(url).await?;
        let (mangas, has_next_page) = parse_manga_list(&body, page)?;
        Ok(MangasPage {
            mangas: mangas.iter().map(HManga::to_smanga).collect(),
            has_next_page,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut details = if fetch_details {
            let body = self
                .get(format!("{}/__data.json", Self::manga_url(&manga)))
                .await?;
            HManga::to_smanga(&parse_manga(&body)?)
        } else {
            manga.clone()
        };
        details.initialized = true;
        let chapter = chapter_from(&details)?;
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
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
        let num_pages = chapter
            .memo
            .get("numPages")
            .and_then(Value::as_i64)
            .ok_or_else(|| SourceError::Other("missing numPages".to_owned()))?;
        let media_id = chapter
            .memo
            .get("mediaId")
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Other("missing mediaId".to_owned()))?;
        Ok((0..num_pages)
            .map(|page| Page {
                index: i32::try_from(page).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{IMG_URL}/{media_id}/pages/{}", page + 1)),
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

fn chapter_from(details: &SManga) -> Result<SChapter, SourceError> {
    let timestamp = details
        .memo
        .get("timestamp")
        .and_then(Value::as_i64)
        .ok_or_else(|| SourceError::Other("missing timestamp".to_owned()))?;
    let category = details
        .memo
        .get("category")
        .and_then(Value::as_str)
        .unwrap_or_default();
    Ok(SChapter {
        url: details.url.clone(),
        name: details.title.clone().unwrap_or_default(),
        chapter_number: -1.0,
        scanlator: Some(category.to_owned()),
        date_upload: timestamp,
        memo: details.memo.clone(),
        ..Default::default()
    })
}

fn append_query(url: &str, pairs: &[(&str, &str)]) -> Result<String, SourceError> {
    let mut url = url::Url::parse(url)
        .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
    url.query_pairs_mut().extend_pairs(pairs);
    Ok(url.into())
}
