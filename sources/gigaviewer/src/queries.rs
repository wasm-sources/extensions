use ext_common::api::SourceError;
use serde::de::DeserializeOwned;
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};

const SERIES_LIST_ITEM_FRAGMENT: &str = "fragment SeriesListItem on Series {\n  databaseId\n  title\n  thumbnailUri\n  firstEpisode {\n    permalink\n  }\n  firstVolume {\n    permalink\n  }\n  latestEpisode {\n    publishedAt\n  }\n  latestVolume {\n    thumbnailUri\n  }\n  likeCount\n}";

const SERIES_LIST_FRAGMENT: &str = "fragment SeriesList on Node {\n  ... on SerialGroup {\n    series {\n      edges {\n        node {\n          ...SeriesListItem\n        }\n      }\n    }\n  }\n  ... on Genre {\n    series {\n      edges {\n        node {\n          ...SeriesListItem\n        }\n      }\n    }\n  }\n}\nfragment SeriesListItem on Series {\n  databaseId\n  title\n  thumbnailUri\n  firstEpisode {\n    permalink\n  }\n  firstVolume {\n    permalink\n  }\n  latestEpisode {\n    publishedAt\n  }\n  latestVolume {\n    thumbnailUri\n  }\n  likeCount\n}";

pub(crate) const SEARCH_QUERY: &str = "query Search($keyword: String!) {\n  searchSeries(keyword: $keyword) {\n    edges {\n      node {\n        ...SeriesListItem\n      }\n    }\n  }\n}\nfragment SeriesListItem on Series {\n  databaseId\n  title\n  thumbnailUri\n  firstEpisode {\n    permalink\n  }\n  firstVolume {\n    permalink\n  }\n  latestEpisode {\n    publishedAt\n  }\n  latestVolume {\n    thumbnailUri\n  }\n  likeCount\n}";

pub(crate) const SERIES_QUERY: &str = "query Series($id: String!) {\n  series(databaseId: $id) {\n    databaseId\n    title\n    author {\n      name\n    }\n    description\n    thumbnailUri\n    firstEpisode {\n      permalink\n    }\n    firstVolume {\n      permalink\n    }\n    latestVolume {\n      thumbnailUri\n    }\n    episodes: readableProducts(types: [EPISODE], first: 0) {\n      totalCount\n    }\n    volumes: readableProducts(types: [VOLUME], first: 0) {\n      totalCount\n    }\n  }\n}";

#[must_use]
pub(crate) fn series_list_query(keys: &[String]) -> String {
    let definitions = keys
        .iter()
        .map(|key| format!("${key}: ID!"))
        .collect::<Vec<_>>()
        .join(", ");
    let nodes = keys
        .iter()
        .map(|key| format!("{key}: node(id: ${key}) {{ ...SeriesList }}"))
        .collect::<Vec<_>>()
        .join(" ");
    let _ = SERIES_LIST_ITEM_FRAGMENT;
    format!("query({definitions}) {{ {nodes} }}\n{SERIES_LIST_FRAGMENT}")
}

#[derive(Serialize)]
struct GraphQlRequest<'a, V: Serialize> {
    query: &'a str,
    variables: V,
}

#[derive(Serialize)]
pub(crate) struct SearchVariables<'a> {
    pub keyword: &'a str,
}

#[derive(Serialize)]
pub(crate) struct SeriesVariables<'a> {
    pub id: &'a str,
}

pub(crate) struct OrderedVars<'a>(pub &'a [(String, String)]);

impl Serialize for OrderedVars<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in self.0 {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

pub(crate) fn graphql_body<V: Serialize>(
    query: &str,
    variables: V,
) -> Result<Vec<u8>, SourceError> {
    serde_json::to_vec(&GraphQlRequest { query, variables })
        .map_err(|error| SourceError::Other(format!("serialize graphql request: {error}")))
}

#[derive(Deserialize)]
struct GraphQlEnvelope<T> {
    data: Option<T>,
    errors: Option<Vec<GraphQlError>>,
}

#[derive(Deserialize)]
struct GraphQlError {
    message: String,
}

pub(crate) fn graphql_errors(body: &str) -> Option<String> {
    let envelope: GraphQlEnvelope<serde_json::Value> = serde_json::from_str(body).ok()?;
    let errors = envelope.errors?;
    if errors.is_empty() {
        return None;
    }
    Some(
        errors
            .into_iter()
            .map(|error| error.message)
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

pub(crate) fn parse_graphql<T: DeserializeOwned>(body: &str) -> Result<T, SourceError> {
    let envelope: GraphQlEnvelope<T> = serde_json::from_str(body)
        .map_err(|error| SourceError::Other(format!("parse graphql response: {error}")))?;
    if let Some(errors) = envelope.errors
        && !errors.is_empty()
    {
        let message = errors
            .into_iter()
            .map(|error| error.message)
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

    #[test]
    fn series_list_query_formats_single_and_multiple_keys() {
        let single = series_list_query(&["id0".to_owned()]);
        assert!(single.starts_with(
            "query($id0: ID!) { id0: node(id: $id0) { ...SeriesList } }\nfragment SeriesList on Node {"
        ));

        let multi = series_list_query(&["id0".to_owned(), "id1".to_owned()]);
        assert!(multi.starts_with(
            "query($id0: ID!, $id1: ID!) { id0: node(id: $id0) { ...SeriesList } id1: node(id: $id1) { ...SeriesList } }\n"
        ));
    }

    #[test]
    fn ordered_vars_preserves_insertion_order() {
        let pairs = vec![
            ("id0".to_owned(), "a".to_owned()),
            ("id10".to_owned(), "b".to_owned()),
            ("id2".to_owned(), "c".to_owned()),
        ];
        let body = String::from_utf8(graphql_body("q", OrderedVars(&pairs)).unwrap()).unwrap();
        assert_eq!(
            body,
            r#"{"query":"q","variables":{"id0":"a","id10":"b","id2":"c"}}"#
        );
    }

    #[test]
    fn parse_graphql_surfaces_errors_and_missing_data() {
        let err = parse_graphql::<serde_json::Value>(
            r#"{"errors":[{"message":"first"},{"message":"second"}]}"#,
        )
        .unwrap_err();
        assert_eq!(err.to_string(), "first\nsecond");

        let missing = parse_graphql::<serde_json::Value>(r"{}").unwrap_err();
        assert_eq!(
            missing.to_string(),
            "GraphQL response is missing the 'data' field"
        );
    }
}
