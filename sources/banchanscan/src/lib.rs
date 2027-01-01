#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::OnceCell;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};
use url::Url;

type ProgressTx = tokio::sync::mpsc::Sender<i32>;

const BASE_URL: &str = "https://banchanscan.fr";
const PAGE_SIZE: usize = 20;
const CHAPTER_FIELDS: &str =
    "id,webtoon_id,chapter_number,season,chapter_title,published_at,created_at,uploader_name";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Home {
    webtoons: Vec<Webtoon>,
    daily_top_views: Vec<ViewCount>,
    published_webtoon_ids: HashSet<String>,
}

#[derive(Deserialize)]
struct ViewCount {
    webtoon_id: String,
    view_count: String,
}

#[derive(Deserialize)]
struct Genre {
    name: String,
}

#[derive(Deserialize)]
struct Webtoon {
    id: String,
    title: String,
    alt_title: Option<String>,
    status: String,
    description: Option<String>,
    genres: Vec<String>,
    cover_url: Option<String>,
    is_adult: bool,
    author: Option<String>,
    artist: Option<String>,
    demographic: Option<String>,
    updated_at: String,
}

impl Webtoon {
    fn into_manga(self) -> SManga {
        let mut genres = self.genres;
        genres.extend(self.demographic);
        if self.is_adult {
            genres.push("Adulte".into());
        }
        SManga {
            url: self.id,
            title: Some(self.title),
            thumbnail_url: self.cover_url,
            artist: self.artist,
            author: self.author,
            description: self.description,
            genre: Some(genres.join(", ")),
            status: match self.status.as_str() {
                "En cours" => 1,
                "Terminé" => 2,
                "En pause" => 6,
                "Licenciée" => 3,
                _ => 0,
            },
            ..SManga::default()
        }
    }

    fn matches(&self, query: &str, genres: &[&str]) -> bool {
        (query.is_empty()
            || fold_accents(&self.title).contains(query)
            || self
                .alt_title
                .as_deref()
                .is_some_and(|title| fold_accents(title).contains(query)))
            && genres
                .iter()
                .all(|genre| self.genres.iter().any(|candidate| candidate == genre))
    }
}

#[derive(Deserialize)]
struct Chapter {
    id: String,
    webtoon_id: String,
    #[serde(rename = "chapter_number")]
    number: String,
    season: String,
    #[serde(rename = "chapter_title")]
    title: Option<String>,
    published_at: Option<String>,
    created_at: Option<String>,
    uploader_name: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    kind: String,
    side_story_number: Option<i32>,
    ending: Option<String>,
}

impl Chapter {
    fn number(&self) -> f32 {
        self.number.parse().unwrap_or(-1.0)
    }

    fn season(&self) -> i32 {
        self.season.parse().unwrap_or(0)
    }

    fn name(&self, show_season: bool) -> String {
        let cleaned = self
            .title
            .as_deref()
            .unwrap_or_default()
            .replace('\u{2063}', "");
        let (text, meta) = cleaned.split_once("banchan:").map_or_else(
            || (cleaned.as_str(), Metadata::default()),
            |(text, encoded)| {
                let encoded = encoded.replace('+', " ");
                let decoded = percent_encoding::percent_decode_str(&encoded).decode_utf8_lossy();
                (text, serde_json::from_str(&decoded).unwrap_or_default())
            },
        );
        if meta.kind == "side_story"
            && let Some(number) = meta.side_story_number
        {
            return format!("Side Story {number}");
        }
        let mut name = if show_season && !self.season.trim().is_empty() {
            format!("Saison {} · Chapitre {}", self.season, self.number)
        } else {
            format!("Chapitre {}", self.number)
        };
        if !text.trim().is_empty() && text != self.number {
            name.push_str(" : ");
            name.push_str(text);
        }
        match meta.kind.as_str() {
            "faq" => name.push_str(" · FAQ"),
            "bonus" => name.push_str(" · Chapitre bonus"),
            _ => {}
        }
        match meta.ending.as_deref() {
            Some("main_story") => name.push_str(" · Fin de l'histoire principale"),
            Some("full_story") => name.push_str(" · Fin de l'histoire"),
            Some("season_end") => {
                name.push_str(" · Fin de la saison");
                if !self.season.trim().is_empty() {
                    name.push(' ');
                    name.push_str(&self.season);
                }
            }
            _ => {}
        }
        name
    }

    fn into_chapter(self, manga_slug: &str, show_season: bool) -> SChapter {
        SChapter {
            name: self.name(show_season),
            chapter_number: self.number(),
            url: self.id,
            date_upload: self
                .published_at
                .or(self.created_at)
                .as_deref()
                .and_then(|date| DateTime::parse_from_rfc3339(date).ok())
                .map_or(0, |date| date.timestamp_millis()),
            scanlator: self.uploader_name,
            memo: [("mangaSlug".into(), Value::from(manga_slug))]
                .into_iter()
                .collect(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct ChapterPage {
    image_url: String,
    sort_order: i32,
}

fn fold_accents(text: &str) -> String {
    text.nfd()
        .filter(|&ch| !is_combining_mark(ch))
        .collect::<String>()
        .to_lowercase()
}

fn slug(text: &str) -> String {
    fold_accents(text)
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

fn manga_slug(manga: &SManga) -> String {
    slug(manga.title.as_deref().unwrap_or_default())
}

fn offset(page: i32) -> usize {
    usize::try_from(page.saturating_sub(1))
        .unwrap_or(0)
        .saturating_mul(PAGE_SIZE)
}

fn paginate(webtoons: Vec<Webtoon>, page: i32) -> MangasPage {
    let start = offset(page);
    MangasPage {
        has_next_page: webtoons.len() > start.saturating_add(PAGE_SIZE),
        mangas: webtoons
            .into_iter()
            .skip(start)
            .take(PAGE_SIZE)
            .map(Webtoon::into_manga)
            .collect(),
    }
}

pub struct BanchanScan {
    info: SourceInfo,
    net: Net,
    showed_filter_hint: AtomicBool,
    genres: OnceCell<Vec<Genre>>,
}

impl BanchanScan {
    #[must_use]
    pub fn new(net: Net) -> Self {
        Self {
            net,
            showed_filter_hint: AtomicBool::new(false),
            genres: OnceCell::new(),
            info: SourceInfo {
                id: 8_593_333_389_489_308_586,
                name: "Banchan Scan".into(),
                lang: "fr".into(),
                supports_latest: true,
                is_configurable: false,
                display_name: "Banchan Scan (FR)".into(),
                base_url: Some(BASE_URL.into()),
                home_url: Some(BASE_URL.into()),
            },
        }
    }

    async fn json<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, SourceError> {
        let response = self
            .net
            .send(
                Request::get(format!("{BASE_URL}{path}"))
                    .header("Accept", "application/json")
                    .header("Referer", format!("{BASE_URL}/")),
            )
            .await?
            .success()?;
        serde_json::from_slice(&response.body).map_err(|err| SourceError::Other(err.to_string()))
    }

    async fn genres(&self) -> Result<&[Genre], SourceError> {
        self.genres
            .get_or_try_init(|| async {
                self.json("/api/data/genres?select=name&order=name.asc&limit=500")
                    .await
            })
            .await
            .map(Vec::as_slice)
    }

    async fn chapters(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters: Vec<Chapter> = self
            .json(&format!(
                "/api/data/chapters?select={CHAPTER_FIELDS}&webtoon_id=eq.{}&status=eq.published",
                manga.url
            ))
            .await?;
        let seasons: HashSet<&str> = chapters
            .iter()
            .map(|chapter| chapter.season.as_str())
            .filter(|season| !season.trim().is_empty())
            .collect();
        let show_season = seasons.len() > 1;
        chapters.sort_by(|a, b| {
            b.season()
                .cmp(&a.season())
                .then_with(|| b.number().total_cmp(&a.number()))
        });
        let slug = manga_slug(manga);
        Ok(chapters
            .into_iter()
            .map(|chapter| chapter.into_chapter(&slug, show_season))
            .collect())
    }
}

#[async_trait]
impl Source for BanchanScan {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let home: Home = self.json("/api/home-data").await?;
        let counts: HashMap<String, i32> = home
            .daily_top_views
            .into_iter()
            .map(|row| (row.webtoon_id, row.view_count.parse().unwrap_or(0)))
            .collect();
        let mut webtoons: Vec<Webtoon> = home
            .webtoons
            .into_iter()
            .filter(|item| home.published_webtoon_ids.contains(&item.id))
            .collect();
        webtoons.sort_by(|a, b| {
            counts
                .get(&b.id)
                .copied()
                .unwrap_or(0)
                .cmp(&counts.get(&a.id).copied().unwrap_or(0))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        Ok(paginate(webtoons, page))
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let chapters: Vec<Chapter> = self.json(&format!("/api/data/chapters?select={CHAPTER_FIELDS}&status=eq.published&order=published_at.desc.nullslast,created_at.desc&limit={PAGE_SIZE}&offset={}", offset(page))).await?;
        if chapters.is_empty() {
            return Ok(MangasPage::default());
        }
        let mut seen = HashSet::new();
        let ids: Vec<&str> = chapters
            .iter()
            .map(|chapter| chapter.webtoon_id.as_str())
            .filter(|id| seen.insert(*id))
            .collect();
        let webtoons: Vec<Webtoon> = self
            .json(&format!(
                "/api/data/webtoons?select=*&id=in.({})",
                ids.join(",")
            ))
            .await?;
        let mut by_id: HashMap<String, Webtoon> = webtoons
            .into_iter()
            .map(|item| (item.id.clone(), item))
            .collect();
        Ok(MangasPage {
            mangas: ids
                .into_iter()
                .filter_map(|id| by_id.remove(id))
                .map(Webtoon::into_manga)
                .collect(),
            has_next_page: chapters.len() == PAGE_SIZE,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let home: Home = self.json("/api/home-data").await?;
        if let Ok(url) = Url::parse(query.trim())
            && url.host_str() == Some("banchanscan.fr")
            && let Some(mut parts) = url.path_segments()
            && parts.next() == Some("webtoon")
            && let Some(wanted) = parts.next()
        {
            let mangas = home
                .webtoons
                .into_iter()
                .find(|webtoon| slug(&webtoon.title) == wanted)
                .map(Webtoon::into_manga)
                .into_iter()
                .collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let indices: Vec<usize> = filters
            .iter()
            .filter(|change| change.position == 0)
            .filter_map(|change| change.group_change.as_deref())
            .filter(|change| change.check_box_state == Some(true))
            .filter_map(|change| usize::try_from(change.position).ok())
            .collect();
        let mut genres = Vec::new();
        if !indices.is_empty() {
            let available = self.genres().await?;
            genres.extend(
                indices
                    .into_iter()
                    .filter_map(|index| available.get(index))
                    .map(|genre| genre.name.as_str()),
            );
        }
        let query = fold_accents(query.trim());
        let mut webtoons: Vec<Webtoon> = home
            .webtoons
            .into_iter()
            .filter(|item| {
                home.published_webtoon_ids.contains(&item.id) && item.matches(&query, &genres)
            })
            .collect();
        webtoons.sort_by(|a, b| a.title.encode_utf16().cmp(b.title.encode_utf16()));
        Ok(paginate(webtoons, page))
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if !self.showed_filter_hint.swap(true, Ordering::Relaxed) {
            return Ok(vec![Filter::Header {
                name: "Tap 'Reset' to load filters".into(),
            }]);
        }
        let genres = self.genres().await?;
        if genres.is_empty() {
            return Ok(Vec::new());
        }
        Ok(vec![Filter::Group {
            name: "Genres".into(),
            filters: genres
                .iter()
                .map(|genre| Filter::CheckBox {
                    name: genre.name.clone(),
                    default: false,
                })
                .collect(),
        }])
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        mut chapters: Vec<SChapter>,
        details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if fetch_chapters {
            chapters = self.chapters(&manga).await?;
        }
        if details {
            let webtoons: Vec<Webtoon> = self
                .json(&format!(
                    "/api/data/webtoons?select=*&id=eq.{}&limit=1",
                    manga.url
                ))
                .await?;
            manga = webtoons
                .into_iter()
                .next()
                .ok_or_else(|| SourceError::Other("Webtoon not found".into()))?
                .into_manga();
        }
        manga.initialized = true;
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
        Ok((
            manga.map(|item| format!("{BASE_URL}/webtoon/{}", manga_slug(item))),
            chapters
                .iter()
                .map(|chapter| {
                    let slug = chapter
                        .memo
                        .get("mangaSlug")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    Some(format!(
                        "{BASE_URL}/webtoon/{slug}/chapitre_{}",
                        chapter.chapter_number
                    ))
                })
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let pages: Vec<ChapterPage> = self.json(&format!("/api/data/chapter_pages?select=image_url,sort_order&chapter_id=eq.{}&order=sort_order.asc", chapter.url)).await?;
        Ok(pages
            .into_iter()
            .map(|page| Page {
                index: page.sort_order,
                image_url: Some(page.image_url),
                ..Page::default()
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".into()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url).header("Referer", format!("{BASE_URL}/")))
            .await?
            .success()?
            .into_fetched())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}
