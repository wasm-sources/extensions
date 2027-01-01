use crate::{BASE, ReiManga, error};
use chrono::DateTime;
use ext_common::api::{MangaUpdate, SChapter, SManga, SourceError};
use ext_common::markdown::MarkdownDescription;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
pub(crate) struct Entry {
    id: i64,
    name_url: String,
    title: String,
    cover_url: Option<String>,
}

impl Entry {
    pub(crate) fn summary(self) -> SManga {
        SManga {
            url: format!("{}-{}", self.name_url, self.id),
            title: Some(self.title),
            thumbnail_url: Some(
                self.cover_url
                    .unwrap_or_else(|| format!("{BASE}/covers/{}/thumbnail.png", self.id)),
            ),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct Name {
    name: String,
}

#[derive(Deserialize)]
struct Details {
    #[serde(flatten)]
    entry: Entry,
    description: Option<String>,
    ai_description: Option<String>,
    alt_title: Option<String>,
    #[serde(default)]
    completed: i32,
    rating: Option<f64>,
    #[serde(default)]
    is_adult: i32,
    #[serde(default)]
    authors: Vec<Name>,
    #[serde(default)]
    tags: Vec<Name>,
    #[serde(default)]
    genres: Vec<Name>,
    main_manga_id: Option<i64>,
    main_name_url: Option<String>,
}

impl Details {
    fn resolved_id(&self) -> i64 {
        self.main_manga_id
            .filter(|id| *id > 0)
            .unwrap_or(self.entry.id)
    }

    fn chapter_url(&self) -> String {
        if let Some(id) = self.main_manga_id.filter(|id| *id > 0)
            && let Some(slug) = self
                .main_name_url
                .as_deref()
                .filter(|s| !s.trim().is_empty())
        {
            return format!("{BASE}/manga/{slug}-{id}");
        }
        format!("{BASE}/manga/{}-{}", self.entry.name_url, self.entry.id)
    }

    fn into_manga(self) -> SManga {
        let mut desc = MarkdownDescription::default();
        if let Some(value) = self.rating.filter(|v| *v > 0.0) {
            let halves = (value - 0.5).ceil();
            let stars: String = (0..5)
                .map(|i| {
                    let low = f64::from(i * 2);
                    if halves > low + 1.0 {
                        '★'
                    } else if halves > low {
                        '✬'
                    } else {
                        '☆'
                    }
                })
                .collect();
            desc.info(&format!("{stars} {}", (value * 10.0).round() / 10.0));
        }
        if let Some(text) = self.ai_description.or(self.description) {
            desc.description_text(&text);
        }
        let mut alt_titles = Vec::new();
        if let Some(alt) = self.alt_title {
            let titles = alt
                .replace(" / ", ",")
                .split([',', ';'])
                .map(str::to_owned)
                .collect::<Vec<_>>();
            desc.alt_titles(&titles, "Alternative Titles");
            alt_titles = titles;
        }
        let author = self
            .authors
            .iter()
            .map(|a| {
                let s = a.name.trim();
                s.strip_suffix(',').unwrap_or(s).trim()
            })
            .collect::<Vec<_>>()
            .join(", ");
        let genres = (self.is_adult == 1)
            .then_some("Adult")
            .into_iter()
            .chain(
                self.genres
                    .iter()
                    .chain(&self.tags)
                    .map(|tag| tag.name.trim()),
            )
            .collect::<Vec<_>>()
            .join(", ");
        let id = self.entry.id;
        let mut manga = self.entry.summary();
        manga.description = desc.build();
        manga.status = if self.completed == 1 { 2 } else { 1 };
        manga.author = (!author.is_empty()).then_some(author);
        manga.alt_titles = alt_titles;
        manga.rating = self
            .rating
            .filter(|r| *r > 0.0)
            .and_then(|score| ext_common::metadata::rating_from_scale(score, 10.0, None));
        manga.genres = genres
            .split(", ")
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        manga.genre = (!genres.is_empty()).then_some(genres);
        manga.memo.insert("mangaId".into(), json!(id));
        manga.initialized = true;
        manga
    }
}

#[derive(Deserialize)]
struct ChapterList {
    manga: Series,
    chapters: Vec<Chapter>,
}
#[derive(Deserialize)]
struct Series {
    id: i64,
    name_url: String,
}
#[derive(Deserialize)]
struct Chapter {
    id: i64,
    name: String,
    gdrive_upload_date: Option<String>,
    updated_at: Option<String>,
    created_at: Option<String>,
}

impl ChapterList {
    fn chapters(self) -> Vec<SChapter> {
        self.chapters
            .into_iter()
            .map(|c| {
                let date = c.gdrive_upload_date.or(c.updated_at).or(c.created_at);
                SChapter {
                    url: format!("{}-{}/{}", self.manga.name_url, self.manga.id, c.id),
                    name: c.name.split_whitespace().collect::<Vec<_>>().join(" "),
                    date_upload: date
                        .and_then(|d| DateTime::parse_from_rfc3339(&d).ok())
                        .map_or(0, |d| d.timestamp_millis()),
                    ..SChapter::default()
                }
            })
            .collect()
    }
}

impl ReiManga {
    pub async fn related_manga(&self, manga: &SManga) -> Result<Vec<SManga>, SourceError> {
        let id = manga.url.rsplit('-').next().unwrap_or_default();
        let entries: Vec<Entry> = self.get(format!("{BASE}/api/manga/{id}/similar")).await?;
        Ok(entries.into_iter().map(Entry::summary).collect())
    }

    async fn details(&self, id: i64) -> Result<Details, SourceError> {
        #[derive(Deserialize)]
        struct ResultPage {
            manga: Details,
        }
        Ok(self
            .get::<ResultPage>(format!("{BASE}/api/manga/{id}"))
            .await?
            .manga)
    }

    pub(super) async fn by_slug(&self, path: &str) -> Result<SManga, SourceError> {
        let manga = SManga {
            url: path.into(),
            ..SManga::default()
        };
        Ok(self.update(manga, vec![], true, false).await?.manga)
    }

    pub(super) async fn update(
        &self,
        mut manga: SManga,
        mut chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = if let Some(id) = manga.memo.get("mangaId").and_then(Value::as_i64) {
            id
        } else {
            let suffix = manga.url.rsplit('-').next().unwrap_or_default();
            suffix.parse().map_err(|_error| {
                error(format!(
                    "java.lang.NumberFormatException: For input string: \"{suffix}\""
                ))
            })?
        };
        let mut details = self.details(id).await?;
        if details.resolved_id() != id {
            details = self.details(details.resolved_id()).await?;
        }
        if fetch_chapters {
            chapters = self
                .rsc::<ChapterList>(&details.chapter_url(), |v| {
                    v["chapters"].is_array()
                        && v.pointer("/manga/name_url")
                            .unwrap_or(&serde_json::Value::Null)
                            .is_string()
                })
                .await?
                .map_or_default(ChapterList::chapters);
        }
        if fetch_details {
            manga = details.into_manga();
        } else {
            manga.memo.clear();
            manga
                .memo
                .insert("mangaId".into(), json!(details.resolved_id()));
        }
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }
}
