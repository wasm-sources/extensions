#[cfg(target_arch = "wasm32")]
mod wasm;

mod filters;
use chrono::Datelike;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::Mutex;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
const BASE_URL: &str = "https://fropi.net";
pub struct Fropi {
    info: SourceInfo,
    net: Net,
    now: Clock,
    locked: AtomicBool,
    genres: Mutex<Vec<String>>,
    cursors: Mutex<[Option<(String, i32, String)>; 2]>,
}
impl Fropi {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 2_370_228_991_502_152_715,
                name: "Fropi".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Fropi ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.into()),
                home_url: Some(BASE_URL.into()),
            },
            net,
            now,
            locked: AtomicBool::default(),
            genres: Mutex::default(),
            cursors: Mutex::default(),
        }
    }
    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url).header("Referer", format!("{BASE_URL}/")))
            .await?
            .success()?
            .into_fetched())
    }
}
#[async_trait]
impl Source for Fropi {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|m| format!("{BASE_URL}/series/{}", m.url)),
            chapters
                .iter()
                .map(|c| {
                    Some(format!(
                        "{BASE_URL}/series/{}",
                        c.url.replacen('/', "/chapter/", 1)
                    ))
                })
                .collect(),
        ))
    }
    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::SwitchPreference {
            key: Some("show_locked".into()),
            title: Some("Show locked chapters".into()),
            summary: Some("Chapters that cost coins to unlock".into()),
            visible: true,
            enabled: true,
            current_value: Some(self.locked.load(Ordering::Relaxed)),
            default: false,
        }])
    }
    async fn set_preference(
        &self,
        pos: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let (0, PrefValue::Bool(value)) = (pos, value) {
            self.locked.store(value, Ordering::Relaxed);
        }
        self.preferences().await
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut genres = self.genres.lock().await;
        let out = filters::list(&genres, self.year());
        if genres.is_empty()
            && let Ok(data) = self.get::<Batch<String>>("genres").await
        {
            *genres = data.items;
            drop(genres);
        }
        Ok(out)
    }
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list("series?limit=50&sort=popularity", page).await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list("updates?limit=50", page).await
    }
    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && url.host_str() == Some("fropi.net")
            && let Some(slug) = url
                .path()
                .strip_prefix("/series/")
                .and_then(|p| p.split('/').next())
            && let Ok(series) = self.get::<Series>(&format!("series/{slug}")).await
        {
            let mut manga = series.manga();
            manga.initialized = true;
            return Ok(MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            });
        }
        let path = filters::path(query, filters, &self.genres.lock().await[..], self.year());
        self.list(&path, page).await
    }
    async fn manga_update(
        &self,
        mut manga: SManga,
        mut chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga.url.clone();
        if fetch_details {
            manga = self.get::<Series>(&format!("series/{slug}")).await?.manga();
        }
        manga.initialized = true;
        if fetch_chapters {
            let path = format!("series/{slug}/chapters?limit=50");
            let mut current = path.clone();
            let mut seen = HashSet::new();
            chapters.clear();
            loop {
                let batch: Batch<Chapter> = self.get(&current).await?;
                chapters.extend(
                    batch
                        .items
                        .into_iter()
                        .filter(|c| !c.access.locked || self.locked.load(Ordering::Relaxed))
                        .map(|c| c.chapter(&slug)),
                );
                let Some(cursor) = batch.next_cursor else {
                    break;
                };
                current = with_cursor(&path, &cursor);
                if !seen.insert(cursor) {
                    return Err(SourceError::Other("Repeated chapter cursor".into()));
                }
            }
        }
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (slug, id) = chapter
            .url
            .split_once('/')
            .ok_or_else(|| SourceError::Other("Invalid chapter".into()))?;
        let pages: Pages = self.get(&format!("series/{slug}/chapters/{id}")).await?;
        Ok(pages
            .pages
            .into_iter()
            .enumerate()
            .map(|(i, p)| Page {
                index: i32::try_from(i).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(p.url),
                music_key: None,
            })
            .collect())
    }
    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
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
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Batch<T> {
    items: Vec<T>,
    next_cursor: Option<String>,
}
#[derive(Deserialize)]
struct Media {
    url: String,
}
#[derive(Deserialize)]
struct Pages {
    pages: Vec<Media>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Series {
    slug: String,
    title: String,
    #[serde(default)]
    alt_titles: Vec<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    status: Option<String>,
    cover: Option<Media>,
    #[serde(default)]
    genres: Vec<String>,
    rating: Option<f64>,
    votes: Option<i64>,
    views: Option<i64>,
    likes: Option<i64>,
    year: Option<i32>,
    age_rating: Option<String>,
    description: Option<String>,
    #[serde(default)]
    authors: Vec<String>,
    #[serde(default)]
    artists: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    publishers: Vec<String>,
}
#[derive(Deserialize)]
struct Update {
    series: Series,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Chapter {
    id: String,
    number: f64,
    season: Option<i32>,
    title: Option<String>,
    translator: Option<String>,
    access: Access,
    published_at: Option<String>,
}
#[derive(Deserialize)]
struct Access {
    locked: bool,
}
impl Chapter {
    fn chapter(self, slug: &str) -> SChapter {
        let season = self
            .season
            .map_or_else(String::new, |s| format!("Season {s} "));
        let title = self.title.map_or_else(String::new, |s| format!(": {s}"));
        SChapter {
            url: format!("{slug}/{}", self.id),
            content_access: if self.access.locked {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            name: format!("{season}Chapter {}{title}", self.number),
            number: Some(ext_common::metadata::chapter_number_string(self.number)),
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "Only the legacy chapter_number field requires f32"
            )]
            chapter_number: self.number as f32,
            scanlator: self.translator,
            date_upload: self
                .published_at
                .as_deref()
                .and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok())
                .map_or(0, |d| d.timestamp_millis()),
            ..SChapter::default()
        }
    }
}
fn rating(value: f64, votes: Option<i64>) -> String {
    let halves = (0..10).take_while(|i| f64::from(*i) + 0.5 < value).count();
    let stars = format!(
        "{}{}{}",
        "★".repeat(halves / 2),
        "✬".repeat(halves % 2),
        "☆".repeat(5 - halves.div_ceil(2))
    );
    let number = format!("{:.2}", (value * 100.0).round() / 100.0);
    let votes = votes.map_or_else(String::new, |v| format!(" ({v})"));
    format!(
        "{stars} {}{votes}",
        number.trim_end_matches('0').trim_end_matches('.')
    )
}
impl Series {
    fn description(&self) -> Option<String> {
        let mut desc = ext_common::markdown::MarkdownDescription::default();
        let age = filters::AGES
            .iter()
            .skip(1)
            .find(|p| Some(p.1) == self.age_rating.as_deref())
            .map(|p| p.0.into());
        let info = [
            self.year.map(|v| v.to_string()),
            age,
            self.likes.map(|v| format!("{v} likes")),
            self.views.map(|v| format!("{v} views")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let header = self
            .rating
            .map(|v| rating(v, self.votes))
            .into_iter()
            .chain(Some(info).filter(|s| !s.is_empty()))
            .collect::<Vec<_>>()
            .join("\n");
        desc.info(&header);
        if let Some(s) = &self.description {
            desc.description_text(s);
        }
        desc.field("Publishers", Some(&self.publishers.join(", ")));
        desc.alt_titles(&self.alt_titles, "Alternative Names");
        desc.build()
    }
    fn manga(self) -> SManga {
        let description = self.description();
        let kind = filters::TYPES
            .iter()
            .find(|p| {
                self.kind
                    .as_ref()
                    .is_some_and(|s| s.eq_ignore_ascii_case(p.1))
            })
            .map(|p| p.0.into());
        let mut seen = HashSet::new();
        let genre = kind
            .into_iter()
            .chain(self.genres)
            .chain(self.tags)
            .filter(|s| seen.insert(s.to_lowercase()))
            .collect::<Vec<_>>()
            .join(", ");
        SManga {
            url: self.slug,
            title: Some(self.title),
            thumbnail_url: self.cover.map(|c| c.url),
            author: Some(self.authors.join(", ")).filter(|s| !s.is_empty()),
            artist: Some(self.artists.join(", ")).filter(|s| !s.is_empty()),
            original_language: self
                .kind
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            rating: self.rating.and_then(|score| {
                ext_common::metadata::rating_from_scale(
                    score,
                    10.0,
                    self.votes.and_then(|v| i32::try_from(v).ok()),
                )
            }),
            extra_info: [
                ("Year", self.year.map(|v| v.to_string())),
                ("Publishers", Some(self.publishers.join(", "))),
            ]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|v| !v.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.into(),
                        value,
                    })
            })
            .collect(),
            alt_titles: self.alt_titles,
            stats: ext_common::api::MangaStats {
                views: self.views,
                likes: self.likes,
                followers: None,
            },
            content_rating: match self.age_rating.as_deref() {
                Some("all_ages") => Some(ext_common::api::ContentRating::Everyone),
                Some("teen_13" | "teen_15" | "teen_16") => {
                    Some(ext_common::api::ContentRating::Teen)
                }
                Some("mature_18") => Some(ext_common::api::ContentRating::Mature),
                Some("adult_21") => Some(ext_common::api::ContentRating::Adults),
                _ => None,
            },
            description,
            genre: Some(genre).filter(|s| !s.is_empty()),
            status: match self
                .status
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str()
            {
                "ongoing" => 1,
                "completed" => 2,
                "hiatus" => 6,
                "cancelled" => 5,
                _ => 0,
            },
            ..SManga::default()
        }
    }
}
fn with_cursor(path: &str, cursor: &str) -> String {
    let arg = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("cursor", cursor)
        .finish();
    format!("{path}&{arg}")
}
impl Fropi {
    fn year(&self) -> i32 {
        chrono::DateTime::from_timestamp_millis((self.now)()).map_or(1970, |v| v.year())
    }
    async fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("https://api.fropi.net/v1/{path}")))
            .await?
            .success()?;
        serde_json::from_str(&response.text()).map_err(|e| SourceError::Other(e.to_string()))
    }
    async fn list(&self, path: &str, page: i32) -> Result<MangasPage, SourceError> {
        let updates = path.starts_with("updates");
        let slot = usize::from(updates);
        let mut current = path.to_owned();
        let mut start = 1;
        if let Some(Some((key, previous, cursor))) = self.cursors.lock().await.get(slot)
            && key == path
            && previous.checked_add(1) == Some(page)
        {
            start = page;
            current = with_cursor(path, cursor);
        }
        for i in start..=page {
            let batch = if updates {
                let data: Batch<Update> = self.get(&current).await?;
                Batch {
                    items: data.items.into_iter().map(|u| u.series).collect(),
                    next_cursor: data.next_cursor,
                }
            } else {
                self.get::<Batch<Series>>(&current).await?
            };
            if i == page {
                let has_next_page = batch.next_cursor.is_some();
                *self
                    .cursors
                    .lock()
                    .await
                    .get_mut(slot)
                    .ok_or(SourceError::NotFound)? =
                    batch.next_cursor.map(|token| (path.into(), page, token));
                return Ok(MangasPage {
                    mangas: batch.items.into_iter().map(Series::manga).collect(),
                    has_next_page,
                });
            }
            let Some(cursor) = batch.next_cursor else {
                break;
            };
            current = with_cursor(path, &cursor);
        }
        Ok(MangasPage {
            mangas: vec![],
            has_next_page: false,
        })
    }
}
