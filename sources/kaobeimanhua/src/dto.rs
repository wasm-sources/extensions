use ext_common::api::SourceError;
use ext_common::api::{MangasPage, SChapter, SManga};
use regex::Regex;
use std::sync::LazyLock;

use crate::date::parse_iso_local_date;
use crate::markdown::MarkdownDescription;

const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const UNKNOWN: i32 = 0;

static COVER_SIZE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\.\d+x\d+\.\w+$").ok());

#[derive(serde::Deserialize)]
pub(crate) struct ResponseDto<T> {
    pub code: i32,
    pub message: String,
    pub results: T,
}

#[derive(serde::Deserialize)]
pub(crate) struct ComicListDto {
    list: Vec<ComicDto>,
    total: i64,
    offset: i64,
}

impl ComicListDto {
    pub(crate) fn into_mangas_page(self) -> MangasPage {
        let count = i64::try_from(self.list.len()).unwrap_or(i64::MAX);
        let has_next_page = self.offset + count < self.total;
        MangasPage {
            mangas: self.list.iter().map(ComicDto::to_smanga).collect(),
            has_next_page,
        }
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct ComicDetailsDto {
    pub comic: ComicDto,
    pub groups: Groups,
}

pub(crate) struct Groups(pub Vec<(String, GroupDto)>);

impl<'de> serde::Deserialize<'de> for Groups {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct GroupsVisitor;

        impl<'de> serde::de::Visitor<'de> for GroupsVisitor {
            type Value = Groups;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a map of group key to group")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry::<String, GroupDto>()? {
                    entries.push(entry);
                }
                Ok(Groups(entries))
            }
        }

        deserializer.deserialize_map(GroupsVisitor)
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct ComicDto {
    name: String,
    path_word: String,
    #[serde(default)]
    cover: Option<String>,
    #[serde(default)]
    alias: Option<String>,
    #[serde(default)]
    author: Vec<TagDto>,
    #[serde(default)]
    theme: Vec<TagDto>,
    #[serde(default)]
    females: Vec<TagDto>,
    #[serde(default)]
    males: Vec<TagDto>,
    #[serde(default)]
    brief: Option<String>,
    #[serde(default)]
    status: Option<ValueDto>,
    #[serde(default)]
    region: Option<ValueDto>,
    #[serde(default)]
    restrict: Option<ValueDto>,
}

impl ComicDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.path_word.clone(),
            title: Some(self.name.clone()),
            thumbnail_url: self.cover.clone(),
            ..SManga::default()
        }
    }

    pub(crate) fn to_smanga_details(&self) -> SManga {
        let join = |names: &mut dyn Iterator<Item = &str>| {
            let joined = names.collect::<Vec<_>>().join(", ");
            if joined.is_empty() {
                None
            } else {
                Some(joined)
            }
        };
        let genre = join(
            &mut self
                .theme
                .iter()
                .chain(&self.females)
                .chain(&self.males)
                .map(|tag| tag.name.as_str()),
        );
        let author = join(&mut self.author.iter().map(|tag| tag.name.as_str()));
        let alt_titles = self
            .alias
            .as_deref()
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|alias| !alias.is_empty() && *alias != self.name)
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let mut description = MarkdownDescription::default();
        description.info(&[
            self.region.as_ref().map(|value| value.display.as_str()),
            self.restrict.as_ref().map(|value| value.display.as_str()),
        ]);
        description.description(self.brief.as_deref());
        description.alt_titles(&alt_titles, "別名");
        SManga {
            url: self.path_word.clone(),
            title: Some(self.name.clone()),
            thumbnail_url: self.cover.as_deref().map(strip_cover_size),
            author,
            genre,
            status: match self.status.as_ref().map(|value| value.value) {
                Some(0) => ONGOING,
                Some(1) => COMPLETED,
                _ => UNKNOWN,
            },
            alt_titles,
            original_language: match self.region.as_ref().map(|r| r.display.as_str()) {
                Some("日本") => Some("ja"),
                Some("韓國" | "韩国") => Some("ko"),
                Some("中國" | "中国") => Some("zh"),
                _ => None,
            }
            .map(str::to_owned),
            description: description.build(),
            ..SManga::default()
        }
    }
}

fn strip_cover_size(cover: &str) -> String {
    COVER_SIZE
        .as_ref()
        .map_or_else(|| cover.to_owned(), |re| re.replace(cover, "").into_owned())
}

#[derive(serde::Deserialize)]
pub(crate) struct TagDto {
    pub name: String,
}

#[derive(serde::Deserialize)]
pub(crate) struct ValueDto {
    value: i32,
    display: String,
}

#[derive(serde::Deserialize)]
pub(crate) struct GroupDto {
    #[serde(rename = "path_word")]
    pub path_word: String,
    pub name: String,
}

#[derive(serde::Deserialize)]
pub(crate) struct ChapterListDto {
    pub list: Vec<ChapterDto>,
    pub total: i64,
}

#[derive(serde::Deserialize)]
pub(crate) struct ChapterDto {
    uuid: String,
    name: String,
    comic_path_word: String,
    #[serde(default)]
    datetime_created: Option<String>,
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self, group: &GroupDto) -> SChapter {
        let name = if group.path_word == "default" {
            self.name.clone()
        } else {
            format!("{}：{}", group.name, self.name)
        };
        SChapter {
            url: format!("{}/{}", self.comic_path_word, self.uuid),
            name,
            date_upload: self
                .datetime_created
                .as_deref()
                .map_or(0, parse_iso_local_date),
            ..SChapter::default()
        }
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct ImageDto {
    pub url: String,
}

pub(crate) fn parse_json<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, SourceError> {
    serde_json::from_str(text).map_err(|error| SourceError::Other(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comic(json: &str) -> ComicDto {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn strips_the_cover_resize_suffix() {
        assert_eq!(
            strip_cover_size("https://x/cover/1651.jpg.328x422.jpg"),
            "https://x/cover/1651.jpg"
        );
        assert_eq!(
            strip_cover_size("https://x/cover/1651.jpg"),
            "https://x/cover/1651.jpg"
        );
    }

    #[test]
    fn builds_details_without_optional_fields() {
        let manga = comic(r#"{"name":"N","path_word":"p"}"#).to_smanga_details();
        assert_eq!(manga.status, 0);
        assert_eq!(manga.description, None);
        assert_eq!(manga.author, None);
        assert_eq!(manga.genre, None);
    }

    #[test]
    fn maps_the_status_value() {
        let ongoing = comic(r#"{"name":"N","path_word":"p","status":{"value":0,"display":"x"}}"#);
        let completed = comic(r#"{"name":"N","path_word":"p","status":{"value":1,"display":"x"}}"#);
        assert_eq!(ongoing.to_smanga_details().status, 1);
        assert_eq!(completed.to_smanga_details().status, 2);
    }
}
