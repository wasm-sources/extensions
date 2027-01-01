#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, TriState,
};
use ext_common::{Net, Request};
use serde_json::Value;
use std::fmt::Write;
use std::sync::Arc;
use url::Url;

const BASE: &str = "https://mimihentai.moe";
pub struct MiMi {
    info: SourceInfo,
    net: Net,
    rate: ext_common::RateLimit,
    genres: std::sync::Mutex<Option<Vec<(String, String)>>>,
}
impl MiMi {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            net,
            rate: ext_common::RateLimit::default(),
            genres: std::sync::Mutex::new(None),
            info: SourceInfo {
                id: 2_558_772_350_527_638_641,
                name: "MiMi".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MiMi ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }
    async fn get(&self, url: &str) -> Result<ext_common::Response, SourceError> {
        if matches!(self.net, Net::Host(_)) {
            self.rate.wait(3, 1);
        }
        self.net.send(Request::get(url)).await?.success()
    }
    async fn json(&self, path: &str) -> Result<Value, SourceError> {
        let response = self.get(&format!("{BASE}/api/{path}")).await?;
        serde_json::from_slice(&response.body).map_err(|e| SourceError::Other(e.to_string()))
    }
    async fn list(&self, path: &str) -> Result<MangasPage, SourceError> {
        let data = self.json(path).await?;
        Ok(MangasPage {
            mangas: array(&data, "items")
                .iter()
                .map(|v| manga(v, false))
                .collect(),
            has_next_page: data
                .pointer("/has_next")
                .unwrap_or(&serde_json::Value::Null)
                .as_bool()
                .unwrap_or(false),
        })
    }
}
fn array<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map_or(&[], Vec::as_slice)
}
fn string(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_owned()
}
#[expect(clippy::too_many_lines, reason = "extracts all manga detail fields")]
fn manga(v: &Value, details: bool) -> SManga {
    let id = v["id"].to_string();
    let mut result = SManga {
        url: id.clone(),
        title: Some(string(v, "title")),
        thumbnail_url: v["cover_url"].as_str().map(str::to_owned),
        ..SManga::default()
    };
    if details {
        let mut desc = String::new();
        for (key, label) in [
            ("alt_names", "Tên khác"),
            ("parodies", "Parody"),
            ("characters", "Nhân vật"),
            ("authors", "Code author"),
        ] {
            let values: Vec<String> = array(v, key)
                .iter()
                .map(|x| {
                    if key == "alt_names" {
                        x.as_str().unwrap_or_default().to_owned()
                    } else if key == "authors" {
                        x.get("id")
                            .map_or_else(|| "null".into(), ToString::to_string)
                    } else {
                        string(x, "name").trim().to_owned()
                    }
                })
                .collect();
            if !values.is_empty() {
                let _formatted = write!(desc, "{label}: {}\n\n", values.join(", "));
            }
        }
        let _formatted = write!(
            desc,
            "Code manga: {id}\n\n{}",
            v["description"].as_str().unwrap_or("null")
        );
        result.description = Some(desc);
        result.author = Some(
            array(v, "authors")
                .iter()
                .map(|x| string(x, "name"))
                .collect::<Vec<_>>()
                .join(", "),
        );
        let genre_names: Vec<String> = array(v, "genres")
            .iter()
            .map(|x| string(x, "name"))
            .collect();
        result.original_language = genre_names
            .iter()
            .find_map(|name| ext_common::metadata::comic_type_language(name))
            .map(str::to_owned);
        result.genre = Some(genre_names.join(", "));
        result.alt_titles = array(v, "alt_names")
            .iter()
            .filter_map(|x| x.as_str())
            .map(str::to_owned)
            .collect();
        result.content_rating = Some(ext_common::api::ContentRating::Adults);
        result.stats = ext_common::api::MangaStats {
            views: v["view"].as_i64(),
            likes: v["total_likes"].as_i64(),
            followers: v["follows"].as_i64(),
        };
        let mut extra_info = Vec::new();
        if let Some(count) = v["chapter_count"].as_i64() {
            extra_info.push(ext_common::api::ExtraInfo {
                label: "Số chương".to_owned(),
                value: count.to_string(),
            });
        }
        for (key, label) in [
            ("parodies", "Parody"),
            ("characters", "Nhân vật"),
            ("authors", "Code author"),
        ] {
            let values: Vec<String> = array(v, key)
                .iter()
                .map(|x| {
                    if key == "authors" {
                        x.get("id")
                            .map_or_else(|| "null".into(), ToString::to_string)
                    } else {
                        string(x, "name")
                    }
                })
                .collect();
            if !values.is_empty() {
                extra_info.push(ext_common::api::ExtraInfo {
                    label: label.to_owned(),
                    value: values.join(", "),
                });
            }
        }
        extra_info.push(ext_common::api::ExtraInfo {
            label: "Code manga".to_owned(),
            value: id,
        });
        result.extra_info = extra_info;
        result.initialized = true;
    }
    result
}
fn manga_id(query: &str) -> Option<String> {
    let url = Url::parse(query).ok()?;
    let mut parts = url.path_segments()?;
    if url.host_str()? != "mimihentai.moe" || parts.next()? != "manga" {
        return None;
    }
    parts.next().map(str::to_owned)
}

#[test]
fn manga_links() {
    assert_eq!(
        manga_id("https://mimihentai.moe/manga/42/chapter/3").as_deref(),
        Some("42")
    );
    assert_eq!(manga_id("https://example.org/manga/42"), None);
    assert_eq!(manga_id("title"), None);
}

fn advanced_search(filters: &[FilterChange]) -> bool {
    filters.iter().any(|f| {
        ([1, 2, 4].contains(&f.position) && f.text_state.as_ref().is_some_and(|v| !v.is_empty()))
            || (f.position == 5
                && f.group_change
                    .as_ref()
                    .and_then(|c| c.tri_state)
                    .is_some_and(|s| s != TriState::Ignore))
    })
}
fn date(s: &str) -> i64 {
    chrono::NaiveDateTime::parse_from_str(s.get(..19).unwrap_or(s), "%Y-%m-%dT%H:%M:%S")
        .map_or(0, |d| d.and_utc().timestamp_millis() - 7 * 3_600_000)
}
#[async_trait]
impl Source for MiMi {
    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }
    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<tokio::sync::mpsc::Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let result = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(result)
    }
    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url).await?.into_fetched())
    }
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let genres = self.genres.lock().ok().and_then(|g| g.clone());
        let mut filters = vec![
            Filter::Select {
                name: "Sắp xếp".into(),
                values: ["Mặc định", "Mới", "Likes", "Views", "Lưu", "Tên"]
                    .into_iter()
                    .map(String::from)
                    .collect(),
                default: 0,
            },
            Filter::Text {
                name: "Parody".into(),
                default: String::new(),
            },
            Filter::Text {
                name: "Nhân vật".into(),
                default: String::new(),
            },
            Filter::Header {
                name: "ID Tác giả (chỉ nhập số)".into(),
            },
            Filter::Text {
                name: "ID Tác giả".into(),
                default: String::new(),
            },
        ];
        if let Some(genres) = genres {
            if !genres.is_empty() {
                filters.push(Filter::Group {
                    name: "Thể loại".into(),
                    filters: genres
                        .into_iter()
                        .map(|(name, _)| Filter::TriState {
                            name,
                            default: TriState::Ignore,
                        })
                        .collect(),
                });
            }
        } else {
            if let Ok(data) = self.json("genres").await {
                let mut genres: Vec<_> = data
                    .as_array()
                    .map_or(&[][..], Vec::as_slice)
                    .iter()
                    .map(|v| (string(v, "name"), v["id"].to_string()))
                    .collect();
                genres.sort_by(|a, b| a.0.cmp(&b.0));
                if let Ok(mut cache) = self.genres.lock() {
                    *cache = Some(genres);
                }
            }
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: "Tap 'Reset' to load filters".into(),
            });
        }
        Ok(filters)
    }
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(&format!(
            "manga?sort=views&exclude_genre=196&page={page}&page_size=45"
        ))
        .await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(&format!(
            "manga?sort=updated_at&exclude_genre=196&page={page}&page_size=45"
        ))
        .await
    }
    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(id) = manga_id(query) {
            return Ok(MangasPage {
                mangas: vec![manga(&self.json(&format!("manga/{id}")).await?, true)],
                has_next_page: false,
            });
        }
        if filters
            .iter()
            .any(|f| f.position == 5 && f.group_change.is_some())
            && self.genres.lock().is_ok_and(|cache| cache.is_none())
        {
            self.filters().await?;
        }
        let sort = filters
            .iter()
            .find(|f| f.position == 0)
            .and_then(|f| f.select_state)
            .and_then(|i| usize::try_from(i).ok())
            .and_then(|i| ["", "updated_at", "likes", "views", "follows", "title"].get(i))
            .copied()
            .unwrap_or("");
        let advanced = advanced_search(filters);
        let path = if advanced {
            "manga/advanced-search"
        } else if sort.is_empty() {
            "manga/search"
        } else {
            "manga"
        };
        let mut url = Url::parse(&format!("{BASE}/api/{path}"))
            .map_err(|e| SourceError::Other(e.to_string()))?;
        {
            let mut q = url.query_pairs_mut();
            if advanced {
                for f in filters {
                    if f.position == 5
                        && let Some(child) = f.group_change.as_ref()
                        && let Some(state) = child.tri_state
                        && let Ok(index) = usize::try_from(child.position)
                        && let Some((_, id)) = self
                            .genres
                            .lock()
                            .ok()
                            .and_then(|g| g.as_ref().and_then(|v| v.get(index)).cloned())
                    {
                        match state {
                            TriState::Include => {
                                q.append_pair("genre", &id);
                            }
                            TriState::Exclude => {
                                q.append_pair("exclude_genre", &id);
                            }
                            TriState::Ignore => {}
                        }
                    }
                    if let Some(v) = &f.text_state
                        && !v.is_empty()
                    {
                        match f.position {
                            1 => {
                                q.append_pair("parody", v);
                            }
                            2 => {
                                q.append_pair("character", v);
                            }
                            4 => {
                                if let Ok(n) = v.parse::<i32>() {
                                    q.append_pair("author", &n.to_string());
                                }
                            }
                            _ => {}
                        }
                    }
                }
            } else if !sort.is_empty() {
                q.append_pair("sort", sort);
            }
            q.append_pair("page", &page.to_string())
                .append_pair("page_size", "24");
            if !query.trim().is_empty() {
                q.append_pair("title", query);
            }
        }
        self.list(
            url.as_str()
                .strip_prefix(&format!("{BASE}/api/"))
                .unwrap_or_default(),
        )
        .await
    }
    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = manga.url.rsplit('/').next().unwrap_or_default();
        let details = if fetch_details {
            self.json(&format!("manga/{id}")).await?
        } else {
            Value::Null
        };
        let chapter_data = if fetch_chapters {
            self.json(&format!("manga/{id}/chapters")).await?
        } else {
            Value::Null
        };
        let new_chapters = if fetch_chapters {
            chapter_data
                .as_array()
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .map(|v| {
                    let order = v["order"].as_i64().unwrap_or(0);
                    SChapter {
                        url: format!("{id}/{}", v["id"]),
                        name: v["title"]
                            .as_str()
                            .filter(|s| !s.trim().is_empty())
                            .map_or_else(|| format!("Chapter {order}"), str::to_owned),
                        chapter_number: order.to_string().parse().unwrap_or(-1.0),
                        number: order
                            .to_string()
                            .parse::<f64>()
                            .ok()
                            .map(ext_common::metadata::chapter_number_string),
                        date_upload: date(&string(v, "created_at")),
                        stats: ext_common::api::ChapterStats {
                            likes: v["likes"].as_i64(),
                            ..Default::default()
                        },
                        ..SChapter::default()
                    }
                })
                .collect()
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: if fetch_details {
                self::manga(&details, true)
            } else {
                manga
            },
            chapters: new_chapters,
            related: None,
        })
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let id = chapter
            .url
            .split_once('/')
            .map_or(chapter.url.as_str(), |(_, id)| id);
        let data = self.json(&format!("chapters/{id}")).await?;
        Ok((0..)
            .zip(array(&data, "pages"))
            .map(|(index, v)| Page {
                index,
                url: String::new(),
                image_url: Some(string(v, "image_url")),
                music_key: None,
            })
            .collect())
    }
    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|m| format!("{BASE}/manga/{}", m.url)),
            chapters
                .iter()
                .map(|c| {
                    let (m, ch) = c.url.split_once('/').unwrap_or((&c.url, &c.url));
                    Some(format!("{BASE}/manga/{m}/chapter/{ch}"))
                })
                .collect(),
        ))
    }
}
#[test]
fn date_parsing() {
    assert_eq!(date("1970-01-01T07:00:01"), 1000);
    assert_eq!(date("bad"), 0);
}

#[cfg(test)]
#[tokio::test]
async fn reset_loads_genres() {
    let tape = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/mimi/vi/tape");
    let source = MiMi::new("vi", Net::Tape(tape), Arc::new(|| 0));
    assert!(matches!(
        source.filters().await.unwrap().last(),
        Some(Filter::Header { .. })
    ));
    assert!(
        matches!(source.filters().await.unwrap().last(),Some(Filter::Group {filters,..}) if !filters.is_empty())
    );
}
