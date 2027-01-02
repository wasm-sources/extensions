use chrono::DateTime;
use ext_common::api::{ExtraInfo, MangaStats, Page, SChapter, SManga, SourceError};
use ext_common::metadata::{chapter_number_string, rating_from_scale};
use serde::Deserialize;
use serde_json::{Map, Value};

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
struct SvelteResponse {
    #[serde(default)]
    nodes: Option<Vec<SvelteNode>>,
}

#[derive(Deserialize)]
struct SvelteNode {
    #[serde(default)]
    data: Option<Vec<Value>>,
    #[serde(default)]
    error: Option<SvelteError>,
}

#[derive(Deserialize)]
struct SvelteError {
    message: String,
}

pub(crate) struct SvelteData {
    array: Vec<Value>,
}

impl SvelteData {
    pub(crate) fn get_object(&self, index: usize) -> Option<&Map<String, Value>> {
        self.array.get(index).and_then(Value::as_object)
    }

    pub(crate) fn get_array(&self, index: usize) -> Option<&Vec<Value>> {
        self.array.get(index).and_then(Value::as_array)
    }

    pub(crate) fn get_string(&self, index: usize) -> Option<String> {
        self.array.get(index).and_then(primitive_content)
    }

    pub(crate) fn get_int(&self, index: usize) -> Option<i32> {
        self.array.get(index).and_then(value_as_i32)
    }

    pub(crate) fn resolve_object(
        &self,
        node: &Map<String, Value>,
        key: &str,
    ) -> Option<&Map<String, Value>> {
        let index = node.get(key).and_then(value_as_index)?;
        self.get_object(index)
    }

    pub(crate) fn resolve_array(
        &self,
        node: &Map<String, Value>,
        key: &str,
    ) -> Option<&Vec<Value>> {
        let index = node.get(key).and_then(value_as_index)?;
        self.get_array(index)
    }

    pub(crate) fn resolve_string(&self, node: &Map<String, Value>, key: &str) -> Option<String> {
        let index = node.get(key).and_then(value_as_index)?;
        self.get_string(index)
    }

    pub(crate) fn resolve_int(&self, node: &Map<String, Value>, key: &str) -> Option<i32> {
        let index = node.get(key).and_then(value_as_index)?;
        self.get_int(index)
    }

    pub(crate) fn resolve_i64(&self, node: &Map<String, Value>, key: &str) -> Option<i64> {
        let index = node.get(key).and_then(value_as_index)?;
        match self.array.get(index)? {
            Value::Number(n) => n.as_i64(),
            Value::String(s) => s.trim().parse().ok(),
            Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
        }
    }

    pub(crate) fn resolve_f64(&self, node: &Map<String, Value>, key: &str) -> Option<f64> {
        let index = node.get(key).and_then(value_as_index)?;
        match self.array.get(index)? {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse().ok(),
            Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
        }
    }

    pub(crate) fn resolve_date(&self, node: &Map<String, Value>, key: &str) -> i64 {
        let Some(date_array) = self.resolve_array(node, key) else {
            return 0;
        };
        let Some(date_str) = date_array.get(1).and_then(primitive_content) else {
            return 0;
        };
        DateTime::parse_from_rfc3339(&date_str)
            .ok()
            .map_or(0, |dt| dt.timestamp_millis())
    }

    pub(crate) fn to_manga_list(&self, indices: &[Value], base_url: &str) -> Vec<SManga> {
        indices
            .iter()
            .filter_map(|el| {
                let idx = value_as_index(el)?;
                let obj = self.get_object(idx)?;
                self.parse_manga_details(obj, base_url)
            })
            .collect()
    }

    pub(crate) fn parse_manga_details(
        &self,
        series_obj: &Map<String, Value>,
        base_url: &str,
    ) -> Option<SManga> {
        let name = self.resolve_string(series_obj, "name")?;
        let slug = self.resolve_string(series_obj, "slug")?;
        let thumbnail_url = self
            .resolve_string(series_obj, "image")
            .and_then(|image| resolve_upload_url(&image, base_url));
        let mut manga = SManga {
            url: format!("/manga/{slug}"),
            title: Some(name),
            thumbnail_url,
            ..SManga::default()
        };
        manga.description = self
            .resolve_string(series_obj, "description")
            .map(|d| ext_common::markdown::escape_markdown(d.trim()))
            .filter(|d| !d.trim().is_empty());
        manga.status = match self.resolve_int(series_obj, "status") {
            Some(1) => STATUS_ONGOING,
            Some(2) => STATUS_COMPLETED,
            Some(3) => STATUS_ON_HIATUS,
            _ => STATUS_UNKNOWN,
        };

        if let Some(cat_array) = self.resolve_array(series_obj, "resolvedCategories") {
            manga.genres = cat_array
                .iter()
                .filter_map(|el| {
                    let idx = value_as_index(el)?;
                    let obj = self.get_object(idx)?;
                    self.resolve_string(obj, "title")
                })
                .collect();
        }

        let title = manga.title.as_deref().unwrap_or_default();
        let mut alt_titles = Vec::new();
        for key in ["nameNative", "nameRomaji"] {
            if let Some(raw) = self.resolve_string(series_obj, key) {
                let alt = raw.trim().to_owned();
                if !alt.is_empty() && alt != title.trim() && !alt_titles.contains(&alt) {
                    alt_titles.push(alt);
                }
            }
        }
        manga.alt_titles = alt_titles;
        manga.original_language = match self.resolve_int(series_obj, "country") {
            Some(1) => Some("zh".to_owned()),
            Some(2) => Some("ko".to_owned()),
            Some(3) => Some("ja".to_owned()),
            _ => None,
        };
        manga.rating = self
            .resolve_f64(series_obj, "point")
            .and_then(|point| rating_from_scale(point, 10.0, None));
        let mut extra_info = Vec::new();
        let release_date = self.resolve_string(series_obj, "releaseDate").or_else(|| {
            self.resolve_array(series_obj, "releaseDate")
                .and_then(|arr| arr.get(1))
                .and_then(primitive_content)
        });
        if let Some(release_date) = release_date {
            let year: String = release_date.chars().take(4).collect();
            if !year.trim().is_empty() {
                extra_info.push(ExtraInfo {
                    label: "Çıkış Yılı".to_owned(),
                    value: year,
                });
            }
        }
        if let Some(bottom_info) = self.resolve_string(series_obj, "bottomInfo")
            && !bottom_info.trim().is_empty()
        {
            extra_info.push(ExtraInfo {
                label: "Bilgi".to_owned(),
                value: bottom_info,
            });
        }
        manga.extra_info = extra_info;
        manga.stats = MangaStats {
            views: self.resolve_i64(series_obj, "totalView"),
            ..MangaStats::default()
        };

        Some(manga)
    }

    pub(crate) fn parse_chapter_list(&self, series_obj: &Map<String, Value>) -> Vec<SChapter> {
        let Some(series_slug) = self.resolve_string(series_obj, "slug") else {
            return Vec::new();
        };
        let Some(chapters_array) = self.resolve_array(series_obj, "SeriesEpisode") else {
            return Vec::new();
        };

        chapters_array
            .iter()
            .filter_map(|el| {
                let idx = value_as_index(el)?;
                let chap_obj = self.get_object(idx)?;
                let slug = self.resolve_string(chap_obj, "slug")?;
                let chap_name = self.resolve_string(chap_obj, "name");
                let chap_order = self
                    .resolve_string(chap_obj, "order")
                    .map(|order| order.strip_suffix(".0").unwrap_or(&order).to_owned());

                let mut name = String::new();
                if let Some(order) = &chap_order {
                    name.push_str("Bölüm ");
                    name.push_str(order);
                }
                if let Some(cn) = &chap_name
                    && !cn.trim().is_empty()
                    && chap_order.as_deref() != Some(cn.as_str())
                {
                    if !name.is_empty() {
                        name.push_str(" - ");
                    }
                    name.push_str(cn);
                }
                if name.is_empty() {
                    name.push_str("Bölüm");
                }

                let order_val = chap_order
                    .as_deref()
                    .and_then(|order| order.parse::<f64>().ok());
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_possible_truncation,
                    reason = "SChapter.chapter_number is f32"
                )]
                let chapter_number = order_val.map_or(-1.0, |v| v as f32);
                let number = order_val.map(chapter_number_string);
                Some(SChapter {
                    url: format!("/manga/{series_slug}/{slug}"),
                    name,
                    chapter_number,
                    number,
                    date_upload: self.resolve_date(chap_obj, "createdDate"),
                    ..SChapter::default()
                })
            })
            .collect()
    }

    pub(crate) fn parse_page_list(
        &self,
        images_array: &[Value],
        base_url: &str,
        cdn_url: Option<&str>,
    ) -> Vec<Page> {
        images_array
            .iter()
            .enumerate()
            .filter_map(|(index, el)| {
                let img_idx = value_as_index(el)?;
                let image_path = self.get_string(img_idx)?;
                let page_index = i32::try_from(index).ok()?;
                Some(Page {
                    index: page_index,
                    url: String::new(),
                    image_url: Some(resolve_image_url(&image_path, base_url, cdn_url)),
                    music_key: None,
                })
            })
            .collect()
    }
}

pub(crate) fn parse_svelte_root(body: &str) -> Result<Option<SvelteData>, SourceError> {
    let response: SvelteResponse = serde_json::from_str(body)
        .map_err(|error| SourceError::Other(format!("invalid svelte json: {error}")))?;
    let Some(last) = response
        .nodes
        .and_then(|nodes| nodes.into_iter().next_back())
    else {
        return Ok(None);
    };
    let Some(data) = last.data else {
        if let Some(err) = last.error {
            return Err(SourceError::Other(err.message));
        }
        return Ok(None);
    };
    let svelte = SvelteData { array: data };
    if svelte.get_object(0).is_none() {
        return Ok(None);
    }
    Ok(Some(svelte))
}

fn resolve_upload_url(image_path: &str, base_url: &str) -> Option<String> {
    let upload_base = format!("{}/upload/", base_url.trim_end_matches('/'));
    let parsed = url::Url::parse(&upload_base).ok()?;
    let rel = image_path.strip_prefix('/').unwrap_or(image_path);
    parsed.join(rel).ok().map(String::from)
}

pub(crate) fn resolve_image_url(image_path: &str, base_url: &str, cdn_url: Option<&str>) -> String {
    let base = cdn_url.unwrap_or(base_url);
    if let Ok(parsed) = url::Url::parse(base)
        && let Ok(joined) = parsed.join(image_path)
    {
        return joined.into();
    }
    if image_path.starts_with("http") {
        return image_path.to_owned();
    }
    let base_img_url = base.strip_suffix('/').unwrap_or(base);
    let path = image_path.strip_prefix('/').unwrap_or(image_path);
    format!("{base_img_url}/{path}")
}

fn primitive_content(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

fn value_as_i32(value: &Value) -> Option<i32> {
    match value {
        Value::Number(n) => n.as_i64().and_then(|v| i32::try_from(v).ok()),
        Value::String(s) => s.parse().ok(),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
    }
}

fn value_as_index(value: &Value) -> Option<usize> {
    usize::try_from(value_as_i32(value)?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_image_url_handles_cdn_and_absolute_urls() {
        assert_eq!(
            resolve_image_url(
                "https://example.com/a.avif",
                "https://uzaymanga.com",
                Some("https://cdn.example.com"),
            ),
            "https://example.com/a.avif"
        );
        assert_eq!(
            resolve_image_url(
                "/thumbnail/a.avif",
                "https://uzaymanga.com",
                Some("https://cdn.example.com/"),
            ),
            "https://cdn.example.com/thumbnail/a.avif"
        );
        assert_eq!(
            resolve_image_url("thumbnail/a.avif", "https://uzaymanga.com/", None),
            "https://uzaymanga.com/thumbnail/a.avif"
        );
    }

    #[test]
    fn parses_devalue_chapters_and_dates() {
        let body = r#"{
            "type": "data",
            "nodes": [
                {"type": "skip"},
                {
                    "type": "data",
                    "data": [
                        {"series": 1},
                        {"slug": 2, "SeriesEpisode": 3},
                        "demo-slug",
                        [4, 9, 13],
                        {"name": 5, "order": 6, "slug": 7, "createdDate": 8},
                        "10",
                        10.0,
                        "10-bolum",
                        ["Date", "2026-12-04T18:25:23.000Z"],
                        {"name": 10, "order": 11, "slug": 12, "createdDate": -1},
                        "Final",
                        "11.5",
                        "11-5-bolum",
                        {"name": -1, "order": -1, "slug": 14, "createdDate": -1},
                        "unnamed"
                    ]
                }
            ]
        }"#;

        let svelte = parse_svelte_root(body).unwrap().unwrap();
        let root = svelte.get_object(0).unwrap();
        let series = svelte.resolve_object(root, "series").unwrap();
        let chapters = svelte.parse_chapter_list(series);

        assert_eq!(chapters.len(), 3);
        assert_eq!(chapters.first().unwrap().name, "Bölüm 10");
        assert_eq!(chapters.first().unwrap().url, "/manga/demo-slug/10-bolum");
        assert_eq!(chapters.first().unwrap().date_upload, 1_796_408_723_000);

        assert_eq!(chapters.get(1).unwrap().name, "Bölüm 11.5 - Final");
        assert_eq!(chapters.get(1).unwrap().date_upload, 0);

        assert_eq!(chapters.get(2).unwrap().name, "Bölüm");
        assert_eq!(chapters.get(2).unwrap().url, "/manga/demo-slug/unnamed");
    }

    #[test]
    fn error_node_returns_none() {
        let body = r#"{"type":"data","nodes":[{"type":"skip"},{"type":"error","status":404}]}"#;
        assert!(parse_svelte_root(body).unwrap().is_none());
    }
}
