use ext_common::api::SourceError;
use serde::{Deserialize, Serialize};

#[derive(Serialize)]
struct GraphQlRequest<V> {
    query: String,
    variables: V,
}

impl<V: Serialize> GraphQlRequest<V> {
    fn to_body(&self) -> Result<String, SourceError> {
        serde_json::to_string(self).map_err(|error| SourceError::Other(error.to_string()))
    }
}

#[derive(Serialize)]
struct EntriesVariables<'a> {
    inputs: EntriesInput<'a>,
}

#[derive(Serialize)]
struct EntriesInput<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    genre: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    genres: Option<Vec<&'a str>>,
    page: i32,
    limit: i32,
    adult: bool,
    #[serde(rename = "is_hide")]
    is_hide: bool,
}

#[derive(Serialize)]
struct EntryVariables<'a> {
    inputs: EntryInput<'a>,
}

#[derive(Serialize)]
struct EntryInput<'a> {
    #[serde(rename = "title_normalized")]
    title_normalized: &'a str,
}

#[derive(Serialize)]
struct LimitVariables {
    limit: i32,
}

#[derive(Deserialize)]
struct Envelope<T> {
    data: Option<T>,
    #[serde(default)]
    errors: Vec<GraphQlError>,
}

#[derive(Deserialize)]
struct GraphQlError {
    message: String,
}

pub(crate) fn entries_body(
    query: &str,
    kind: &str,
    key: Option<&str>,
    genre: Option<&str>,
    page: i32,
    limit: i32,
) -> Result<String, SourceError> {
    let inputs = EntriesInput {
        kind,
        key,
        genre,
        genres: genre.map(|genre| vec![genre]),
        page,
        limit,
        adult: true,
        is_hide: false,
    };
    GraphQlRequest {
        query: query.to_owned(),
        variables: EntriesVariables { inputs },
    }
    .to_body()
}

pub(crate) fn entry_body(query: &str, title_normalized: &str) -> Result<String, SourceError> {
    GraphQlRequest {
        query: query.to_owned(),
        variables: EntryVariables {
            inputs: EntryInput { title_normalized },
        },
    }
    .to_body()
}

pub(crate) fn genres_body(query: &str, limit: i32) -> Result<String, SourceError> {
    GraphQlRequest {
        query: query.to_owned(),
        variables: LimitVariables { limit },
    }
    .to_body()
}

pub(crate) fn parse<T: for<'de> Deserialize<'de>>(body: &[u8]) -> Result<T, SourceError> {
    let envelope: Envelope<T> =
        serde_json::from_slice(body).map_err(|error| SourceError::Other(error.to_string()))?;
    if !envelope.errors.is_empty() {
        let message = envelope
            .errors
            .iter()
            .map(|error| error.message.clone())
            .collect::<Vec<_>>()
            .join("\n");
        return Err(SourceError::Other(message));
    }
    envelope.data.ok_or_else(|| {
        SourceError::Other("GraphQL response is missing the 'data' field".to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queries::{ENTRIES_QUERY, PAGES_QUERY};

    #[test]
    fn serializes_the_recorded_request_shape() {
        assert_eq!(
            entries_body(ENTRIES_QUERY, "new", None, None, 1, 30).unwrap(),
            r#"{"query":"\n    query ($inputs: InputEntries) {\n        entries(inputs: $inputs) {\n            docs {\n                title\n                title_normalized\n                thumbnail\n            }\n            totalPages\n        }\n    }\n","variables":{"inputs":{"type":"new","page":1,"limit":30,"adult":true,"is_hide":false}}}"#
        );
        assert_eq!(
            entry_body(PAGES_QUERY, "5701609").unwrap(),
            format!(
                r#"{{"query":{},"variables":{{"inputs":{{"title_normalized":"5701609"}}}}}}"#,
                serde_json::to_string(PAGES_QUERY).unwrap()
            )
        );
    }

    #[test]
    fn reads_graphql_errors() {
        let error = parse::<serde_json::Value>(br#"{"errors":[{"message":"nope"}]}"#);
        assert!(error.is_err());
        let value: serde_json::Value = parse(br#"{"data":{"entry":null}}"#).unwrap();
        assert!(value.get("entry").unwrap().is_null());
    }
}
