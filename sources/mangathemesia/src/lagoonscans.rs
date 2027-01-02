use std::collections::HashSet;

use ext_common::Request;
use ext_common::api::{FilterChange, MangasPage, SChapter, SManga, SourceError};
use ext_common::metadata::chapter_number_string;
use scraper::ElementRef;
use serde_json::Value;

use crate::MangaThemesia;
use crate::filters::{self, Genres};
use crate::html::{abs, error, first, strip_domain, text};
use crate::sites::Site;

const PAGE_SIZE: usize = 40;
const CACHE_BUCKET_MS: i64 = 300_000;

struct Catalogue {
    genres: Vec<CatalogueGenre>,
    series: Vec<CatalogueSeries>,
}

struct CatalogueGenre {
    name: String,
    id: i64,
    count: i64,
}

struct CatalogueSeries {
    title: String,
    url: String,
    thumbnail_150: String,
    thumbnail_285: String,
    genre_ids: HashSet<i64>,
    rating: f64,
    updated_at: i64,
    added_at: i64,
    status: String,
    kind: String,
    search_text: String,
}

fn parse_series(vals: &[Value], genres: &[CatalogueGenre]) -> CatalogueSeries {
    let str_at = |i: usize| {
        vals.get(i)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let title = str_at(1);
    let alt = vals.get(2).and_then(Value::as_str).unwrap_or_default();
    let genre_ids = vals.get(7).and_then(Value::as_array).map_or_default(|arr| {
        arr.iter()
            .filter_map(Value::as_u64)
            .filter_map(|idx| usize::try_from(idx).ok())
            .filter_map(|idx| genres.get(idx).map(|g| g.id))
            .collect()
    });
    let rating = vals
        .get(9)
        .and_then(|v| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
        })
        .unwrap_or(0.0);
    let search_text = normalize_search(&format!("{title} {alt}"));
    CatalogueSeries {
        title,
        url: str_at(5),
        thumbnail_150: str_at(6),
        thumbnail_285: str_at(8),
        genre_ids,
        rating,
        updated_at: vals.get(4).and_then(Value::as_i64).unwrap_or(0),
        added_at: vals.get(13).and_then(Value::as_i64).unwrap_or(0),
        status: str_at(11),
        kind: str_at(12),
        search_text,
    }
}

async fn fetch_catalogue(source: &MangaThemesia) -> Result<Catalogue, SourceError> {
    let bucket = (source.now)() / CACHE_BUCKET_MS;
    let url = format!(
        "{}/wp-content/uploads/lagoon/all.js?t={bucket}",
        source.base_url()
    );
    let response = source
        .send(
            Request::get(url)
                .header("Sec-Fetch-Dest", "empty")
                .header("Sec-Fetch-Mode", "cors"),
        )
        .await?;
    let root: Value =
        serde_json::from_slice(&response.body).map_err(|err| error(err.to_string()))?;
    let genres: Vec<CatalogueGenre> =
        root.get("genres")
            .and_then(Value::as_array)
            .map_or_default(|items| {
                items
                    .iter()
                    .filter_map(Value::as_array)
                    .map(|vals| CatalogueGenre {
                        name: vals
                            .first()
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        count: vals.get(2).and_then(Value::as_i64).unwrap_or(0),
                        id: vals.get(3).and_then(Value::as_i64).unwrap_or(0),
                    })
                    .collect()
            });
    let series = root
        .get("series")
        .and_then(Value::as_array)
        .map_or_default(|items| {
            items
                .iter()
                .filter_map(Value::as_array)
                .map(|vals| parse_series(vals, &genres))
                .collect()
        });
    Ok(Catalogue { genres, series })
}

pub(crate) async fn fetch_genres(source: &MangaThemesia) -> Result<Genres, SourceError> {
    let mut catalogue = fetch_catalogue(source).await?;
    catalogue.genres.sort_by_key(|a| std::cmp::Reverse(a.count));
    Ok(catalogue
        .genres
        .into_iter()
        .map(|g| (titlecase_first(&g.name), g.id.to_string()))
        .collect())
}

pub(crate) async fn search(
    source: &MangaThemesia,
    page: i32,
    query: &str,
    order_override: Option<&str>,
    changes: &[FilterChange],
    genres: &Genres,
) -> Result<MangasPage, SourceError> {
    let catalogue = fetch_catalogue(source).await?;
    let mut status = String::new();
    let mut kind = String::new();
    let mut order = order_override.unwrap_or_default().to_owned();
    let mut included = HashSet::new();
    let mut excluded = HashSet::new();
    if order_override.is_none() {
        for (key, value) in filters::pairs(&source.site, changes, genres) {
            match key.as_str() {
                "status" => status = value,
                "type" => kind = value,
                "order" => order = value,
                "genre[]" => {
                    if let Some(rest) = value.strip_prefix('-') {
                        if let Ok(id) = rest.parse::<i64>() {
                            excluded.insert(id);
                        }
                    } else if let Ok(id) = value.parse::<i64>() {
                        included.insert(id);
                    }
                }
                _ => {}
            }
        }
    }
    let normalized = normalize_search(query);
    let tokens: Vec<&str> = normalized.split_whitespace().collect();
    let mut filtered: Vec<&CatalogueSeries> = catalogue
        .series
        .iter()
        .filter(|s| {
            (status.is_empty() || s.status.eq_ignore_ascii_case(&status))
                && (kind.is_empty() || s.kind.eq_ignore_ascii_case(&kind))
                && included.iter().all(|id| s.genre_ids.contains(id))
                && excluded.iter().all(|id| !s.genre_ids.contains(id))
                && tokens.iter().all(|tok| s.search_text.contains(tok))
        })
        .collect();
    match order.as_str() {
        "popular" | "rating" => filtered.sort_by(|a, b| {
            b.rating
                .total_cmp(&a.rating)
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        }),
        "title" => filtered.sort_by(|a, b| a.title.cmp(&b.title)),
        "titlereverse" => filtered.sort_by(|a, b| b.title.cmp(&a.title)),
        "latest" => filtered.sort_by_key(|a| std::cmp::Reverse(a.added_at)),
        _ => filtered.sort_by_key(|a| std::cmp::Reverse(a.updated_at)),
    }
    let start = usize::try_from(page.saturating_sub(1))
        .unwrap_or(0)
        .saturating_mul(PAGE_SIZE);
    let mangas = filtered
        .iter()
        .skip(start)
        .take(PAGE_SIZE)
        .map(|s| SManga {
            url: strip_domain(&s.url),
            title: Some(s.title.clone()),
            thumbnail_url: Some(if s.thumbnail_285.is_empty() {
                s.thumbnail_150.clone()
            } else {
                s.thumbnail_285.clone()
            }),
            ..SManga::default()
        })
        .collect();
    Ok(MangasPage {
        mangas,
        has_next_page: start + PAGE_SIZE < filtered.len(),
    })
}

pub(crate) fn chapter(el: ElementRef<'_>, site: &Site) -> Result<SChapter, SourceError> {
    let link = first(el, "a[href]")?.ok_or_else(|| error("missing lagoonscans chapter link"))?;
    let base = url::Url::parse(&site.base_url).map_err(|err| error(err.to_string()))?;
    let url = strip_domain(&abs(&base, link.attr("href").unwrap_or_default()));
    let name = first(el, ".n")?
        .map(text)
        .ok_or_else(|| error("missing lagoonscans chapter name"))?;
    let num_val = el
        .attr("data-n")
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(f64::NAN);
    let date_upload = first(el, "time[datetime]")?
        .and_then(|t| t.attr("datetime"))
        .and_then(|raw| chrono::DateTime::parse_from_rfc3339(raw).ok())
        .map_or(0, |dt| dt.timestamp_millis());
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "SChapter.chapter_number is f32"
    )]
    let chapter_number = if num_val.is_finite() {
        num_val as f32
    } else {
        -1.0
    };
    Ok(SChapter {
        url,
        name,
        chapter_number,
        number: Some(chapter_number_string(num_val)),
        date_upload,
        ..SChapter::default()
    })
}

fn titlecase_first(value: &str) -> String {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = first.to_uppercase().to_string();
    out.push_str(chars.as_str());
    out
}

fn normalize_search(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut prev_space = true;
    for ch in value.chars() {
        if ('\u{0300}'..='\u{036f}').contains(&ch) || matches!(ch, '\'' | '’' | '`') {
            continue;
        }
        for lower in ch.to_lowercase() {
            if lower.is_alphanumeric() {
                out.push(lower);
                prev_space = false;
            } else if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        }
    }
    out.trim().to_owned()
}
