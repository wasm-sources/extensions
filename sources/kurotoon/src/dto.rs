use chrono::DateTime;
use ext_common::api::{
    MangaStats, SChapter, SManga, STATUS_CANCELLED, STATUS_COMPLETED, STATUS_ON_HIATUS,
    STATUS_ONGOING, STATUS_UNKNOWN, SourceError,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::chapter_number_string;
use serde::Deserialize;
use serde_json::{Map, Value};

const EMPTY_DESCRIPTIONS: &[&str] = &["ยังไม่มีเรื่องย่อในตอนนี้", "ไม่มีคำอธิบาย"];

#[derive(Deserialize)]
pub(crate) struct SvelteData {
    nodes: Vec<Option<SvelteNode>>,
}

#[derive(Deserialize)]
struct SvelteNode {
    data: Option<Vec<Value>>,
    error: Option<SvelteError>,
}

#[derive(Deserialize)]
struct SvelteError {
    message: String,
}

impl SvelteData {
    pub(crate) fn to_json(&self) -> Result<Value, SourceError> {
        let node = self
            .nodes
            .last()
            .and_then(Option::as_ref)
            .ok_or_else(|| SourceError::Other("missing svelte node".to_owned()))?;
        let Some(values) = node.data.as_deref() else {
            let msg = node
                .error
                .as_ref()
                .map_or_else(|| "svelte error".to_owned(), |err| err.message.clone());
            return Err(SourceError::Other(msg));
        };
        Ok(resolve_value(values, 0))
    }
}

fn resolve_value(values: &[Value], pos: i64) -> Value {
    let Ok(index) = usize::try_from(pos) else {
        return Value::Null;
    };
    let Some(value) = values.get(index) else {
        return Value::Null;
    };
    match value {
        Value::Object(obj) => {
            let mut out = Map::with_capacity(obj.len());
            for (k, v) in obj {
                let resolved = v
                    .as_i64()
                    .map_or(Value::Null, |idx| resolve_value(values, idx));
                out.insert(k.clone(), resolved);
            }
            Value::Object(out)
        }
        Value::Array(arr) => {
            if arr.first().is_some_and(Value::is_string) {
                arr.get(1).cloned().unwrap_or(Value::Null)
            } else {
                let out = arr
                    .iter()
                    .map(|item| {
                        item.as_i64()
                            .map_or(Value::Null, |idx| resolve_value(values, idx))
                    })
                    .collect();
                Value::Array(out)
            }
        }
        primitive @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) => {
            primitive.clone()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchPage {
    pub(crate) search_results: Vec<Comic>,
    pub(crate) pagination: Pagination,
    pub(crate) filter_options: FilterOptions,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Pagination {
    pub(crate) has_next: bool,
}

#[derive(Deserialize)]
pub(crate) struct FilterOptions {
    pub(crate) genres: Vec<GenreOption>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct GenreOption {
    pub(crate) value: String,
    pub(crate) label: String,
    pub(crate) count: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ComicPage {
    pub(crate) comic: Comic,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Comic {
    pub(crate) slug: String,
    title: String,
    cover_url: Option<String>,
    description: Option<String>,
    status: String,
    #[serde(rename = "type")]
    kind: String,
    genres: Option<Vec<Genre>>,
    #[serde(default, deserialize_with = "deserialize_opt_i64")]
    views: Option<i64>,
}

impl Comic {
    pub(crate) fn to_smanga(&self, initialized: bool) -> SManga {
        let genre_names: Vec<String> = self
            .genres
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|g| g.name.clone())
            .collect();

        let status = match self.status.as_str() {
            "Ongoing" => STATUS_ONGOING,
            "Completed" => STATUS_COMPLETED,
            "Hiatus" => STATUS_ON_HIATUS,
            "Cancelled" => STATUS_CANCELLED,
            _ => STATUS_UNKNOWN,
        };

        let original_language = if genre_names.iter().any(|g| g == "มังงะเกาหลี")
        {
            Some("ko".to_owned())
        } else if genre_names.iter().any(|g| g == "มังงะจีน") {
            Some("zh".to_owned())
        } else if genre_names.iter().any(|g| g == "มังงะญี่ปุ่น") {
            Some("ja".to_owned())
        } else if self.kind == "Manhwa" {
            Some("ko".to_owned())
        } else if self.kind == "Manhua" {
            Some("zh".to_owned())
        } else {
            None
        };

        let mut desc_builder = MarkdownDescription::default();
        if let Some(desc) = self
            .description
            .as_deref()
            .filter(|d| !EMPTY_DESCRIPTIONS.contains(d))
        {
            desc_builder.description_text(desc);
        }

        let mut genres = genre_names;
        genres.push(self.kind.clone());

        let manga_stats = MangaStats {
            views: self.views,
            ..Default::default()
        };

        SManga {
            url: self.slug.clone(),
            title: Some(self.title.trim().to_owned()),
            thumbnail_url: self.cover_url.clone(),
            description: desc_builder.build(),
            status,
            initialized,
            original_language,
            genres,
            stats: manga_stats,
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Genre {
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterList {
    pub(crate) chapters: Vec<Chapter>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Chapter {
    slug: String,
    number: String,
    title: Option<String>,
    created_at: String,
}

impl Chapter {
    pub(crate) fn to_schapter(&self) -> Result<SChapter, SourceError> {
        let parsed = self
            .number
            .parse::<f64>()
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let num_str = chapter_number_string(parsed);
        let name = match self.title.as_deref() {
            Some(title) => format!("ตอนที่ {num_str} {title}"),
            None => format!("ตอนที่ {num_str}"),
        };
        let date_upload =
            DateTime::parse_from_rfc3339(&self.created_at).map_or(0, |dt| dt.timestamp_millis());
        Ok(SChapter {
            url: self.slug.clone(),
            name,
            chapter_number: f64_to_f32(parsed),
            date_upload,
            number: Some(num_str),
            ..Default::default()
        })
    }
}

#[derive(Deserialize)]
pub(crate) struct ReaderPage {
    pub(crate) chapter: ChapterImages,
    pub(crate) comic: Comic,
}

#[derive(Deserialize)]
pub(crate) struct ChapterImages {
    pub(crate) images: Vec<String>,
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "chapter numbers fit within f32 precision"
)]
const fn f64_to_f32(value: f64) -> f32 {
    value as f32
}

fn deserialize_opt_i64<'de, D>(deserializer: D) -> Result<Option<i64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    match value {
        Some(Value::Number(num)) => Ok(num.as_i64()),
        Some(Value::String(text)) => Ok(text.trim().parse::<i64>().ok()),
        _ => Ok(None),
    }
}
