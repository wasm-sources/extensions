#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde_json::Value;
use std::sync::Arc;
use tokio::sync::mpsc::Sender;

const BASE: &str = "https://www.teamshadowi.org";
const SORTS: &[&str] = &["Rating", "Latest", "Views", "Title"];
const SORT_VALUES: &[&str] = &["rating", "created", "views", "title"];
const GENRES: &[&str] = &[
    "All",
    "Action",
    "Adventure",
    "Comedy",
    "Drama",
    "Ecchi",
    "Fantasy",
    "Isekai",
    "Romance",
];

pub struct TeamShadowi {
    info: SourceInfo,
    net: Net,
}

impl TeamShadowi {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            info: SourceInfo {
                id: 1_326_600_535_134_927_871,
                name: "Team Shadowi".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Team Shadowi ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
            net,
        }
    }
    async fn get(&self, url: &str, rsc: bool) -> Result<ext_common::Response, SourceError> {
        let request = Request::get(url).header("X-Requested-With", "XMLHttpRequest");
        self.net
            .send(if rsc {
                request.header("Rsc", "1")
            } else {
                request
            })
            .await?
            .success()
    }
    async fn list(&self, url: &str, search: bool) -> Result<MangasPage, SourceError> {
        let response = self.get(url, false).await?;
        let json: Value = serde_json::from_slice(&response.body)
            .map_err(|e| SourceError::Other(e.to_string()))?;
        let items = match json.get(if search { "series" } else { "data" }) {
            Some(Value::Array(items)) => items,
            None if search => return Ok(MangasPage::default()),
            _ => return Err(SourceError::Other("Invalid series list".into())),
        };
        Ok(MangasPage {
            mangas: items.iter().map(series).collect(),
            has_next_page: !search
                && json
                    .pointer("/hasMore")
                    .unwrap_or(&serde_json::Value::Null)
                    .as_bool()
                    .unwrap_or(false),
        })
    }
    async fn ranked(&self, page: i32, sort: &str) -> Result<MangasPage, SourceError> {
        let offset = (i64::from(page) - 1) * 20;
        let url = format!(
            "{BASE}/api/series/popular?timePeriod=all&genre=all&sortBy={sort}&offset={offset}&limit=20"
        );
        self.list(&url, false).await
    }
    async fn public_data(&self, path: &str, key: &str) -> Result<Option<Value>, SourceError> {
        let response = self.get(&format!("{BASE}{path}"), true).await?;
        ext_common::nextjs::extract_optional(
            response.header("content-type").unwrap_or_default(),
            &response.body,
            |value| value.get(key).is_some(),
        )
    }

    async fn by_url(&self, url: &url::Url) -> Result<MangasPage, SourceError> {
        let Some(path) = series_path(url) else {
            return Ok(MangasPage::default());
        };
        let input = SManga {
            url: path.clone(),
            ..SManga::default()
        };
        let mut manga = self
            .manga_update(input, Vec::new(), true, false)
            .await?
            .manga;
        manga.url = path;
        Ok(MangasPage {
            mangas: vec![manga],
            has_next_page: false,
        })
    }
    async fn fetched(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}
fn series_path(url: &url::Url) -> Option<String> {
    if url.host_str() != url::Url::parse(BASE).ok()?.host_str() {
        return None;
    }
    let mut parts = url.path_segments()?;
    if parts.next()? != "series" {
        return None;
    }
    let slug = parts.next()?;
    (!slug.is_empty()).then(|| format!("/series/{slug}"))
}
fn chapter(value: &Value, slug: &str) -> SChapter {
    let parsed: Option<f64> = value["number"]
        .as_f64()
        .or_else(|| value["number"].as_str().and_then(|s| s.parse().ok()));
    let number_text = parsed.map_or_else(
        || "-1".to_owned(),
        ext_common::metadata::chapter_number_string,
    );
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "SChapter.chapter_number is legacy f32 alongside string number"
    )]
    let chapter_number = parsed.map_or(-1.0, |n| n as f32);
    let title = value["title"].as_str().filter(|s| !s.trim().is_empty());
    let date_upload = value["created_at"]
        .as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s.strip_prefix("$D").unwrap_or(s)).ok())
        .map_or(0, |d| d.timestamp_millis());
    SChapter {
        url: format!("/read/{slug}/{number_text}"),
        name: title.map_or_else(
            || format!("Chapter {number_text}"),
            |s| format!("Chapter {number_text}: {s}"),
        ),
        chapter_number,
        number: parsed.map(ext_common::metadata::chapter_number_string),
        date_upload,
        ..SChapter::default()
    }
}
fn field(value: &Value, name: &str) -> Option<String> {
    value[name].as_str().map(str::to_owned)
}
fn series(value: &Value) -> SManga {
    let status = match value["status"]
        .as_str()
        .unwrap_or_default()
        .to_lowercase()
        .as_str()
    {
        "ongoing" => 1,
        "completed" => 2,
        _ => 0,
    };
    let genres = value["genres"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|s| !s.is_empty());
    SManga {
        url: format!("/series/{}", value["slug"].as_str().unwrap_or_default()),
        title: field(value, "title"),
        thumbnail_url: field(value, "thumbnail_url"),
        description: field(value, "description"),
        genre: genres,
        status,
        ..SManga::default()
    }
}
fn selection(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|f| f.position == position)
        .and_then(|f| f.select_state)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(0)
}
#[async_trait]
impl Source for TeamShadowi {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok([("Sort By", SORTS), ("Genre", GENRES)]
            .into_iter()
            .map(|(name, values)| Filter::Select {
                name: name.into(),
                values: values.iter().map(|s| (*s).into()).collect(),
                default: 0,
            })
            .collect())
    }
    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
    async fn set_preference(&self, _: usize, _: PrefValue) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.ranked(page, "rating").await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.ranked(page, "created").await
    }
    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = url::Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return self.by_url(&url).await;
        }
        if !query.trim().is_empty() {
            let mut url = url::Url::parse(&format!("{BASE}/api/search"))
                .map_err(|e| SourceError::Other(e.to_string()))?;
            url.query_pairs_mut().append_pair("q", query);
            return self.list(url.as_str(), true).await;
        }
        let sort = SORT_VALUES.get(selection(filters, 0)).unwrap_or(&"rating");
        let genre = GENRES
            .get(selection(filters, 1))
            .unwrap_or(&"All")
            .to_lowercase();
        let offset = (i64::from(page) - 1) * 20;
        let url = format!(
            "{BASE}/api/series/popular?offset={offset}&limit=20&timePeriod=all&genre={genre}&sortBy={sort}"
        );
        self.list(&url, false).await
    }
    async fn manga_update(
        &self,
        manga: SManga,
        _: Vec<SChapter>,
        _: bool,
        _: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let data = self
            .public_data(&manga.url, "series")
            .await?
            .ok_or_else(|| {
                SourceError::Other("java.lang.Exception: Failed to extract data".into())
            })?;
        let details = data.pointer("/series").unwrap_or(&serde_json::Value::Null);
        let mut updated = series(details);
        updated.url.clear();
        updated.initialized = true;
        let mut genres = Vec::new();
        for name in ["genres", "tags"] {
            for genre in details[name]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if !genres.contains(&genre) {
                    genres.push(genre);
                }
            }
        }
        updated.genre = (!genres.is_empty()).then(|| genres.join(", "));
        let slug = manga.url.rsplit('/').next().unwrap_or_default();
        let mut chapters: Vec<_> = data
            .pointer("/chapters")
            .unwrap_or(&serde_json::Value::Null)
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| chapter(v, slug))
            .collect();
        chapters.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
        Ok(MangaUpdate {
            manga: updated,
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
            manga.map(|m| format!("{BASE}{}", m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{BASE}{}", c.url)))
                .collect(),
        ))
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let data = self
            .public_data(&chapter.url, "pages")
            .await?
            .unwrap_or_default();
        Ok(data
            .pointer("/pages")
            .unwrap_or(&serde_json::Value::Null)
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url.to_owned()),
                music_key: None,
            })
            .collect())
    }
    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".into()))
    }
    async fn fetch_image(
        &self,
        page: &Page,
        _: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        self.fetched(&self.image_url(page).await?).await
    }
    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetched(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    #[ignore = "needs live re-recording"]
    async fn series_search_uses_only_the_local_series_path() {
        let tape =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/teamshadowi/en/tape");
        let source = TeamShadowi::new("en", Net::Tape(tape), Arc::new(|| 0));
        let path = "/series/the-girl-i-saved-wants-me";
        let page = source
            .search(1, &format!("{BASE}{path}/?ref=test"), &[])
            .await
            .unwrap();
        assert_eq!(page.mangas.len(), 1);
        assert_eq!(page.mangas.first().unwrap().url, path);
        assert!(page.mangas.first().unwrap().initialized);
        for url in [
            "https://example.com/series/test",
            BASE,
            &format!("{BASE}/series/"),
        ] {
            assert_eq!(source.search(1, url, &[]).await.unwrap().mangas.len(), 0);
        }
    }
}
