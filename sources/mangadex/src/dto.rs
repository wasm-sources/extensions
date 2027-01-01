use std::collections::HashMap;
use std::fmt;

use serde::Deserialize;
use serde::de::{Deserializer, MapAccess, SeqAccess, Visitor};

pub(crate) const MANGA: &str = "manga";
pub(crate) const COVER_ART: &str = "cover_art";
pub(crate) const SCANLATION_GROUP: &str = "scanlation_group";
pub(crate) const USER: &str = "user";
pub(crate) const AUTHOR: &str = "author";
pub(crate) const ARTIST: &str = "artist";

#[derive(Deserialize)]
pub(crate) struct PagedDto<T> {
    pub data: Vec<T>,
    pub limit: i32,
    pub offset: i32,
    pub total: i32,
}

impl<T> PagedDto<T> {
    #[must_use]
    pub(crate) const fn has_next_page(&self) -> bool {
        self.limit + self.offset < self.total
    }
}

#[derive(Deserialize)]
pub(crate) struct DataDto<T> {
    pub data: T,
}

#[derive(Deserialize)]
pub(crate) struct RelationshipDto {
    pub id: String,
    #[serde(rename = "type")]
    pub rel_type: String,
    #[serde(default)]
    pub attributes: Option<RelationshipAttributesDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RelationshipAttributesDto {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub file_name: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    pub id: String,
    pub attributes: MangaAttributesDto,
    pub relationships: Vec<RelationshipDto>,
}

impl MangaDto {
    #[must_use]
    pub(crate) fn cover_file_name(&self) -> Option<&str> {
        self.relationships
            .iter()
            .find(|rel| rel.rel_type == COVER_ART)
            .and_then(|rel| rel.attributes.as_ref())
            .and_then(|attr| attr.file_name.as_deref())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaAttributesDto {
    #[serde(default)]
    pub available_translated_languages: Vec<Option<String>>,
    pub year: Option<i32>,
    pub links: Option<LocalizedString>,
    pub title: LocalizedString,
    pub alt_titles: Vec<LocalizedString>,
    pub description: LocalizedString,
    pub original_language: String,
    #[serde(default)]
    pub last_volume: Option<String>,
    #[serde(default)]
    pub last_chapter: Option<String>,
    pub content_rating: String,
    #[serde(default)]
    pub publication_demographic: Option<String>,
    pub status: String,
    pub tags: Vec<TagDto>,
}

#[derive(Deserialize)]
pub(crate) struct StatisticsResponse {
    pub statistics: HashMap<String, Statistics>,
}
#[derive(Deserialize)]
pub(crate) struct Statistics {
    pub follows: i64,
    pub rating: Rating,
}
#[derive(Deserialize)]
pub(crate) struct Rating {
    pub bayesian: f64,
    pub distribution: HashMap<String, i32>,
}

#[derive(Deserialize)]
pub(crate) struct TagDto {
    pub id: String,
    pub attributes: TagAttributesDto,
}

#[derive(Deserialize)]
pub(crate) struct TagAttributesDto {
    pub group: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    pub id: String,
    pub attributes: ChapterAttributesDto,
    pub relationships: Vec<RelationshipDto>,
}

impl ChapterDto {
    #[must_use]
    pub(crate) fn manga_id(&self) -> Option<&str> {
        self.relationships
            .iter()
            .find(|rel| rel.rel_type == MANGA)
            .map(|rel| rel.id.as_str())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterAttributesDto {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub volume: Option<String>,
    #[serde(default)]
    pub chapter: Option<String>,
    pub translated_language: String,
    pub pages: i32,
    pub publish_at: String,
    pub updated_at: String,
    pub readable_at: String,
    #[serde(default)]
    pub external_url: Option<String>,
    #[serde(default)]
    pub is_unavailable: bool,
}

impl ChapterAttributesDto {
    #[must_use]
    pub(crate) fn is_invalid(&self) -> bool {
        self.external_url.is_some()
            && (self.pages == 0 || (self.pages == 1 && self.updated_at != self.readable_at))
    }
}

#[derive(Deserialize)]
pub(crate) struct CoverDto {
    pub attributes: CoverAttributesDto,
    pub relationships: Vec<RelationshipDto>,
}

impl CoverDto {
    #[must_use]
    pub(crate) fn manga_id(&self) -> Option<&str> {
        self.relationships
            .iter()
            .find(|rel| rel.rel_type == MANGA)
            .map(|rel| rel.id.as_str())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CoverAttributesDto {
    pub file_name: String,
    #[serde(default)]
    pub locale: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct AuthorDto {
    pub id: String,
    pub attributes: RelationshipAttributesDto,
}

#[derive(Deserialize)]
pub(crate) struct CustomListDto {
    pub relationships: Vec<RelationshipDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AtHomeDto {
    pub base_url: String,
    pub chapter: AtHomeChapterDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AtHomeChapterDto {
    pub hash: String,
    pub data: Vec<String>,
    pub data_saver: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct AggregateDto {
    #[serde(deserialize_with = "deserialize_object_or_array")]
    pub volumes: HashMap<String, AggregateVolumeDto>,
}

#[derive(Deserialize)]
pub(crate) struct AggregateVolumeDto {
    #[serde(deserialize_with = "deserialize_object_or_array")]
    pub chapters: HashMap<String, AggregateChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct AggregateChapterDto {
    pub chapter: String,
}

#[derive(Default)]
pub(crate) struct LocalizedString(pub Vec<(String, String)>);

impl LocalizedString {
    #[must_use]
    pub(crate) fn get(&self, lang: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(key, _)| key == lang)
            .map(|(_, value)| value.as_str())
    }

    #[must_use]
    pub(crate) fn first_value(&self) -> Option<&str> {
        self.0.first().map(|(_, value)| value.as_str())
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|(_, value)| value.as_str())
    }
}

impl<'de> Deserialize<'de> for LocalizedString {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct LocalizedVisitor;

        impl<'de> Visitor<'de> for LocalizedVisitor {
            type Value = LocalizedString;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a map or array of strings")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, String>()? {
                    entries.push((key, value));
                }
                Ok(LocalizedString(entries))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut entries = Vec::new();
                let mut index = 0usize;
                while let Some(value) = seq.next_element::<String>()? {
                    entries.push((index.to_string(), value));
                    index += 1;
                }
                Ok(LocalizedString(entries))
            }
        }

        deserializer.deserialize_any(LocalizedVisitor)
    }
}

fn deserialize_object_or_array<'de, D, V>(deserializer: D) -> Result<HashMap<String, V>, D::Error>
where
    D: Deserializer<'de>,
    V: Deserialize<'de>,
{
    struct MapOrArrayVisitor<V>(std::marker::PhantomData<V>);

    impl<'de, V: Deserialize<'de>> Visitor<'de> for MapOrArrayVisitor<V> {
        type Value = HashMap<String, V>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a map or array")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut out = HashMap::new();
            while let Some((key, value)) = map.next_entry::<String, V>()? {
                out.insert(key, value);
            }
            Ok(out)
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut out = HashMap::new();
            let mut index = 0usize;
            while let Some(value) = seq.next_element::<V>()? {
                out.insert(index.to_string(), value);
                index += 1;
            }
            Ok(out)
        }
    }

    deserializer.deserialize_any(MapOrArrayVisitor(std::marker::PhantomData))
}
