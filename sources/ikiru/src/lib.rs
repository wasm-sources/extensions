#[cfg(target_arch = "wasm32")]
mod wasm;
use async_trait::async_trait;
use ext_common::api::{
    ChapterStats, Fetched, Filter, FilterChange, MangaStats, MangaUpdate, MangasPage, Page,
    PrefValue, Preference, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use ext_common::{Net, Request};
use serde_json::Value;
use std::sync::{Arc, Mutex};
use url::Url;
const BASE: &str = "https://v1.ikiru.ws";
const OPTIONS: &[(&str, &[&str], &[&str])] = &[
    (
        "Urutkan",
        &[
            "Populer",
            "Baru ditambahkan",
            "Update terbaru",
            "Rating",
            "Judul A-Z",
        ],
        &["popular", "added", "update", "rating", "title"],
    ),
    (
        "Tipe",
        &["Semua", "Manhwa", "Manga", "Manhua"],
        &["", "Manhwa", "Manga", "Manhua"],
    ),
    (
        "Status",
        &["Semua", "Ongoing", "Completed", "Hiatus", "Cancelled"],
        &["", "Ongoing", "Completed", "Hiatus", "Cancelled"],
    ),
    (
        "Sumber",
        &["Semua", "Project", "Mirror"],
        &["", "project", "mirror"],
    ),
];
pub struct Ikiru {
    info: SourceInfo,
    net: Net,
    genres: tokio::sync::OnceCell<Vec<(String, String)>>,
    base: Mutex<String>,
}
fn string(v: &Value, k: &str) -> Option<String> {
    v.get(k)?.as_str().map(str::to_owned)
}
fn slug(m: &SManga) -> String {
    let raw = m.url.trim();
    if raw.starts_with('{') {
        return serde_json::from_str::<Value>(raw)
            .ok()
            .and_then(|v| string(&v, "slug"))
            .unwrap_or_default();
    }
    let p = Url::parse(raw)
        .ok()
        .map_or_else(|| raw.to_owned(), |u| u.path().to_owned());
    p.trim_start_matches("/manga/")
        .trim_start_matches('/')
        .trim_matches('/')
        .to_owned()
}
fn chapter_key(s: &str) -> Option<(&str, &str)> {
    let (_, tail) = s.rsplit_once("/manga/")?;
    let (slug, n) = tail.split_once("/chapter-")?;
    let n = n.trim_end_matches('/');
    (!slug.is_empty() && !n.is_empty() && n.chars().all(|c| c.is_ascii_digit() || c == '.'))
        .then_some((slug, n))
}
fn item(v: &Value) -> SManga {
    SManga {
        url: string(v, "slug").unwrap_or_default(),
        title: string(v, "title"),
        thumbnail_url: string(v, "coverUrl"),
        ..SManga::default()
    }
}
fn details(v: &Value) -> SManga {
    let mut m = item(v);
    m.initialized = true;
    m.author = string(v, "author");
    m.artist = string(v, "artist");
    m.status = match v["status"]
        .as_str()
        .unwrap_or_default()
        .to_lowercase()
        .as_str()
    {
        "ongoing" => 1,
        "completed" => 2,
        "hiatus" => 6,
        "cancelled" => 5,
        _ => 0,
    };
    let genres = v["genreNames"].as_array().map_or_default(|a| {
        a.iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ")
    });
    if !genres.is_empty() {
        m.genre = Some(genres);
    }
    let d = string(v, "synopsis").map_or_default(|s| {
        scraper::Html::parse_fragment(&s)
            .root_element()
            .text()
            .collect::<Vec<_>>()
            .join("")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    });
    if !d.is_empty() {
        m.description = Some(d);
    }
    m.alt_titles = v["altTitles"].as_array().map_or_default(|a| {
        a.iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    });
    m.original_language = string(v, "type")
        .as_deref()
        .and_then(comic_type_language)
        .map(str::to_owned);
    m.rating = v["rating"]
        .as_f64()
        .filter(|&r| r > 0.0)
        .and_then(|r| rating_from_scale(r, 10.0, None));
    m.stats = MangaStats {
        views: v["viewsCount"].as_i64(),
        ..MangaStats::default()
    };
    m
}
impl Ikiru {
    fn base(&self) -> String {
        self.base.lock().map_or_else(|_| BASE.into(), |s| s.clone())
    }
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        let name = "Ikiru";
        Self {
            net,
            genres: tokio::sync::OnceCell::new(),
            base: Mutex::new(BASE.into()),
            info: SourceInfo {
                id: 2_471_382_203_854_600_486,
                name: name.into(),
                lang: lang.into(),
                display_name: format!("{name} ({})", lang.to_uppercase()),
                supports_latest: true,
                is_configurable: true,
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }
    async fn get(&self, url: &str) -> Result<Value, SourceError> {
        let r = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        let v: Value =
            serde_json::from_slice(&r.body).map_err(|e| SourceError::Other(e.to_string()))?;
        if v.pointer("/success")
            .unwrap_or(&serde_json::Value::Null)
            .as_bool()
            != Some(true)
            || v.pointer("/data")
                .unwrap_or(&serde_json::Value::Null)
                .is_null()
        {
            return Err(SourceError::Other(
                v.pointer("/message")
                    .unwrap_or(&serde_json::Value::Null)
                    .as_str()
                    .unwrap_or("Request failed")
                    .into(),
            ));
        }
        Ok(v)
    }
    async fn load_genres(&self) -> Result<(), SourceError> {
        self.genres
            .get_or_try_init(|| async {
                let v = self.get(&format!("{}/api/v1/genres", self.base())).await?;
                Ok::<_, SourceError>(
                    v.pointer("/data")
                        .unwrap_or(&serde_json::Value::Null)
                        .as_array()
                        .map_or_else(Vec::new, |a| {
                            a.iter()
                                .filter_map(|v| Some((string(v, "name")?, string(v, "slug")?)))
                                .collect()
                        }),
                )
            })
            .await
            .map(|_| ())
    }

    async fn list(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
        sort: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        if filters
            .iter()
            .any(|f| f.position == 4 && f.group_change.is_some())
        {
            self.load_genres().await?;
        }
        let mut u = Url::parse(&format!("{}/api/v1/series", self.base()))
            .map_err(|e| SourceError::Other(e.to_string()))?;
        {
            let mut q = u.query_pairs_mut();
            q.append_pair("page", &page.to_string());
            if let Some(s) = sort {
                q.append_pair("sort", s);
            } else {
                if !query.trim().is_empty() {
                    q.append_pair("q", query.trim());
                }
                for (i, key) in ["sort", "type", "status", "source"].iter().enumerate() {
                    let index = filters
                        .iter()
                        .find(|f| usize::try_from(f.position).ok() == Some(i))
                        .and_then(|f| f.select_state)
                        .and_then(|x| usize::try_from(x).ok())
                        .unwrap_or_default();
                    if let Some(v) = OPTIONS
                        .get(i)
                        .ok_or_else(|| SourceError::Other("invalid OPTIONS index".to_owned()))?
                        .2
                        .get(index)
                        .filter(|s| !s.is_empty())
                    {
                        q.append_pair(key, v);
                    }
                }
                if let Some(genres) = self.genres.get() {
                    let mut states = vec![ext_common::api::TriState::Ignore; genres.len()];
                    for change in filters.iter().filter(|f| f.position == 4) {
                        if let Some(inner) = change.group_change.as_deref()
                            && let Some(state) = inner.tri_state
                            && let Ok(index) = usize::try_from(inner.position)
                            && let Some(slot) = states.get_mut(index)
                        {
                            *slot = state;
                        }
                    }
                    for (key, state) in [
                        ("genre", ext_common::api::TriState::Include),
                        ("exclude", ext_common::api::TriState::Exclude),
                    ] {
                        let selected = genres
                            .iter()
                            .zip(&states)
                            .filter(|(_, value)| **value == state)
                            .map(|((_, slug), _)| slug.as_str())
                            .collect::<Vec<_>>();
                        if !selected.is_empty() {
                            q.append_pair(key, &selected.join(","));
                        }
                    }
                }
            }
        }
        let v = self.get(u.as_str()).await?;
        Ok(MangasPage {
            mangas: v
                .pointer("/data")
                .unwrap_or(&serde_json::Value::Null)
                .as_array()
                .map_or_else(Vec::new, |a| {
                    a.iter()
                        .filter(|v| {
                            !v["type"]
                                .as_str()
                                .is_some_and(|t| t.eq_ignore_ascii_case("novel"))
                        })
                        .map(item)
                        .collect()
                }),
            has_next_page: v
                .pointer("/pagination/hasNextPage")
                .unwrap_or(&serde_json::Value::Null)
                .as_bool()
                .unwrap_or(false),
        })
    }
}
#[async_trait]
impl Source for Ikiru {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut out: Vec<_> = OPTIONS
            .iter()
            .map(|(name, values, _)| Filter::Select {
                name: (*name).into(),
                values: values.iter().map(|s| (*s).into()).collect(),
                default: 0,
            })
            .collect();
        out.push(Filter::Group {
            name: "Genre".into(),
            filters: self.genres.get().map_or_else(Vec::new, |genres| {
                genres
                    .iter()
                    .map(|(name, _)| Filter::TriState {
                        name: name.clone(),
                        default: ext_common::api::TriState::Ignore,
                    })
                    .collect()
            }),
        });
        if self.genres.get().is_none() {
            let _preload = self.load_genres().await;
            out.push(Filter::Separator {
                name: String::new(),
            });
            out.push(Filter::Header {
                name: "Tap 'Reset' to load filters".into(),
            });
        }
        Ok(out)
    }
    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::EditTextPreference {
            key: Some("overrideBaseUrl".into()),
            title: Some("Custom Base URL".into()),
            summary: Some(self.base()),
            visible: true,
            enabled: true,
            current_value: Some(self.base()),
            default: Some(BASE.into()),
            dialog_title: Some("Custom Base URL".into()),
            dialog_message: Some("Leave blank to use the default URL.".into()),
            text: None,
        }])
    }
    async fn popular(&self, p: i32) -> Result<MangasPage, SourceError> {
        self.list(p, "", &[], Some("popular")).await
    }
    async fn latest(&self, p: i32) -> Result<MangasPage, SourceError> {
        self.list(p, "", &[], Some("update")).await
    }
    async fn search(&self, p: i32, q: &str, f: &[FilterChange]) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(q)
            && matches!(url.scheme(), "http" | "https")
        {
            let valid = url.host_str().is_some_and(|h| {
                h == Url::parse(&self.base())
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_owned))
                    .unwrap_or_default()
                    || h.ends_with(".ikiru.ws")
            });
            let parts: Vec<_> = url
                .path_segments()
                .into_iter()
                .flatten()
                .filter(|s| !s.is_empty())
                .collect();
            let slug = if valid
                && parts.len() >= 2
                && matches!(
                    *parts.first().ok_or(SourceError::NotFound)?,
                    "series" | "manga"
                ) {
                Some((*parts.get(1).ok_or(SourceError::NotFound)?).to_owned())
            } else {
                None
            };
            let mangas = if let Some(slug) = slug {
                vec![
                    self.manga_update(
                        SManga {
                            url: slug,
                            ..SManga::default()
                        },
                        vec![],
                        true,
                        false,
                    )
                    .await?
                    .manga,
                ]
            } else {
                vec![]
            };
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        self.list(p, q, f, None).await
    }
    #[expect(
        clippy::many_single_char_names,
        reason = "Short bindings mirror the upstream payload keys"
    )]
    async fn manga_update(
        &self,
        m: SManga,
        _: Vec<SChapter>,
        _: bool,
        _: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let s = slug(&m);
        let v = self
            .get(&format!("{}/api/v1/series/{s}", self.base()))
            .await?;
        let d = v.pointer("/data").unwrap_or(&serde_json::Value::Null);
        if d["title"].as_str().is_none() || d["slug"].as_str().is_none() {
            return Err(SourceError::Other("kotlinx.serialization.MissingFieldException: Fields [title, slug] are required for type with serial name 'eu.kanade.tachiyomi.extension.id.ikiru.IkiruSeriesDetailDto', but they were missing at path: $.data".into()));
        }
        let chapters = d["chapters"].as_array().map_or_else(Vec::new, |a| {
            a.iter()
                .map(|c| {
                    let n = c["chapterNumber"].as_f64().unwrap_or_default();
                    let number = chapter_number_string(n);
                    let title = string(c, "title").unwrap_or_default();
                    let lower = title.to_lowercase();
                    let name = lower.rfind("chapter").map_or_else(
                        || format!("Chapter {number}"),
                        |i| format!("Chapter{}", &title[i + 7..]),
                    );
                    SChapter {
                        url: format!("/manga/{s}/chapter-{number}"),
                        name,
                        chapter_number: serde_json::from_value(c["chapterNumber"].clone())
                            .unwrap_or_default(),
                        number: Some(number),
                        date_upload: c["publishedAt"]
                            .as_str()
                            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                            .map_or(0, |d| d.timestamp_millis()),
                        stats: ChapterStats {
                            views: c["viewsCount"].as_i64(),
                            ..ChapterStats::default()
                        },
                        ..SChapter::default()
                    }
                })
                .collect()
        });
        Ok(MangaUpdate {
            manga: details(d),
            chapters,
            related: None,
        })
    }
    #[expect(
        clippy::many_single_char_names,
        reason = "Short bindings mirror the upstream payload keys"
    )]
    async fn page_list(&self, c: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (s, n) = chapter_key(&c.url)
            .ok_or_else(|| SourceError::Other("Refresh the chapter list".into()))?;
        let v = self
            .get(&format!("{}/api/v1/series/{s}/chapters/{n}", self.base()))
            .await?;
        let mut a = v
            .pointer("/data/pages")
            .unwrap_or(&serde_json::Value::Null)
            .as_array()
            .cloned()
            .unwrap_or_default();
        a.sort_by_key(|p| p["pageNumber"].as_i64());
        Ok(a.iter()
            .enumerate()
            .map(|(i, p)| Page {
                index: i32::try_from(i).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: string(p, "imageUrl"),
                music_key: None,
            })
            .collect())
    }
    async fn urls(
        &self,
        m: Option<&SManga>,
        c: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            m.map(|m| format!("{}/series/{}", self.base(), slug(m))),
            c.iter()
                .map(|c| {
                    chapter_key(&c.url)
                        .map(|(s, n)| format!("{}/series/{s}/chapter/{n}", self.base()))
                })
                .collect(),
        ))
    }
    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let (0, PrefValue::Text(text)) = (position, value) {
            let next = if text.trim().is_empty() {
                Some(BASE.to_owned())
            } else {
                Url::parse(text.trim())
                    .ok()
                    .filter(|u| matches!(u.scheme(), "http" | "https"))
                    .map(|u| u.origin().ascii_serialization())
            };
            if let Some(next) = next
                && let Ok(mut base) = self.base.lock()
            {
                *base = next;
            }
        }
        self.preferences().await
    }
    async fn image_url(&self, p: &Page) -> Result<String, SourceError> {
        p.image_url.clone().ok_or(SourceError::Unsupported)
    }
    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
    async fn fetch_image(
        &self,
        p: &Page,
        progress: Option<tokio::sync::mpsc::Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let f = self.fetch_thumbnail(&self.image_url(p).await?).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(f)
    }
}

#[cfg(test)]
#[tokio::test]
async fn genres_appear_on_reset() {
    let tape = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/ikiru/id/tape");
    let source = Ikiru::new("id", Net::Tape(tape), Arc::new(|| 0));
    source
        .set_preference(0, PrefValue::Text("https://v1.ikiru.wtf".into()))
        .await
        .unwrap();
    assert!(matches!(
        source.filters().await.unwrap().last(),
        Some(Filter::Header { .. })
    ));
    let filters = source.filters().await.unwrap();
    assert!(matches!(filters.last(), Some(Filter::Group { filters, .. }) if !filters.is_empty()));
}
