pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    ContentAccess, ContentRating, Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page,
    PrefValue, Preference, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::metadata::chapter_number_string;
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::OnceCell;
use url::Url;

use crate::sites::Site;

type ProgressTx = tokio::sync::mpsc::Sender<i32>;
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SORT_VALUES: &[&str] = &[
    "popularity",
    "favorites",
    "recent",
    "new",
    "alphabetical",
    "blossom",
    "premium",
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
    id: String,
    slug: String,
    title: String,
    cover: Option<String>,
}

impl Series {
    fn into_manga(self, base_url: &str) -> SManga {
        let mut memo = Map::new();
        memo.insert("id".to_owned(), Value::String(self.id));
        SManga {
            url: self.slug,
            title: Some(self.title.trim().to_owned()),
            thumbnail_url: self
                .cover
                .as_deref()
                .map(|src| resolve_image(base_url, src)),
            memo,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Details {
    id: String,
    slug: String,
    title: String,
    cover: Option<String>,
    synopsis: Option<String>,
    alt_title: Option<String>,
    original_name: Option<String>,
    status: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    team: Option<Vec<String>>,
    #[serde(default)]
    genres: Vec<Genre>,
    #[serde(default)]
    adult_content: bool,
    chapters: Vec<Chapter>,
}

impl Details {
    fn alt_titles(&self) -> Vec<String> {
        let main = self.title.trim();
        let mut out = Vec::new();
        if let Some(orig) = &self.original_name {
            let trimmed = orig.trim();
            if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case(main) {
                out.push(trimmed.to_owned());
            }
        }
        if let Some(alt) = &self.alt_title {
            for part in alt.split([',', '•', '·']) {
                let trimmed = part.trim();
                if !trimmed.is_empty()
                    && !trimmed.eq_ignore_ascii_case(main)
                    && !out.iter().any(|existing| existing == trimmed)
                {
                    out.push(trimmed.to_owned());
                }
            }
        }
        out
    }

    fn build_description(&self) -> Option<String> {
        let mut builder = ext_common::markdown::MarkdownDescription::default();
        if let Some(synopsis) = &self.synopsis {
            builder.description_text(synopsis);
        }
        let alts = self.alt_titles();
        if !alts.is_empty() {
            builder.alt_titles(&alts, "Titres alternatifs");
        }
        builder.build()
    }

    fn to_manga(&self, base_url: &str) -> SManga {
        let mut memo = Map::new();
        memo.insert("id".to_owned(), Value::String(self.id.clone()));
        let genres: Vec<&str> = self.genres.iter().map(|g| g.name.as_str()).collect();
        let status = match self.status.as_deref().map(str::to_lowercase).as_deref() {
            Some("ongoing") => 1,
            Some("completed") => 2,
            Some("hiatus") => 6,
            _ => 0,
        };
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.trim().to_owned()),
            thumbnail_url: self
                .cover
                .as_deref()
                .map(|src| resolve_image(base_url, src)),
            description: self.build_description(),
            alt_titles: self.alt_titles(),
            author: self.author.clone(),
            artist: self.artist.clone(),
            genre: (!genres.is_empty()).then(|| genres.join(", ")),
            status,
            content_rating: self.adult_content.then_some(ContentRating::Adults),
            initialized: true,
            memo,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct Genre {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Chapter {
    number: f64,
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
    fn is_locked(&self, now_ms: i64) -> bool {
        if !self.is_premium {
            return false;
        }
        let until = self
            .free_at
            .as_deref()
            .and_then(parse_iso_ms)
            .filter(|ts| *ts > 0);
        match until {
            Some(ts) => now_ms <= ts,
            None => true,
        }
    }

    fn to_chapter(&self, slug: &str, scanlator: Option<String>, now_ms: i64) -> SChapter {
        let locked = self.is_locked(now_ms);
        let num_str = chapter_number_string(self.number);
        let mut name = String::from("Chapitre ");
        name.push_str(&num_str);
        if let Some(title) = &self.title {
            name.push_str(" - ");
            name.push_str(title);
        }
        let mut memo = Map::new();
        memo.insert("mangaSlug".to_owned(), Value::String(slug.to_owned()));
        memo.insert("number".to_owned(), Value::String(num_str));
        if locked {
            memo.insert("locked".to_owned(), Value::Bool(true));
        }
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is f32"
        )]
        let chapter_number = if self.number.is_finite() {
            self.number as f32
        } else {
            -1.0
        };
        SChapter {
            url: self.id.clone(),
            name,
            chapter_number,
            scanlator,
            date_upload: self
                .published_at
                .as_deref()
                .and_then(parse_iso_ms)
                .unwrap_or(0),
            memo,
            number: Some(chapter_number_string(self.number)),
            content_access: if locked {
                ContentAccess::Locked
            } else {
                ContentAccess::Open
            },
            ..Default::default()
        }
    }

    fn page_urls(&self, base_url: &str) -> Result<Vec<String>, SourceError> {
        let raw: Vec<String> = serde_json::from_str(&self.pages)
            .map_err(|err| SourceError::Other(format!("chapter pages json: {err}")))?;
        Ok(raw
            .into_iter()
            .map(|src| resolve_image(base_url, &src))
            .collect())
    }
}

fn parse_iso_ms(raw: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

fn resolve_image(base_url: &str, src: &str) -> String {
    if src.starts_with("http") {
        src.to_owned()
    } else if src.starts_with('/') {
        format!("{base_url}{src}")
    } else {
        format!("{base_url}/{src}")
    }
}

pub struct BlossomScans {
    site: Site,
    info: SourceInfo,
    net: Net,
    now: Clock,
    hide_premium: AtomicBool,
    genres: OnceCell<Vec<String>>,
}

impl BlossomScans {
    #[must_use]
    pub fn new(site: Site, net: Net, now: Clock) -> Self {
        let info = SourceInfo {
            id: site.id,
            name: site.name.clone(),
            lang: site.lang.clone(),
            supports_latest: true,
            is_configurable: true,
            display_name: format!("{} ({})", site.name, site.lang.to_uppercase()),
            base_url: Some(site.base_url.clone()),
            home_url: Some(site.base_url.clone()),
        };
        Self {
            site,
            info,
            net,
            now,
            hide_premium: AtomicBool::new(true),
            genres: OnceCell::new(),
        }
    }

    async fn series_page(
        &self,
        page: i32,
        query: &str,
        sort: &str,
        status: &str,
        genres: &str,
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{}/api/series", self.site.base_url))
            .map_err(|err| SourceError::Other(format!("invalid url: {err}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &page.to_string());
            pairs.append_pair("limit", "36");
            pairs.append_pair("sort", sort);
            if !query.is_empty() {
                pairs.append_pair("search", query);
            }
            if !status.is_empty() {
                pairs.append_pair("status", status);
            }
            if !genres.is_empty() {
                pairs.append_pair("genres", genres);
            }
        }
        let resp = self
            .net
            .send(Request::get(url.to_string()))
            .await?
            .success()?;
        let listing: Listing = serde_json::from_str(&resp.text())
            .map_err(|err| SourceError::Other(format!("series json: {err}")))?;
        let mangas = listing
            .data
            .into_iter()
            .map(|s| s.into_manga(&self.site.base_url))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: listing.pagination.page < listing.pagination.total_pages,
        })
    }

    async fn fetch_series(&self, slug: &str) -> Result<Details, SourceError> {
        let url = format!("{}/api/series/{slug}", self.site.base_url);
        let resp = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&resp.text())
            .map_err(|err| SourceError::Other(format!("details json: {err}")))
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some("pref_hide_premium".to_owned()),
            title: Some("Masquer les chapitres premium".to_owned()),
            summary: Some("Masquer les chapitres verrouillés en accès anticipé payant".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.hide_premium.load(Ordering::Relaxed)),
            default: true,
        }]
    }
}

#[async_trait]
impl Source for BlossomScans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.series_page(page, "", "popularity", "", "").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.series_page(page, "", "recent", "", "").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut sort = "popularity";
        let mut status = "";
        let mut genre_names: Vec<String> = Vec::new();
        let cached_genres = self.genres.get();
        for change in filters {
            match change.position {
                0 => {
                    if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok())
                        && let Some(val) = SORT_VALUES.get(idx)
                    {
                        sort = val;
                    }
                }
                1 => {
                    if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok())
                        && let Some((_, val)) = STATUS.get(idx)
                    {
                        status = val;
                    }
                }
                2 => {
                    if let Some(group) = &change.group_change
                        && group.check_box_state == Some(true)
                        && let Some(genres) = cached_genres
                        && let Some(idx) = usize::try_from(group.position).ok()
                        && let Some(name) = genres.get(idx)
                    {
                        genre_names.push(name.clone());
                    }
                }
                _ => {}
            }
        }
        let genres = genre_names.join(",");
        self.series_page(page, query.trim(), sort, status, &genres)
            .await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let genres = self.genres.get().map(Vec::as_slice);
        let sort_labels = vec![
            "Popularité".to_owned(),
            "Favoris".to_owned(),
            "Récents".to_owned(),
            "Nouvelles séries".to_owned(),
            "A - Z".to_owned(),
            format!("🌸 {}", self.site.name),
            "👑 VIP".to_owned(),
        ];
        let mut out = vec![
            Filter::Select {
                name: "Trier par".to_owned(),
                values: sort_labels,
                default: 0,
            },
            Filter::Select {
                name: "Statut".to_owned(),
                values: STATUS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ];
        match genres {
            Some(list) if !list.is_empty() => {
                out.push(Filter::Group {
                    name: "Genres".to_owned(),
                    filters: list
                        .iter()
                        .map(|g| Filter::CheckBox {
                            name: g.clone(),
                            default: false,
                        })
                        .collect(),
                });
            }
            None => {
                out.push(Filter::Separator {
                    name: String::new(),
                });
                out.push(Filter::Header {
                    name: "Tap 'Reset' to load filters".to_owned(),
                });
            }
            _ => {}
        }
        Ok(out)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(flag) = value
        {
            self.hide_premium.store(flag, Ordering::Relaxed);
        }
        Ok(self.build_preferences())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = self.fetch_series(&manga.url).await?;
        let now_ms = (self.now)();
        let hide = self.hide_premium.load(Ordering::Relaxed);
        let scanlator = details
            .team
            .as_ref()
            .filter(|t| !t.is_empty())
            .map(|t| t.join(", "));
        let chapters = details
            .chapters
            .iter()
            .filter(|ch| !(ch.is_locked(now_ms) && hide))
            .map(|ch| ch.to_chapter(&details.slug, scanlator.clone(), now_ms))
            .collect();
        Ok(MangaUpdate {
            manga: details.to_manga(&self.site.base_url),
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|m| format!("{}/serie/{}", self.site.base_url, m.url));
        let chapter_urls = chapters
            .iter()
            .map(|ch| {
                let slug = ch
                    .memo
                    .get("mangaSlug")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let number = ch
                    .memo
                    .get("number")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                Some(format!(
                    "{}/serie/{slug}/chapitre/{number}",
                    self.site.base_url
                ))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if chapter.memo.get("locked").and_then(Value::as_bool) == Some(true) {
            return Ok(Vec::new());
        }
        let slug = chapter
            .memo
            .get("mangaSlug")
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Other("missing mangaSlug".to_owned()))?;
        let number = chapter
            .memo
            .get("number")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let ch_url = format!("{}/serie/{slug}/chapitre/{number}", self.site.base_url);
        let details = self.fetch_series(slug).await?;
        let Some(entry) = details.chapters.iter().find(|ch| ch.id == chapter.url) else {
            return Ok(Vec::new());
        };
        let urls = entry.page_urls(&self.site.base_url)?;
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(idx, image_url)| Page {
                index: i32::try_from(idx).unwrap_or(i32::MAX),
                url: ch_url.clone(),
                image_url: Some(image_url),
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
        _progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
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
