#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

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
use url::Url;

type ProgressTx = tokio::sync::mpsc::Sender<i32>;

const BASE_URL: &str = "https://blossom-scans.com";
const SORT: &[(&str, &str)] = &[
    ("Popularité", "popularity"),
    ("Récents", "recents"),
    ("Nouvelles séries", "new"),
    ("A - Z", "alphabetical"),
    ("🌸 Blossom", "blossom"),
];
const STATUS: &[(&str, &str)] = &[
    ("Tous", ""),
    ("En cours", "ongoing"),
    ("Terminé", "completed"),
];

#[derive(Deserialize)]
struct Listing {
    data: Vec<Series>,
    pagination: Pagination,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pagination {
    page: i32,
    total_pages: i32,
}

#[derive(Deserialize)]
struct Series {
    slug: String,
    title: String,
    cover: Option<String>,
}

impl Series {
    fn into_manga(self) -> SManga {
        SManga {
            url: self.slug,
            title: Some(self.title),
            thumbnail_url: self.cover.as_deref().map(image),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct Details {
    #[serde(flatten)]
    series: Series,
    synopsis: Option<String>,
    status: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    #[serde(default)]
    genres: Vec<Genre>,
    chapters: Vec<Chapter>,
}

#[derive(Deserialize)]
struct Genre {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Chapter {
    number: f32,
    #[serde(rename = "chapterId")]
    id: String,
    title: Option<String>,
    pages: String,
    #[serde(default)]
    is_premium: bool,
    free_at: Option<String>,
    published_at: Option<String>,
}

impl Chapter {
    fn is_locked(&self, now: i64) -> bool {
        let until = self.free_at.as_deref().map_or(0, timestamp);
        self.is_premium && (until <= 0 || now <= until)
    }

    fn into_chapter(self, slug: &str, locked: bool) -> SChapter {
        let number = self.number.to_string();
        let prefix = if locked { "🔒 " } else { "" };
        let mut name = format!("{prefix}Chapitre {number}");
        if let Some(title) = self.title {
            name.push_str(" - ");
            name.push_str(&title);
        }
        SChapter {
            url: self.id,
            name,
            chapter_number: self.number,
            date_upload: self.published_at.as_deref().map_or(0, timestamp),
            memo: [
                ("mangaSlug".into(), Value::from(slug)),
                ("number".into(), Value::from(number)),
            ]
            .into_iter()
            .collect(),
            ..SChapter::default()
        }
    }
}

fn timestamp(value: &str) -> i64 {
    DateTime::parse_from_rfc3339(value).map_or(0, |date| date.timestamp_millis())
}

fn image(path: &str) -> String {
    if path.starts_with("http") {
        path.into()
    } else {
        format!("{BASE_URL}/{}", path.strip_prefix('/').unwrap_or(path))
    }
}

fn select(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.into(),
        values: options.iter().map(|&(label, _)| label.into()).collect(),
        default: 0,
    }
}

fn selected<'a>(filters: &[FilterChange], position: i32, options: &'a [(&str, &str)]) -> &'a str {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| usize::try_from(change.select_state?).ok())
        .and_then(|index| options.get(index))
        .or_else(|| options.first())
        .map_or("", |&(_, value)| value)
}

fn memo<'a>(chapter: &'a SChapter, key: &str) -> &'a str {
    chapter
        .memo
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn chapter_url(chapter: &SChapter) -> String {
    format!(
        "{BASE_URL}/serie/{}/chapitre/{}",
        memo(chapter, "mangaSlug"),
        memo(chapter, "number")
    )
}

pub struct BlossomScans {
    info: SourceInfo,
    net: Net,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    hide_premium: AtomicBool,
    showed_filter_hint: AtomicBool,
    genres: OnceCell<Vec<String>>,
}

impl BlossomScans {
    #[must_use]
    pub fn new(net: Net, now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            net,
            now,
            hide_premium: AtomicBool::new(true),
            showed_filter_hint: AtomicBool::new(false),
            genres: OnceCell::new(),
            info: SourceInfo {
                id: 5_819_845_963_401_393_451,
                name: "Blossom Scans".into(),
                lang: "fr".into(),
                supports_latest: true,
                is_configurable: true,
                display_name: "Blossom Scans (FR)".into(),
                base_url: Some(BASE_URL.into()),
                home_url: Some(BASE_URL.into()),
            },
        }
    }

    async fn json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self
            .net
            .send(
                Request::get(url)
                    .header("Accept", "application/json")
                    .header("Referer", format!("{BASE_URL}/")),
            )
            .await?
            .success()?;
        serde_json::from_slice(&response.body).map_err(|err| SourceError::Other(err.to_string()))
    }

    async fn genres(&self) -> Result<&[String], SourceError> {
        self.genres
            .get_or_try_init(|| async { self.json(&format!("{BASE_URL}/api/genres")).await })
            .await
            .map(Vec::as_slice)
    }

    async fn list(
        &self,
        page: i32,
        sort: &str,
        search: &str,
        status: &str,
        genres: &str,
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/api/series"))
            .map_err(|err| SourceError::Other(err.to_string()))?;
        {
            let mut params = url.query_pairs_mut();
            params
                .append_pair("page", &page.to_string())
                .append_pair("limit", "36")
                .append_pair("sort", sort);
            for (key, value) in [("search", search), ("status", status), ("genres", genres)] {
                if !value.is_empty() {
                    params.append_pair(key, value);
                }
            }
        }
        let listing: Listing = self.json(&url.as_str().replace('+', "%20")).await?;
        Ok(MangasPage {
            mangas: listing.data.into_iter().map(Series::into_manga).collect(),
            has_next_page: listing.pagination.page < listing.pagination.total_pages,
        })
    }

    async fn details(&self, slug: &str) -> Result<Details, SourceError> {
        self.json(&format!("{BASE_URL}/api/series/{slug}")).await
    }

    async fn selected_genres(&self, filters: &[FilterChange]) -> Result<String, SourceError> {
        let mut indices: Vec<usize> = filters
            .iter()
            .filter(|change| change.position == 2)
            .filter_map(|change| change.group_change.as_deref())
            .filter(|change| change.check_box_state == Some(true))
            .filter_map(|change| usize::try_from(change.position).ok())
            .collect();
        if indices.is_empty() {
            return Ok(String::new());
        }
        indices.sort_unstable();
        indices.dedup();
        let genres = self.genres().await?;
        Ok(indices
            .into_iter()
            .filter_map(|index| genres.get(index).map(String::as_str))
            .collect::<Vec<_>>()
            .join(","))
    }
}

#[async_trait]
impl Source for BlossomScans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, "popularity", "", "", "").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, "recents", "", "", "").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && url.host_str() == Some("blossom-scans.com")
            && let Some(mut parts) = url.path_segments()
            && parts
                .next()
                .is_some_and(|part| part.eq_ignore_ascii_case("serie"))
            && let Some(slug) = parts.next().filter(|slug| !slug.is_empty())
        {
            let mut manga = self
                .details(slug)
                .await?
                .into_update((self.now)(), true)
                .manga;
            manga.url = slug.into();
            return Ok(MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            });
        }
        let genres = self.selected_genres(filters).await?;
        self.list(
            page,
            selected(filters, 0, SORT),
            query.trim(),
            selected(filters, 1, STATUS),
            &genres,
        )
        .await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut filters = vec![select("Trier par", SORT), select("Statut", STATUS)];
        if self.showed_filter_hint.swap(true, Ordering::Relaxed) {
            let genres = self.genres().await?;
            if !genres.is_empty() {
                filters.push(Filter::Group {
                    name: "Genres".into(),
                    filters: genres
                        .iter()
                        .map(|name| Filter::CheckBox {
                            name: name.clone(),
                            default: false,
                        })
                        .collect(),
                });
            }
        } else {
            filters.extend([
                Filter::Separator {
                    name: String::new(),
                },
                Filter::Header {
                    name: "Tap 'Reset' to load filters".into(),
                },
            ]);
        }
        Ok(filters)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::SwitchPreference {
            key: Some("pref_hide_premium".into()),
            title: Some("Masquer les chapitres premium".into()),
            summary: Some("Masquer les chapitres verrouillés en accès anticipé payant".into()),
            visible: true,
            enabled: true,
            current_value: Some(self.hide_premium.load(Ordering::Relaxed)),
            default: true,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(value) = value
        {
            self.hide_premium.store(value, Ordering::Relaxed);
        }
        self.preferences().await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        Ok(self
            .details(&manga.url)
            .await?
            .into_update((self.now)(), self.hide_premium.load(Ordering::Relaxed)))
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|item| format!("{BASE_URL}/serie/{}", item.url)),
            chapters
                .iter()
                .map(|chapter| Some(chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let details = self.details(memo(chapter, "mangaSlug")).await?;
        let Some(entry) = details
            .chapters
            .iter()
            .find(|entry| entry.id == chapter.url)
        else {
            return Ok(Vec::new());
        };
        let urls: Vec<String> = serde_json::from_str(&entry.pages).unwrap_or_default();
        let url = chapter_url(chapter);
        Ok(urls
            .iter()
            .enumerate()
            .map(|(index, path)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: url.clone(),
                image_url: Some(image(path)),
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
            let _ = sender.send(100).await;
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
}

impl Details {
    fn into_update(self, now: i64, hide_premium: bool) -> MangaUpdate {
        let chapters = self
            .chapters
            .into_iter()
            .filter_map(|chapter| {
                let locked = chapter.is_locked(now);
                (!locked || !hide_premium).then(|| chapter.into_chapter(&self.series.slug, locked))
            })
            .collect();
        let mut manga = self.series.into_manga();
        manga.initialized = true;
        manga.description = self.synopsis;
        manga.author = self.author;
        manga.artist = self.artist;
        let genre = self
            .genres
            .into_iter()
            .map(|item| item.name)
            .collect::<Vec<_>>()
            .join(", ");
        manga.genre = (!genre.trim().is_empty()).then_some(genre);
        manga.status = match self
            .status
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "ongoing" => 1,
            "completed" => 2,
            "hiatus" => 6,
            _ => 0,
        };
        MangaUpdate { manga, chapters }
    }
}
