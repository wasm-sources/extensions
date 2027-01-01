use ext_common::api::SourceError;
use serde::Serialize;
use serde_json::{Value, json};

use crate::dto::LivewireResponse;

#[derive(Serialize)]
struct Payload<'a> {
    #[serde(rename = "_token")]
    token: &'a str,
    components: [Component<'a>; 1],
}

#[derive(Serialize)]
struct Component<'a> {
    snapshot: &'a str,
    updates: Updates<'a>,
    calls: Vec<Call<'a>>,
}

#[derive(Serialize)]
struct Updates<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    search: Option<&'a str>,
}

#[derive(Serialize)]
struct Call<'a> {
    method: &'a str,
    params: Vec<Value>,
    metadata: Value,
}

fn encode(payload: &Payload<'_>) -> Result<Vec<u8>, SourceError> {
    serde_json::to_vec(payload).map_err(|error| SourceError::Other(error.to_string()))
}

pub(crate) fn search_body(
    token: &str,
    snapshot: &str,
    query: &str,
) -> Result<Vec<u8>, SourceError> {
    encode(&Payload {
        token,
        components: [Component {
            snapshot,
            updates: Updates {
                search: Some(query),
            },
            calls: vec![Call {
                method: "$commit",
                params: Vec::new(),
                metadata: json!({ "type": "model.live" }),
            }],
        }],
    })
}

pub(crate) fn genre_body(
    token: &str,
    snapshot: &str,
    genres: &[i32],
) -> Result<Vec<u8>, SourceError> {
    encode(&Payload {
        token,
        components: [Component {
            snapshot,
            updates: Updates { search: None },
            calls: genres
                .iter()
                .map(|id| Call {
                    method: "toggleGenres",
                    params: vec![json!(id)],
                    metadata: json!({}),
                })
                .collect(),
        }],
    })
}

pub(crate) fn page_body(token: &str, snapshot: &str, page: i32) -> Result<Vec<u8>, SourceError> {
    encode(&Payload {
        token,
        components: [Component {
            snapshot,
            updates: Updates { search: None },
            calls: vec![Call {
                method: "gotoPage",
                params: vec![json!(page), json!("page")],
                metadata: json!({}),
            }],
        }],
    })
}

pub(crate) fn response_html(body: &str) -> Result<String, SourceError> {
    let parsed: LivewireResponse = serde_json::from_str(body)
        .map_err(|error| SourceError::Other(format!("livewire response: {error}")))?;
    Ok(parsed
        .first()
        .and_then(|component| component.effects.as_ref())
        .and_then(|effects| effects.html.clone())
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_body_matches_the_livewire_shape() {
        let body = search_body("tok", "snap", "love").expect("body");
        assert_eq!(
            String::from_utf8(body).expect("utf8"),
            r#"{"_token":"tok","components":[{"snapshot":"snap","updates":{"search":"love"},"calls":[{"method":"$commit","params":[],"metadata":{"type":"model.live"}}]}]}"#
        );
    }

    #[test]
    fn page_body_encodes_the_page_call() {
        let body = page_body("tok", "snap", 3).expect("body");
        assert_eq!(
            String::from_utf8(body).expect("utf8"),
            r#"{"_token":"tok","components":[{"snapshot":"snap","updates":{},"calls":[{"method":"gotoPage","params":[3,"page"],"metadata":{}}]}]}"#
        );
    }

    #[test]
    fn genre_body_makes_one_call_per_genre() {
        let body = genre_body("tok", "snap", &[9, 34]).expect("body");
        assert_eq!(
            String::from_utf8(body).expect("utf8"),
            r#"{"_token":"tok","components":[{"snapshot":"snap","updates":{},"calls":[{"method":"toggleGenres","params":[9],"metadata":{}},{"method":"toggleGenres","params":[34],"metadata":{}}]}]}"#
        );
    }
}
