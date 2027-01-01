use std::fmt;
use std::marker::PhantomData;

use chrono::DateTime;
use ext_common::api::{SChapter, SManga, SourceError};
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};
use url::Url;

pub(crate) struct OrderedMap<V>(pub Vec<(String, V)>);

impl<'de, V: Deserialize<'de>> Deserialize<'de> for OrderedMap<V> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OrderedMapVisitor<V>(PhantomData<V>);

        impl<'de, V: Deserialize<'de>> Visitor<'de> for OrderedMapVisitor<V> {
            type Value = OrderedMap<V>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON object")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut access: M) -> Result<Self::Value, M::Error> {
                let mut entries = Vec::with_capacity(access.size_hint().unwrap_or(0));
                while let Some((key, value)) = access.next_entry()? {
                    entries.push((key, value));
                }
                Ok(OrderedMap(entries))
            }
        }

        deserializer.deserialize_map(OrderedMapVisitor(PhantomData))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchResponse {
    pub search_series: SeriesConnection,
}

#[derive(Deserialize)]
pub(crate) struct SeriesListNode {
    pub series: SeriesConnection,
}

#[derive(Deserialize)]
pub(crate) struct SeriesConnection {
    pub edges: Vec<SeriesEdge>,
}

#[derive(Deserialize)]
pub(crate) struct SeriesEdge {
    pub node: SeriesListItem,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeriesListItem {
    pub database_id: String,
    title: String,
    thumbnail_uri: Option<String>,
    first_episode: Option<Permalink>,
    first_volume: Option<Permalink>,
    latest_episode: Option<LatestEpisode>,
    latest_volume: Option<LatestVolume>,
    pub like_count: i32,
}

impl SeriesListItem {
    #[must_use]
    pub(crate) fn latest_published_at(&self) -> i64 {
        parse_iso_instant(
            self.latest_episode
                .as_ref()
                .and_then(|episode| episode.published_at.as_deref()),
        )
    }

    #[must_use]
    pub(crate) const fn is_volume_only(&self) -> bool {
        self.first_episode.is_none()
    }

    pub(crate) fn to_s_manga(&self) -> Result<Option<SManga>, SourceError> {
        let Some(permalink) = self
            .first_episode
            .as_ref()
            .or(self.first_volume.as_ref())
            .map(|entry| entry.permalink.as_str())
        else {
            return Ok(None);
        };
        let path = encoded_path(permalink)?;
        let thumbnail_url = self.thumbnail_uri.clone().or_else(|| {
            self.latest_volume
                .as_ref()
                .and_then(|volume| volume.thumbnail_uri.clone())
        });
        let mut memo = Map::new();
        memo.insert("path".to_owned(), Value::String(path));
        Ok(Some(SManga {
            url: self.database_id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url,
            memo,
            ..SManga::default()
        }))
    }
}

#[derive(Deserialize)]
pub(crate) struct Permalink {
    pub permalink: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LatestEpisode {
    pub published_at: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LatestVolume {
    pub thumbnail_uri: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct SeriesResponse {
    pub series: SeriesDetails,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeriesDetails {
    database_id: String,
    title: String,
    author: Option<Author>,
    description: Option<String>,
    thumbnail_uri: Option<String>,
    first_episode: Option<Permalink>,
    first_volume: Option<Permalink>,
    latest_volume: Option<LatestVolume>,
    pub episodes: TotalCount,
    pub volumes: TotalCount,
}

impl SeriesDetails {
    pub(crate) fn to_s_manga(&self) -> Result<SManga, SourceError> {
        let permalink = self
            .first_episode
            .as_ref()
            .or(self.first_volume.as_ref())
            .map(|entry| entry.permalink.as_str())
            .ok_or_else(|| SourceError::Other("missing series permalink".to_owned()))?;
        let path = encoded_path(permalink)?;
        let thumbnail_url = self.thumbnail_uri.clone().or_else(|| {
            self.latest_volume
                .as_ref()
                .and_then(|volume| volume.thumbnail_uri.clone())
        });
        let mut memo = Map::new();
        memo.insert("path".to_owned(), Value::String(path));
        Ok(SManga {
            url: self.database_id.clone(),
            title: Some(self.title.clone()),
            author: self.author.as_ref().map(|author| author.name.clone()),
            description: self.description.clone(),
            thumbnail_url,
            initialized: true,
            memo,
            ..SManga::default()
        })
    }
}

#[derive(Deserialize)]
pub(crate) struct Author {
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TotalCount {
    pub total_count: usize,
}

#[derive(Deserialize)]
pub(crate) struct ReadableProduct {
    #[serde(rename = "readable_product_id")]
    pub id: String,
    title: String,
    display_open_at: Option<String>,
    viewer_uri: String,
    pub thumbnail_uri: Option<String>,
    pub purchase_info: PurchaseInfo,
    pub status: Option<Value>,
}

impl ReadableProduct {
    #[must_use]
    pub(crate) const fn is_locked(&self) -> bool {
        !self.purchase_info.can_read && !self.purchase_info.unavailable
    }

    pub(crate) fn to_s_chapter(&self, is_unavailable: bool) -> Result<SChapter, SourceError> {
        self.to_s_chapter_with_prefix(is_unavailable, None)
    }

    pub(crate) fn to_s_chapter_with_prefix(
        &self,
        is_unavailable: bool,
        title_prefix: Option<&str>,
    ) -> Result<SChapter, SourceError> {
        let kind = first_path_segment(&self.viewer_uri)?;
        let prefix = if is_unavailable {
            "🔒 "
        } else if self.is_locked() {
            "💴 "
        } else {
            ""
        };
        let volume_prefix = if kind == "volume" { "(Volume) " } else { "" };
        let title = title_prefix.map_or(self.title.as_str(), |p| {
            self.title
                .strip_prefix(p)
                .map_or(self.title.as_str(), str::trim)
        });
        let url = self.id.clone();
        let mut memo = Map::new();
        memo.insert("type".to_owned(), Value::String(kind));
        Ok(SChapter {
            url,
            name: format!("{prefix}{volume_prefix}{title}"),
            date_upload: parse_iso_instant(self.display_open_at.as_deref()),
            memo,
            ..SChapter::default()
        })
    }
}

#[derive(Deserialize)]
pub(crate) struct PurchaseInfo {
    pub can_read: bool,
    pub unavailable: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ViewerDto {
    pub readable_product: ViewerReadableProduct,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ViewerReadableProduct {
    pub page_structure: Option<PageStructure>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageStructure {
    pub pages: Vec<PageDto>,
    pub cho_ju_giga: String,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    pub src: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
}

fn encoded_path(raw_url: &str) -> Result<String, SourceError> {
    let parsed = Url::parse(raw_url)
        .map_err(|error| SourceError::Other(format!("invalid url {raw_url}: {error}")))?;
    Ok(parsed.path().to_owned())
}

fn first_path_segment(raw_url: &str) -> Result<String, SourceError> {
    let parsed = Url::parse(raw_url)
        .map_err(|error| SourceError::Other(format!("invalid url {raw_url}: {error}")))?;
    let segment = parsed
        .path_segments()
        .and_then(|mut segments| segments.next())
        .unwrap_or_default();
    Ok(segment.to_owned())
}

#[must_use]
pub(crate) fn parse_iso_instant(date: Option<&str>) -> i64 {
    let Some(raw) = date else {
        return 0;
    };
    DateTime::parse_from_rfc3339(raw).map_or(0, |dt| dt.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_iso_instant_parses_rfc3339_and_falls_back_to_zero() {
        assert_eq!(
            parse_iso_instant(Some("2026-10-30T03:00:00+09:00")),
            1_793_296_800_000
        );
        assert_eq!(
            parse_iso_instant(Some("2026-10-30T00:00:00Z")),
            1_793_318_400_000
        );
        assert_eq!(parse_iso_instant(None), 0);
        assert_eq!(parse_iso_instant(Some("not-a-date")), 0);
    }

    #[test]
    fn ordered_map_preserves_json_key_order() {
        let map: OrderedMap<i32> = serde_json::from_str(r#"{"id0":1,"id10":2,"id2":3}"#).unwrap();
        let keys: Vec<&str> = map.0.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, vec!["id0", "id10", "id2"]);
    }
}
