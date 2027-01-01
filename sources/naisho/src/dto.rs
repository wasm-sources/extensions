use std::collections::BTreeMap;

use ext_common::api::SManga;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Serialize)]
pub(crate) struct UpdateBody<'a> {
    #[serde(rename = "_token")]
    token: &'a str,
    components: Vec<ComponentUpdate<'a>>,
}

#[derive(Serialize)]
struct ComponentUpdate<'a> {
    snapshot: &'a str,
    updates: BTreeMap<String, String>,
    calls: Vec<Call<'a>>,
}

#[derive(Serialize)]
struct Call<'a> {
    method: &'a str,
    params: Vec<&'a str>,
    metadata: Metadata<'a>,
}

#[derive(Serialize)]
struct Metadata<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    island: Option<Island<'a>>,
}

#[derive(Serialize)]
struct Island<'a> {
    name: &'a str,
    mode: &'a str,
}

pub(crate) enum CallKind<'a> {
    Grid {
        method: &'a str,
        params: Vec<&'a str>,
    },
    Island(&'a str),
}

pub(crate) fn update_body(
    token: &str,
    snapshot: &str,
    call: CallKind<'_>,
) -> Result<Vec<u8>, serde_json::Error> {
    let (method, params, metadata) = match call {
        CallKind::Grid { method, params } => (method, params, Metadata { island: None }),
        CallKind::Island(island) => (
            "__lazyLoadIsland",
            Vec::new(),
            Metadata {
                island: Some(Island {
                    name: island,
                    mode: "morph",
                }),
            },
        ),
    };
    serde_json::to_vec(&UpdateBody {
        token,
        components: vec![ComponentUpdate {
            snapshot,
            updates: BTreeMap::new(),
            calls: vec![Call {
                method,
                params,
                metadata,
            }],
        }],
    })
}

#[derive(Deserialize)]
pub(crate) struct UpdateResult {
    pub components: Vec<ComponentResult>,
}

#[derive(Deserialize)]
pub(crate) struct ComponentResult {
    pub snapshot: String,
    pub effects: Effects,
}

#[derive(Deserialize)]
pub(crate) struct Effects {
    #[serde(default)]
    pub dispatches: Vec<Dispatch>,
    #[serde(default, rename = "islandFragments")]
    pub island_fragments: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct Dispatch {
    pub name: String,
    pub params: Value,
}

#[derive(Deserialize)]
struct Posts {
    items: Vec<Post>,
}

#[derive(Deserialize)]
struct Toast {
    message: String,
}

#[derive(Deserialize)]
pub(crate) struct Post {
    slug: String,
    name: String,
    cover: Option<String>,
}

pub(crate) fn posts_of(dispatch: &Dispatch) -> Result<Vec<Post>, serde_json::Error> {
    serde_json::from_value::<Posts>(dispatch.params.clone()).map(|posts| posts.items)
}

pub(crate) fn toast_of(dispatch: &Dispatch) -> Result<String, serde_json::Error> {
    serde_json::from_value::<Toast>(dispatch.params.clone()).map(|toast| toast.message)
}

impl Post {
    pub(crate) fn into_manga(self) -> SManga {
        SManga {
            url: format!("/g/{}", self.slug),
            title: Some(self.name),
            thumbnail_url: self.cover,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct GridSnapshot {
    data: GridData,
}

#[derive(Deserialize)]
struct GridData {
    #[serde(rename = "hasMore")]
    has_more: bool,
}

pub(crate) fn snapshot_has_more(snapshot: &str) -> Result<bool, serde_json::Error> {
    serde_json::from_str::<GridSnapshot>(snapshot).map(|snapshot| snapshot.data.has_more)
}

#[derive(Deserialize)]
struct PageSnapshot {
    memo: Memo,
}

#[derive(Deserialize)]
struct Memo {
    islands: Vec<IslandName>,
}

#[derive(Deserialize)]
struct IslandName {
    name: String,
}

pub(crate) fn first_island(snapshot: &str) -> Result<String, serde_json::Error> {
    let snapshot = serde_json::from_str::<PageSnapshot>(snapshot)?;
    snapshot
        .memo
        .islands
        .into_iter()
        .next()
        .map(|island| island.name)
        .ok_or_else(|| serde::de::Error::custom("snapshot has no island"))
}

#[derive(Deserialize)]
pub(crate) struct Page {
    pub src: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grid_call_carries_no_island() {
        let body = update_body(
            "token",
            "{\"data\":{}}",
            CallKind::Grid {
                method: "loadMore",
                params: Vec::new(),
            },
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(body).unwrap(),
            r#"{"_token":"token","components":[{"snapshot":"{\"data\":{}}","updates":{},"calls":[{"method":"loadMore","params":[],"metadata":{}}]}]}"#
        );
    }

    #[test]
    fn an_island_call_names_the_island_and_the_mode() {
        let body = update_body("token", "snap", CallKind::Island("abc")).unwrap();
        assert_eq!(
            String::from_utf8(body).unwrap(),
            r#"{"_token":"token","components":[{"snapshot":"snap","updates":{},"calls":[{"method":"__lazyLoadIsland","params":[],"metadata":{"island":{"name":"abc","mode":"morph"}}}]}]}"#
        );
    }

    #[test]
    fn the_first_island_is_read_from_the_page_snapshot() {
        let snapshot = r#"{"data":{},"memo":{"islands":[{"name":"154015a0-1"}]}}"#;
        assert_eq!(first_island(snapshot).ok().as_deref(), Some("154015a0-1"));
    }

    #[test]
    fn has_more_comes_from_the_grid_snapshot() {
        let snapshot = r#"{"data":{"search":"","hasMore":true},"memo":{}}"#;
        assert_eq!(snapshot_has_more(snapshot).ok(), Some(true));
    }
}
