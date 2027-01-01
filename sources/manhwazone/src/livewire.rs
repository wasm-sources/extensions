use ext_common::api::{SChapter, SourceError};
use serde::Serialize;
use serde_json::{Map, Value};

#[derive(Serialize)]
pub(crate) struct LivewireRequest<'a> {
    #[serde(rename = "_token")]
    token: &'a str,
    components: Vec<LivewireComponent<'a>>,
}

#[derive(Serialize)]
struct LivewireComponent<'a> {
    snapshot: &'a str,
    updates: Map<String, Value>,
    calls: Vec<LivewireCall<'static>>,
}

#[derive(Serialize)]
struct LivewireCall<'a> {
    path: &'a str,
    method: &'a str,
    params: Vec<&'a str>,
}

impl<'a> LivewireRequest<'a> {
    pub(crate) fn boot_load(token: &'a str, snapshot: &'a str) -> Result<String, SourceError> {
        let request = Self {
            token,
            components: vec![LivewireComponent {
                snapshot,
                updates: Map::new(),
                calls: vec![LivewireCall {
                    path: "",
                    method: "bootLoad",
                    params: Vec::new(),
                }],
            }],
        };
        serde_json::to_string(&request).map_err(|error| SourceError::Other(error.to_string()))
    }
}

pub(crate) fn parse_chapters(body: &str) -> Vec<SChapter> {
    let Ok(update) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let Some(snapshot) = update
        .get("components")
        .and_then(Value::as_array)
        .and_then(|components| components.first())
        .and_then(|component| component.get("snapshot"))
        .and_then(Value::as_str)
    else {
        return Vec::new();
    };
    let Ok(snapshot) = serde_json::from_str::<Value>(snapshot) else {
        return Vec::new();
    };
    let Some(entries) = snapshot
        .get("data")
        .and_then(|data| data.get("chapters"))
        .and_then(Value::as_array)
        .and_then(|chapters| chapters.first())
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|entry| entry.as_array()?.first())
        .filter_map(|chapter| {
            let web_url = chapter.get("web_url")?.as_str()?;
            Some(SChapter {
                url: web_url.to_owned(),
                name: chapter
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("Chapter")
                    .to_owned(),
                date_upload: crate::date::parse_chapter_date(
                    chapter.get("published").and_then(Value::as_str),
                ),
                ..SChapter::default()
            })
        })
        .collect()
}
