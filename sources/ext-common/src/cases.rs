use std::path::Path;

use serde::Deserialize;
use serde_json::Value;
use suwayomi_source_api::{FilterChange, Page, PrefValue, SChapter, SManga, Source, SourceError};

#[derive(Debug)]
pub struct CaseFailure {
    pub case: String,
    pub expected: Value,
    pub actual: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    method: String,
    params: Value,
    result: Option<Value>,
    error: Option<Value>,
    recorded_at: i64,
}

pub async fn run_cases<S, F>(dir: &Path, make: F) -> Result<Vec<CaseFailure>, String>
where
    S: Source,
    F: Fn(i64) -> S,
{
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .map_err(|error| format!("{}: {error}", dir.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    names.sort();
    let mut failures = Vec::new();
    for path in names {
        let text = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
        let case: Case =
            serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
        let source = make(case.recorded_at);
        let actual = call(&source, &case.method, &case.params).await;
        let expected = match (&case.result, &case.error) {
            (Some(result), _) => Ok(result.clone()),
            (None, Some(error)) => Err(error.clone()),
            (None, None) => Ok(Value::Null),
        };
        if !matches(&expected, &actual) {
            failures.push(CaseFailure {
                case: path
                    .file_name()
                    .map_or_default(|n| n.to_string_lossy().into_owned()),
                expected: expected.unwrap_or_else(|error| error),
                actual: actual.unwrap_or_else(|error| error_json(&error)),
            });
        }
    }
    Ok(failures)
}

fn error_json(error: &SourceError) -> Value {
    let code = match error {
        SourceError::Http { .. } => -32001,
        SourceError::Io { .. } => -32002,
        SourceError::NotFound => -32003,
        SourceError::Unsupported => -32004,
        SourceError::Other(_) => -32000,
    };
    serde_json::json!({ "code": code, "message": error.to_string() })
}

fn matches(expected: &Result<Value, Value>, actual: &Result<Value, SourceError>) -> bool {
    match (expected, actual) {
        (Ok(expected), Ok(actual)) => same(expected, actual),
        (Err(expected), Err(actual)) => {
            let got = error_json(actual);
            expected.get("code") == got.get("code")
                && match actual {
                    SourceError::Http { code } => expected
                        .get("message")
                        .and_then(Value::as_str)
                        .is_some_and(|message| message.ends_with(&code.to_string())),
                    SourceError::Io { .. }
                    | SourceError::Unsupported
                    | SourceError::NotFound
                    | SourceError::Other(_) => true,
                }
        }
        _ => false,
    }
}

const TACHIYOMIX_17_KEYS: &[&str] = &[
    "alt_titles",
    "banner",
    "language",
    "original_language",
    "content_rating",
    "rating",
    "genres",
    "external_links",
    "extra_info",
    "trackers",
    "stats",
    "reading_mode",
    "thumbnail",
    "volume",
    "number",
    "scanlators",
    "content_access",
    "note",
    "has_music",
    "musicKey",
    "related",
];

fn same(expected: &Value, actual: &Value) -> bool {
    match (expected, actual) {
        (Value::Object(expected), Value::Object(actual)) => {
            expected.iter().all(|(key, value)| {
                let other = actual.get(key).unwrap_or(&Value::Null);
                match key.as_str() {
                    "url" if value.is_null() => true,
                    "chapter_number" => match (value.as_f64(), other.as_f64()) {
                        #[expect(
                            clippy::as_conversions,
                            clippy::cast_possible_truncation,
                            reason = "SChapter.chapter_number is f32 (ADR-010)"
                        )]
                        (Some(a), Some(b)) => (a as f32).to_bits() == (b as f32).to_bits(),
                        _ => value == other,
                    },
                    "date_upload" => match (value.as_i64(), other.as_i64()) {
                        (Some(a), Some(b)) => (a - b).abs() <= 10_000,
                        _ => value == other,
                    },
                    _ => same(value, other),
                }
            }) && actual
                .keys()
                .all(|key| expected.contains_key(key) || TACHIYOMIX_17_KEYS.contains(&key.as_str()))
        }
        (Value::Array(expected), Value::Array(actual)) => {
            expected.len() == actual.len() && expected.iter().zip(actual).all(|(e, a)| same(e, a))
        }
        (Value::Number(expected), Value::Number(actual)) => expected.as_f64() == actual.as_f64(),
        _ => expected == actual,
    }
}

fn param<T: serde::de::DeserializeOwned>(params: &Value, key: &str) -> Result<T, SourceError> {
    serde_json::from_value(params.get(key).cloned().unwrap_or(Value::Null))
        .map_err(|error| SourceError::Other(format!("case param {key}: {error}")))
}

fn json<T: serde::Serialize>(value: &T) -> Result<Value, SourceError> {
    serde_json::to_value(value).map_err(|error| SourceError::Other(error.to_string()))
}

async fn call<S: Source>(source: &S, method: &str, params: &Value) -> Result<Value, SourceError> {
    let page = || param::<i32>(params, "page");
    match method {
        "source.info" => json(source.info()),
        "source.filters" => json(&source.filters().await?),
        "source.preferences" => json(&source.preferences().await?),
        "source.popular" => json(&source.popular(page()?).await?),
        "source.latest" => json(&source.latest(page()?).await?),
        "source.search" => {
            let query: String = param(params, "query")?;
            let filters: Vec<FilterChange> = param(params, "filters")?;
            json(&source.search(page()?, &query, &filters).await?)
        }
        "source.mangaUpdate" => {
            let update = source
                .manga_update(
                    param::<SManga>(params, "manga")?,
                    param::<Vec<SChapter>>(params, "chapters")?,
                    param(params, "fetchDetails")?,
                    param(params, "fetchChapters")?,
                )
                .await?;
            json(&update)
        }
        "source.urls" => {
            let manga: Option<SManga> = param(params, "manga")?;
            let chapters: Vec<SChapter> = param(params, "chapters")?;
            let (manga_url, chapter_urls) = source.urls(manga.as_ref(), &chapters).await?;
            Ok(serde_json::json!({ "mangaUrl": manga_url, "chapterUrls": chapter_urls }))
        }
        "source.pageList" => json(
            &source
                .page_list(&param::<SChapter>(params, "chapter")?)
                .await?,
        ),
        "source.imageUrl" => json(&source.image_url(&param::<Page>(params, "page")?).await?),
        "source.isResolvable" => {
            let url: String = param(params, "url")?;
            json(&source.is_resolvable(&url).await?)
        }
        "source.resolve" => {
            let url: String = param(params, "url")?;
            json(&source.resolve(&url).await?)
        }
        "source.setPreference" => {
            let position: usize = param(params, "position")?;
            let value: PrefValue = param(params, "value")?;
            json(&source.set_preference(position, value).await?)
        }
        other => Err(SourceError::Other(format!("unknown case method {other}"))),
    }
}
