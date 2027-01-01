use super::{Fetch, ImperioManhwa, MangaUpdate, Result, SChapter, SManga, error, url};
use chrono::{DateTime, Datelike, Days, NaiveDate};
use ext_common::api::{
    STATUS_CANCELLED, STATUS_COMPLETED, STATUS_ON_HIATUS, STATUS_ONGOING, STATUS_UNKNOWN,
};
use ext_common::metadata::comic_type_language;
use regex::Regex;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;

#[derive(Deserialize)]
struct Props {
    series: Series,
    chapters: Vec<Chapter>,
    chapters_pagination: Pagination,
    paths: Paths,
    tags_label: Option<String>,
}
#[derive(Deserialize)]
struct Paths {
    chapters: String,
}
#[derive(Deserialize)]
struct Pagination {
    last: i32,
}
#[derive(Deserialize)]
struct List {
    items: Vec<Chapter>,
}
#[derive(Deserialize)]
struct Chapter {
    slug: String,
    label: String,
    locked: bool,
    published_at: Option<String>,
    published_label: Option<String>,
}
#[derive(Deserialize)]
struct Named {
    name: String,
}
#[derive(Deserialize)]
struct Series {
    url: String,
    title: String,
    r#type: Option<String>,
    status: Option<String>,
    cover_canonical: Option<String>,
    alt_titles: Vec<String>,
    synopsis: Option<String>,
    genres: Vec<Named>,
    tags: Vec<Named>,
    authors: Vec<Named>,
    artists: Vec<Named>,
}

fn names(rows: Vec<Named>) -> Option<String> {
    let value = rows
        .into_iter()
        .map(|r| r.name)
        .collect::<Vec<_>>()
        .join(", ");
    (!value.is_empty()).then_some(value)
}

impl Series {
    fn apply(self, manga: &mut SManga, _alt: &str, tags: bool) {
        let main_title = self.title.trim().to_owned();
        manga.title = Some(self.title);
        manga.thumbnail_url = self.cover_canonical;
        manga.author = names(self.authors);
        manga.artist = names(self.artists);
        manga.description = self.synopsis.filter(|d| !d.is_empty());
        let mut alt_titles = Vec::new();
        for alt_title in self.alt_titles {
            let trimmed = alt_title.trim();
            if !trimmed.is_empty()
                && !trimmed.eq_ignore_ascii_case(&main_title)
                && !alt_titles.iter().any(|existing| existing == trimmed)
            {
                alt_titles.push(trimmed.to_owned());
            }
        }
        manga.alt_titles = alt_titles;
        manga.original_language = self
            .r#type
            .as_deref()
            .and_then(comic_type_language)
            .map(str::to_owned);
        let kind = self.r#type.map(|text| {
            let mut chars = text.chars();
            chars
                .next()
                .map_or_default(|c| c.to_uppercase().collect::<String>() + chars.as_str())
        });
        let mut seen = HashSet::new();
        let genres = kind
            .into_iter()
            .chain(
                self.genres
                    .into_iter()
                    .chain(self.tags.into_iter().filter(|_| tags))
                    .map(|g| g.name),
            )
            .filter(|g| seen.insert(g.to_lowercase()))
            .collect::<Vec<_>>();
        manga.genre = (!genres.is_empty()).then(|| genres.join(", "));
        manga.status = match self.status.as_deref() {
            Some("ongoing") => STATUS_ONGOING,
            Some("completed") => STATUS_COMPLETED,
            Some("hiatus") => STATUS_ON_HIATUS,
            Some("cancelled") => STATUS_CANCELLED,
            _ => STATUS_UNKNOWN,
        };
        manga.initialized = true;
    }
}

fn infer(above: NaiveDate, label: &str, pattern: &Regex) -> Option<NaiveDate> {
    let m = pattern.captures(label)?;
    let day = m[1].parse().ok()?;
    let month = match m[2].to_lowercase().as_str() {
        "jan" | "ene" => 1,
        "feb" => 2,
        "mar" => 3,
        "apr" | "abr" => 4,
        "may" => 5,
        "jun" => 6,
        "jul" => 7,
        "aug" | "ago" => 8,
        "sep" => 9,
        "oct" => 10,
        "nov" => 11,
        "dec" | "dic" => 12,
        _ => return None,
    };
    let limit = above.checked_add_days(Days::new(62))?;
    (above.year() - 1..=above.year() + 1)
        .rev()
        .find_map(|year| {
            NaiveDate::from_ymd_opt(year, month, day)
                .or_else(|| {
                    (month == 2 && day == 29)
                        .then(|| NaiveDate::from_ymd_opt(year, 2, 28))
                        .flatten()
                })
                .filter(|date| *date <= limit)
        })
}

fn date(row: &Chapter, previous: &mut Option<NaiveDate>, pattern: &Regex) -> Option<i64> {
    if let Some(exact) = row
        .published_at
        .as_deref()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .filter(|d| d.timestamp_millis() != 0)
    {
        *previous = Some(exact.naive_utc().date());
        return Some(exact.timestamp_millis());
    }
    let date = infer((*previous)?, row.published_label.as_deref()?, pattern)?;
    *previous = Some(date);
    Some(date.and_hms_opt(0, 0, 0)?.and_utc().timestamp_millis())
}

impl ImperioManhwa {
    pub(super) async fn update(
        &self,
        mut manga: SManga,
        mut chapters: Vec<SChapter>,
        fetch: bool,
    ) -> Result<MangaUpdate> {
        let props: Props = self.props(&url(&self.manga_url(&manga))?).await?;
        if fetch {
            let path = &props.series.url;
            let rows = if props.chapters_pagination.last > 1 {
                let target = self
                    .base()?
                    .join(path)
                    .and_then(|u| u.join(&format!("{}.json", props.paths.chapters)))
                    .map_err(error)?;
                let response = self.send(&target, Fetch::Xhr(None)).await?.success()?;
                let all: List = serde_json::from_slice(&response.body).map_err(error)?;
                let mut dated: HashMap<_, _> = props
                    .chapters
                    .into_iter()
                    .map(|c| (c.slug.clone(), c))
                    .collect();
                all.items
                    .into_iter()
                    .map(|c| dated.remove(&c.slug).unwrap_or(c))
                    .collect()
            } else {
                props.chapters
            };
            let pattern = Regex::new(r"^(\d{1,2}) (\p{L}{3})\p{L}*\.?$").map_err(error)?;
            let mut previous = None;
            let hide = self.hide.load(Ordering::Relaxed);
            chapters = rows
                .into_iter()
                .filter_map(|row| {
                    let date_upload = date(&row, &mut previous, &pattern).unwrap_or_default();
                    if hide && row.locked {
                        return None;
                    }
                    Some(SChapter {
                        url: format!("{path}{}/", row.slug),
                        name: if row.locked {
                            format!("🔒 {}", row.label)
                        } else {
                            row.label
                        },
                        date_upload,
                        ..SChapter::default()
                    })
                })
                .collect();
        }
        props.series.apply(
            &mut manga,
            self.local("Alternative names", "Nombres alternativos"),
            props.tags_label.is_none(),
        );
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }
}
