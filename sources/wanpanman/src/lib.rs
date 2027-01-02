#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::NaiveDate;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, STATUS_ONGOING, Source, SourceError, SourceInfo,
};
use ext_common::metadata::chapter_number_string;
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use unicode_normalization::UnicodeNormalization;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 4_511_633_211_886_190_799;
const BASE_URL: &str = "http://galaxyheavyblow.web.fc2.com";
const JAPAN_OFFSET_MS: i64 = 9 * 3600 * 1000;

static UPDATE_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\d{4}年\d{1,2}月\d{1,2}日)\s*([\d.]+)話更新").ok());

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImageSet {
    image_item_list: Vec<ImageItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImageItem {
    file_name: String,
}

pub struct Wanpanman {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl Wanpanman {
    #[must_use]
    pub fn new(net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ワンパンマン".to_owned(),
                lang: "ja".to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: "ワンパンマン (JA)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    fn create_manga(initialized: bool) -> SManga {
        SManga {
            url: "/".to_owned(),
            title: Some("ワンパンマン".to_owned()),
            thumbnail_url: Some(format!("{BASE_URL}/top.jpg")),
            author: Some("ONE".to_owned()),
            status: STATUS_ONGOING,
            initialized,
            ..Default::default()
        }
    }

    async fn get_chapter_list(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let manga_url = format!("{BASE_URL}{}", manga.url);
        let response = self.net.send(Request::get(&manga_url)).await?.success()?;
        let (decoded, _, _) = encoding_rs::SHIFT_JIS.decode(&response.body);
        let document = Html::parse_document(&decoded);
        let base = Url::parse(&manga_url).map_err(|error| SourceError::Other(error.to_string()))?;

        let full_text: String = document.root_element().text().collect();
        let normalized_text: String = full_text.nfkc().collect();
        let mut dates: HashMap<String, String> = HashMap::new();
        if let Some(regex) = UPDATE_REGEX.as_ref() {
            for cap in regex.captures_iter(&normalized_text) {
                if let (Some(date), Some(num_str)) = (cap.get(1), cap.get(2))
                    && let Ok(num) = num_str.as_str().parse::<f64>()
                {
                    dates.insert(chapter_number_string(num), date.as_str().to_owned());
                }
            }
        }

        let selector = Selector::parse("a[href*=fc2-imageviewer]")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mut chapters = Vec::new();
        for link in document.select(&selector) {
            let Some(href) = link.attr("href") else {
                continue;
            };
            let Ok(viewer) = base.join(href) else {
                continue;
            };
            let aid = query_param(&viewer, "aid").unwrap_or_default();
            let iid = query_param(&viewer, "iid").unwrap_or_default();
            let text = link_text(&link);
            let normalized: String = text.nfkc().collect();
            let stripped = normalized
                .strip_prefix('第')
                .and_then(|rest| rest.strip_suffix('話'))
                .unwrap_or(&normalized);
            let parsed_number = stripped.parse::<f64>().ok();
            let chapter_number = parsed_number.map_or(-1.0, f64_to_f32);
            let number_key = parsed_number.map(chapter_number_string);
            let date_upload = number_key
                .as_deref()
                .and_then(|key| dates.get(key))
                .and_then(|raw| parse_japan_date(raw))
                .unwrap_or(0);
            chapters.push(SChapter {
                url: format!("{aid}/{iid}"),
                name: text,
                chapter_number,
                date_upload,
                number: number_key,
                ..Default::default()
            });
        }
        chapters.reverse();
        Ok(chapters)
    }
}

fn link_text(element: &scraper::ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn query_param(url: &Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

fn parse_japan_date(raw: &str) -> Option<i64> {
    let date = NaiveDate::parse_from_str(raw.trim(), "%Y年%m月%d日").ok()?;
    let dt = date.and_hms_opt(0, 0, 0)?;
    Some(dt.and_utc().timestamp_millis() - JAPAN_OFFSET_MS)
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "chapter numbers fit within f32 precision"
)]
const fn f64_to_f32(value: f64) -> f32 {
    value as f32
}

#[async_trait]
impl Source for Wanpanman {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search(page, "", &[]).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Other("Unsupported".to_owned()))
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let trimmed = query.trim();
        let manga = Self::create_manga(false);
        let mangas = if manga.title.as_deref().unwrap_or_default().contains(trimmed) {
            vec![manga]
        } else {
            Vec::new()
        };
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
        let updated_manga = if fetch_details {
            Self::create_manga(true)
        } else {
            manga.clone()
        };
        let updated_chapters = if fetch_chapters {
            self.get_chapter_list(&manga).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|item| format!("{BASE_URL}{}", item.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                let (aid, iid) = chapter.url.split_once('/')?;
                Some(format!("{BASE_URL}/fc2-imageviewer/?aid={aid}&iid={iid}"))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let folder = format!("{BASE_URL}/fc2-imageviewer/{}", chapter.url);
        let response = self
            .net
            .send(Request::get(format!("{folder}/metadata.json")))
            .await?
            .success()?;
        let image_set: ImageSet = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(image_set
            .image_item_list
            .into_iter()
            .enumerate()
            .map(|(index, item)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{folder}/{}", item.file_name)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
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

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Ok(false);
        };
        Ok(parsed.host_str() == Some("galaxyheavyblow.web.fc2.com"))
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        if !self.is_resolvable(url).await? {
            return Err(SourceError::NotFound);
        }
        Ok(ResolvedResource::Manga {
            manga: Self::create_manga(false),
            chapter: None,
        })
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
}
