#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    ChapterThumbnail, Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue,
    Preference, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use url::Url;

type ProgressTx = tokio::sync::mpsc::Sender<i32>;
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.nebula-scans.kdns.fr";
const API_URL: &str = "https://www.nebula-scans.kdns.fr/api/sb/rest/v1";
const API_KEY: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJpc3MiOiJzdXBhYmFzZSIsInJlZiI6ImJ1Y2xpaXpjdXBzdnllbHhyZHFyIiwicm9sZSI6ImFub24iLCJpYXQiOjE3ODI1NjY5NzYsImV4cCI6MjA5ODE0Mjk3Nn0.tGgsyGGMuNy31uKSbCkyzpTq-RUajNFB1UhbzGVWGOU";
const SOURCE_ID: i64 = 8_514_406_283_382_264_835;
const PAGE_SIZE: i32 = 24;

const SORTS: &[(&str, &str)] = &[
    ("Mis à jour", "recent"),
    ("Populaires", "popular"),
    ("Mieux notés", "rating"),
    ("Nouveautés", "newest"),
    ("Parution", "year"),
    ("A à Z", "title"),
];
const TYPES: &[(&str, Option<&str>)] = &[
    ("Tous", None),
    ("Manhwa", Some("manhwa")),
    ("Manga", Some("manga")),
    ("Manhua", Some("manhua")),
    ("Webtoon", Some("webtoon")),
];
const STATUSES: &[(&str, Option<&str>)] = &[
    ("Tous", None),
    ("En cours", Some("en_cours")),
    ("Terminé", Some("termine")),
    ("En pause", Some("pause")),
    ("Abandonné", Some("abandonne")),
];
const RATINGS: &[(&str, Option<f64>)] = &[
    ("Toutes", None),
    ("4,5+", Some(4.5)),
    ("4+", Some(4.0)),
    ("3,5+", Some(3.5)),
    ("3+", Some(3.0)),
];

static TITLE_NUM_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*ch(?:apitre|\.)?\s*[\d.,]+\s*[-:]?").ok());
static SPACES_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\s+").ok());

#[derive(Serialize)]
struct ListSeriesBody {
    #[serde(rename = "p_q", skip_serializing_if = "Option::is_none")]
    query: Option<String>,
    #[serde(rename = "p_type", skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    #[serde(rename = "p_statut", skip_serializing_if = "Option::is_none")]
    status: Option<String>,
    #[serde(rename = "p_genre_ids")]
    genre_ids: Vec<String>,
    #[serde(
        rename = "p_exclude_genre_ids",
        skip_serializing_if = "Option::is_none"
    )]
    exclude_genre_ids: Option<Vec<String>>,
    #[serde(rename = "p_min_chap", skip_serializing_if = "Option::is_none")]
    min_chap: Option<i32>,
    #[serde(rename = "p_year_min", skip_serializing_if = "Option::is_none")]
    year_min: Option<i32>,
    #[serde(rename = "p_year_max", skip_serializing_if = "Option::is_none")]
    year_max: Option<i32>,
    #[serde(rename = "p_min_note", skip_serializing_if = "Option::is_none")]
    min_note: Option<f64>,
    #[serde(rename = "p_sort")]
    sort: String,
    #[serde(rename = "p_limit")]
    limit: i32,
    #[serde(rename = "p_offset")]
    offset: i32,
}

#[derive(Deserialize)]
struct GenreDto {
    nom: String,
}

#[derive(Deserialize)]
struct SeriesDto {
    id: String,
    slug: String,
    titre: String,
    #[serde(rename = "type")]
    kind: String,
    cover_url: Option<String>,
    statut: Option<String>,
    synopsis: Option<String>,
    note: Option<f64>,
    note_count: Option<i32>,
    annee: Option<i32>,
    genres: Option<Vec<GenreDto>>,
    total_count: Option<i32>,
}

impl SeriesDto {
    fn is_novel(&self) -> bool {
        self.kind == "novel"
    }

    fn to_manga(&self) -> SManga {
        let mut memo = Map::new();
        memo.insert("id".to_owned(), Value::String(self.id.clone()));
        SManga {
            url: self.slug.clone(),
            title: Some(self.titre.clone()),
            thumbnail_url: self.cover_url.clone(),
            memo,
            ..SManga::default()
        }
    }

    fn to_detailed_manga(&self, teams: &[String]) -> SManga {
        let mut parts: Vec<String> = Vec::new();
        if let Some(syn) = self
            .synopsis
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            parts.push(ext_common::markdown::escape_markdown(syn));
        }
        let mut meta_lines: Vec<String> = Vec::new();
        if let Some(note) = self.note
            && self.note_count.unwrap_or(0) > 0
        {
            let clamped = note.clamp(0.0, 5.0);
            let mut stars = String::new();
            for i in 0..5u8 {
                let rem = clamped - f64::from(i);
                if rem >= 0.75 {
                    stars.push('★');
                } else if rem >= 0.25 {
                    stars.push('✬');
                } else {
                    stars.push('☆');
                }
            }
            let num = format!("{note:.2}");
            let num = num.trim_end_matches('0').trim_end_matches('.');
            let votes = self.note_count.unwrap_or(0);
            meta_lines.push(format!("{stars} {num} ({votes})"));
        }
        let mut fields: Vec<String> = Vec::new();
        let mut chars = self.kind.chars();
        let cap_type = match chars.next() {
            Some(c) => format!("{}{}", c.to_uppercase(), chars.as_str()),
            None => String::new(),
        };
        if !cap_type.is_empty() {
            fields.push(format!(
                "**Type:** {}",
                ext_common::markdown::escape_markdown(&cap_type)
            ));
        }
        if let Some(year) = self.annee {
            fields.push(format!("**Année:** {year}"));
        }
        if !teams.is_empty() {
            fields.push(format!(
                "**Équipe:** {}",
                ext_common::markdown::escape_markdown(&teams.join(", "))
            ));
        }
        if !fields.is_empty() {
            meta_lines.push(fields.join(" · "));
        }
        if !meta_lines.is_empty() {
            parts.push(meta_lines.join("\n"));
        }
        let description = (!parts.is_empty()).then(|| parts.join("\n\n"));
        let genres: Vec<&str> = self
            .genres
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|g| g.nom.as_str())
            .collect();
        let status = match self.statut.as_deref() {
            Some("en_cours") => 1,
            Some("termine") => 2,
            Some("pause") => 6,
            Some("abandonne") => 5,
            _ => 0,
        };
        let mut manga = self.to_manga();
        manga.description = description;
        manga.genre = (!genres.is_empty()).then(|| genres.join(", "));
        manga.status = status;
        manga.initialized = true;
        manga
    }
}

#[derive(Deserialize)]
struct SeriesDetailsDto {
    series: SeriesDto,
    chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
struct ChapterDto {
    id: String,
    titre: Option<String>,
    numero: f32,
    thumb_url: Option<String>,
    created_at: Option<String>,
}

impl ChapterDto {
    fn to_chapter(&self) -> SChapter {
        let raw_num = format!("{}", self.numero);
        let num_str = raw_num.strip_suffix(".0").unwrap_or(&raw_num);
        let cleaned_title = self.titre.as_deref().map(|t| {
            let stripped = TITLE_NUM_RE
                .as_ref()
                .map_or_else(|| t.to_owned(), |re| re.replace(t, "").into_owned());
            let collapsed = SPACES_RE.as_ref().map_or_else(
                || stripped.clone(),
                |re| re.replace_all(&stripped, " ").into_owned(),
            );
            collapsed.trim().to_owned()
        });
        let name = match cleaned_title.as_deref().filter(|t| !t.is_empty()) {
            Some(title) => format!("Chapitre {num_str} - {title}"),
            None => format!("Chapitre {num_str}"),
        };
        let date_upload = self
            .created_at
            .as_deref()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map_or(0, |dt| dt.timestamp_millis());
        SChapter {
            url: self.id.clone(),
            name,
            chapter_number: self.numero,
            date_upload,
            thumbnail: self
                .thumb_url
                .as_deref()
                .and_then(|u| ChapterThumbnail::clamped(u, 1.6)),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
struct SeriesTeamDto {
    team: TeamDto,
}

#[derive(Deserialize)]
struct TeamDto {
    nom: String,
}

#[derive(Deserialize)]
struct ReaderContextDto {
    chapter: ReaderChapterDto,
}

#[derive(Deserialize)]
struct ReaderChapterDto {
    pages: Vec<String>,
}

fn escape_like(query: &str) -> String {
    let mut out = String::with_capacity(query.len());
    for ch in query.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub struct NebulaScans {
    info: SourceInfo,
    net: Net,
}

impl NebulaScans {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Nebula Scans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Nebula Scans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn with_api_headers(mut req: Request) -> Request {
        req.headers.push(("apikey".to_owned(), API_KEY.to_owned()));
        req.headers
            .push(("Authorization".to_owned(), format!("Bearer {API_KEY}")));
        req
    }

    async fn rpc<T: for<'de> Deserialize<'de>, B: Serialize>(
        &self,
        func: &str,
        body: &B,
    ) -> Result<T, SourceError> {
        let payload = serde_json::to_vec(body)
            .map_err(|err| SourceError::Other(format!("encode rpc: {err}")))?;
        let mut req =
            Self::with_api_headers(Request::post(format!("{API_URL}/rpc/{func}"), payload));
        req.headers
            .push(("Content-Type".to_owned(), "application/json".to_owned()));
        let resp = self.net.send(req).await?.success()?;
        serde_json::from_str(&resp.text())
            .map_err(|err| SourceError::Other(format!("decode rpc {func}: {err}")))
    }

    async fn list_series(
        &self,
        page: i32,
        default_sort: &str,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut sort = default_sort;
        let mut kind: Option<&str> = None;
        let mut status: Option<&str> = None;
        let mut min_rating: Option<f64> = None;
        let mut min_chapters: Option<i32> = None;
        let mut min_year: Option<i32> = None;
        let mut max_year: Option<i32> = None;
        for c in filters {
            match c.position {
                0 => {
                    if let Some(i) = c.select_state.and_then(|v| usize::try_from(v).ok())
                        && let Some((_, v)) = SORTS.get(i)
                    {
                        sort = v;
                    }
                }
                1 => {
                    if let Some(i) = c.select_state.and_then(|v| usize::try_from(v).ok())
                        && let Some((_, v)) = TYPES.get(i)
                    {
                        kind = *v;
                    }
                }
                2 => {
                    if let Some(i) = c.select_state.and_then(|v| usize::try_from(v).ok())
                        && let Some((_, v)) = STATUSES.get(i)
                    {
                        status = *v;
                    }
                }
                3 => {
                    if let Some(i) = c.select_state.and_then(|v| usize::try_from(v).ok())
                        && let Some((_, v)) = RATINGS.get(i)
                    {
                        min_rating = *v;
                    }
                }
                4 => {
                    min_chapters = c
                        .text_state
                        .as_deref()
                        .and_then(|s| s.trim().parse::<i32>().ok())
                        .filter(|v| *v > 0);
                }
                5 => {
                    min_year = c
                        .text_state
                        .as_deref()
                        .and_then(|s| s.trim().parse::<i32>().ok())
                        .filter(|v| *v > 0);
                }
                6 => {
                    max_year = c
                        .text_state
                        .as_deref()
                        .and_then(|s| s.trim().parse::<i32>().ok())
                        .filter(|v| *v > 0);
                }
                _ => {}
            }
        }
        let trimmed = query.trim();
        let body = ListSeriesBody {
            query: (!trimmed.is_empty()).then(|| escape_like(trimmed)),
            kind: kind.map(str::to_owned),
            status: status.map(str::to_owned),
            genre_ids: Vec::new(),
            exclude_genre_ids: None,
            min_chap: min_chapters,
            year_min: min_year,
            year_max: max_year,
            min_note: min_rating,
            sort: sort.to_owned(),
            limit: PAGE_SIZE,
            offset: (page - 1) * PAGE_SIZE,
        };
        let rows: Vec<SeriesDto> = self.rpc("list_series", &body).await?;
        let total = rows.first().and_then(|r| r.total_count).unwrap_or(0);
        let mangas = rows
            .iter()
            .filter(|r| !r.is_novel())
            .map(SeriesDto::to_manga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: page * PAGE_SIZE < total,
        })
    }

    async fn fetch_teams(&self, series_id: &str) -> Result<Vec<String>, SourceError> {
        let mut u = Url::parse(&format!("{API_URL}/series_teams"))
            .map_err(|err| SourceError::Other(err.to_string()))?;
        u.query_pairs_mut()
            .append_pair("select", "team:teams(nom)")
            .append_pair("series_id", &format!("eq.{series_id}"));
        let resp = self
            .net
            .send(Self::with_api_headers(Request::get(u.as_str())))
            .await?
            .success()?;
        let items: Vec<SeriesTeamDto> = serde_json::from_str(&resp.text())
            .map_err(|err| SourceError::Other(format!("teams json: {err}")))?;
        Ok(items.into_iter().map(|t| t.team.nom).collect())
    }
}

#[async_trait]
impl Source for NebulaScans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list_series(page, "popular", "", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list_series(page, "recent", "", &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.list_series(page, "recent", query, filters).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Trier par".to_owned(),
                values: SORTS.iter().map(|(l, _)| (*l).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Type".to_owned(),
                values: TYPES.iter().map(|(l, _)| (*l).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Statut".to_owned(),
                values: STATUSES.iter().map(|(l, _)| (*l).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Note minimale".to_owned(),
                values: RATINGS.iter().map(|(l, _)| (*l).to_owned()).collect(),
                default: 0,
            },
            Filter::Text {
                name: "Chapitres minimum".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "Parution à partir de (année)".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "Parution jusqu'à (année)".to_owned(),
                default: String::new(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Tap 'Reset' to load filters".to_owned(),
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

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        #[derive(Serialize)]
        struct Body<'a> {
            p_slug: &'a str,
        }
        let list: Vec<SeriesDetailsDto> = self
            .rpc("series_details", &Body { p_slug: &manga.url })
            .await?;
        let Some(details) = list.into_iter().next() else {
            let mut missing = manga;
            missing.initialized = true;
            return Ok(MangaUpdate {
                manga: missing,
                chapters: Vec::new(),
                related: None,
            });
        };
        let updated_manga = if fetch_details {
            let teams = self.fetch_teams(&details.series.id).await?;
            details.series.to_detailed_manga(&teams)
        } else {
            manga
        };
        let updated_chapters = if fetch_chapters {
            details
                .chapters
                .iter()
                .map(ChapterDto::to_chapter)
                .collect()
        } else {
            Vec::new()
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
        let manga_url = manga.and_then(|m| {
            let mut u = Url::parse(&format!("{BASE_URL}/serie")).ok()?;
            u.query_pairs_mut().append_pair("slug", &m.url);
            Some(u.into())
        });
        let chapter_urls = chapters
            .iter()
            .map(|c| {
                let mut u = Url::parse(&format!("{BASE_URL}/lecture")).ok()?;
                u.query_pairs_mut().append_pair("c", &c.url);
                Some(u.into())
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        #[derive(Serialize)]
        struct Body<'a> {
            p_chapter_id: &'a str,
        }
        let list: Vec<ReaderContextDto> = self
            .rpc(
                "reader_context_v2",
                &Body {
                    p_chapter_id: &chapter.url,
                },
            )
            .await?;
        let pages = list
            .into_iter()
            .next()
            .map_or_default(|ctx| ctx.chapter.pages);
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(i, image_url)| Page {
                index: i32::try_from(i).unwrap_or(i32::MAX),
                url: String::new(),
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
