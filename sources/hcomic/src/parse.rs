use ext_common::api::{SManga, SourceError, UpdateStrategy};
use serde_json::{Map, Value};
use url::form_urlencoded;

use crate::IMG_URL;

pub(crate) struct HManga {
    title: Title,
    num_pages: i64,
    author: String,
    tags: Vec<Tag>,
    timestamp: i64,
    source: String,
    media_id: String,
}

struct Title {
    display: String,
}

struct Tag {
    kind: String,
    name_zh: String,
}

impl HManga {
    fn filter_tags(&self, kind: &str) -> String {
        let suffix = self
            .tags
            .iter()
            .filter(|tag| tag.kind == kind)
            .map(|tag| tag.name_zh.as_str())
            .collect::<Vec<_>>()
            .join("、");
        if suffix.trim().is_empty() {
            return String::new();
        }
        let prefix = match kind {
            "parody" => "原著",
            "character" => "角色",
            "group" => "製作組",
            _ => "",
        };
        format!("**{prefix}：** {suffix}\n")
    }

    fn category(&self) -> String {
        self.tags
            .iter()
            .find(|tag| tag.kind == "category")
            .map_or_else(String::new, |tag| tag.name_zh.clone())
    }

    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        let encoded: String =
            form_urlencoded::byte_serialize(self.title.display.as_bytes()).collect();
        let memo = Map::from_iter([
            (
                "mediaId".to_owned(),
                Value::String(format!("{}/{}", self.source, self.media_id)),
            ),
            ("numPages".to_owned(), Value::from(self.num_pages)),
            (
                "timestamp".to_owned(),
                Value::from(self.timestamp.saturating_mul(1000)),
            ),
            ("category".to_owned(), Value::String(self.category())),
        ]);
        SManga {
            url: format!("/comics/{encoded}/1"),
            artist: None,
            title: Some(self.title.display.clone()),
            author: Some(self.author.clone()),
            description: Some(format!(
                "{}{}{}**页数：** {}",
                self.filter_tags("parody"),
                self.filter_tags("character"),
                self.filter_tags("group"),
                self.num_pages
            )),
            genre: Some(
                self.tags
                    .iter()
                    .filter(|tag| tag.kind == "tag")
                    .map(|tag| tag.name_zh.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            status: 2,
            thumbnail_url: Some(format!("{IMG_URL}/{}/{}", self.source, self.media_id)),
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            memo,
            ..Default::default()
        }
    }
}

pub(crate) fn parse_manga_list(body: &str, page: i32) -> Result<(Vec<HManga>, bool), SourceError> {
    let data = parse_data(body)?;
    let indexes = data
        .first()
        .and_then(Value::as_object)
        .ok_or_else(|| SourceError::Other("missing list indexes".to_owned()))?;
    let pages = indexes
        .get("pages")
        .and_then(Value::as_i64)
        .and_then(|index| usize::try_from(index).ok());
    let comics = data_at(&data, index_of(indexes, "comics")?)?
        .as_array()
        .ok_or_else(|| SourceError::Other("missing comics".to_owned()))?;
    let total_pages = pages.map_or(Ok(1), |index| {
        let pages_object = data_at(&data, index)?
            .as_object()
            .ok_or_else(|| SourceError::Other("missing pages".to_owned()))?;
        int_at(&data, index_of(pages_object, "pages")?)
    })?;
    let mut mangas = Vec::with_capacity(comics.len());
    for comic in comics {
        let index = comic
            .as_i64()
            .and_then(|index| usize::try_from(index).ok())
            .ok_or_else(|| SourceError::Other("invalid comic index".to_owned()))?;
        mangas.push(parse_manga_at(&data, index)?);
    }
    Ok((mangas, i64::from(page) < total_pages))
}

pub(crate) fn parse_manga(body: &str) -> Result<HManga, SourceError> {
    let data = parse_data(body)?;
    parse_manga_at(&data, 1)
}

fn parse_data(body: &str) -> Result<Vec<Value>, SourceError> {
    let root: Value =
        serde_json::from_str(body).map_err(|error| SourceError::Other(error.to_string()))?;
    let nodes = root
        .get("nodes")
        .and_then(Value::as_array)
        .ok_or_else(|| SourceError::Other("missing nodes".to_owned()))?;
    nodes
        .get(1)
        .and_then(|node| node.get("data"))
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| SourceError::Other("missing nodes data".to_owned()))
}

fn parse_manga_at(data: &[Value], structure_index: usize) -> Result<HManga, SourceError> {
    let structure = data_at(data, structure_index)?
        .as_object()
        .ok_or_else(|| SourceError::Other("invalid comic".to_owned()))?;
    let title_index = index_of(structure, "title")?;
    let title_object = data_at(data, title_index)?
        .as_object()
        .ok_or_else(|| SourceError::Other("invalid title".to_owned()))?;
    let title = Title {
        display: string_at(data, index_of(title_object, "display")?)?,
    };
    let tags = data_at(data, index_of(structure, "tags")?)?
        .as_array()
        .ok_or_else(|| SourceError::Other("invalid tags".to_owned()))?
        .iter()
        .map(|tag_index| parse_tag(data, tag_index))
        .collect::<Result<Vec<_>, _>>()?;
    let author = tags
        .iter()
        .filter(|tag| tag.kind == "artist")
        .map(|tag| tag.name_zh.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    Ok(HManga {
        title,
        num_pages: int_at(data, index_of(structure, "num_pages")?)?,
        author,
        tags: tags
            .into_iter()
            .filter(|tag| tag.kind != "artist")
            .collect(),
        timestamp: int_at(data, index_of(structure, "upload_date")?)?,
        source: string_at(data, index_of(structure, "comic_source")?)?,
        media_id: string_at(data, index_of(structure, "media_id")?)?,
    })
}

fn parse_tag(data: &[Value], tag_index: &Value) -> Result<Tag, SourceError> {
    let index = tag_index
        .as_i64()
        .and_then(|index| usize::try_from(index).ok())
        .ok_or_else(|| SourceError::Other("invalid tag index".to_owned()))?;
    let tag = data_at(data, index)?
        .as_object()
        .ok_or_else(|| SourceError::Other("invalid tag".to_owned()))?;
    let name = string_at(data, index_of(tag, "name")?)?;
    let name_zh = match tag.get("name_zh").and_then(Value::as_i64) {
        Some(name_index) => string_at(
            data,
            usize::try_from(name_index).map_err(|error| SourceError::Other(error.to_string()))?,
        )?,
        None => name,
    };
    Ok(Tag {
        kind: string_at(data, index_of(tag, "type")?)?,
        name_zh,
    })
}

fn index_of(object: &Map<String, Value>, key: &str) -> Result<usize, SourceError> {
    object
        .get(key)
        .and_then(Value::as_i64)
        .and_then(|value| usize::try_from(value).ok())
        .ok_or_else(|| SourceError::Other(format!("missing {key}")))
}

fn data_at(data: &[Value], index: usize) -> Result<&Value, SourceError> {
    data.get(index)
        .ok_or_else(|| SourceError::Other(format!("missing node {index}")))
}

fn int_at(data: &[Value], index: usize) -> Result<i64, SourceError> {
    data_at(data, index)?
        .as_i64()
        .ok_or_else(|| SourceError::Other(format!("node {index} is not an integer")))
}

fn string_at(data: &[Value], index: usize) -> Result<String, SourceError> {
    let value = data_at(data, index)?;
    Ok(match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Null | Value::Array(_) | Value::Object(_) => "null".to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document() -> String {
        r#"{"nodes":[null,{"data":[
            {"comics":1,"pages":16},
            [2],
            {"title":3,"media_id":4,"comic_source":5,"tags":8,"num_pages":9,"upload_date":10},
            {"japanese":11,"english":11,"pretty":11,"display":6},
            9,
            "nh",
            "Sample title",
            0,
            [12],
            9,
            9,
            "Japanese title",
            {"id":4,"type":13,"name":14,"name_zh":15},
            "parody",
            "blue archive",
            "ブルーアーカイブ",
            {"pages":17},
            4
        ]}]}"#
            .to_owned()
    }

    #[test]
    fn parses_the_devalue_nodes() {
        let (mangas, has_next) = parse_manga_list(&document(), 1).expect("parsed");
        assert_eq!(mangas.len(), 1);
        assert!(has_next);
        let manga = mangas.first().expect("manga");
        let smanga = manga.to_smanga();
        assert_eq!(smanga.title.as_deref(), Some("Sample title"));
        assert_eq!(smanga.author.as_deref(), Some(""));
        assert_eq!(smanga.genre.as_deref(), Some(""));
        assert_eq!(
            smanga.description.as_deref(),
            Some("**原著：** ブルーアーカイブ\n**页数：** 9")
        );
        assert_eq!(smanga.url, "/comics/Sample+title/1");
        assert_eq!(
            smanga.memo.get("mediaId").and_then(Value::as_str),
            Some("nh/9")
        );
        assert_eq!(
            smanga.memo.get("timestamp").and_then(Value::as_i64),
            Some(9000)
        );
    }

    #[test]
    fn missing_pages_means_a_single_page() {
        let body = r#"{"nodes":[null,{"data":[
            {"comics":1},
            [2],
            {"title":3,"media_id":4,"comic_source":5,"tags":6,"num_pages":7,"upload_date":7},
            {"japanese":8,"english":8,"pretty":8,"display":8},
            1,
            "nh",
            [],
            0,
            "Title"
        ]}]}"#;
        let (mangas, has_next) = parse_manga_list(body, 1).expect("parsed");
        assert_eq!(mangas.len(), 1);
        assert!(!has_next);
    }
}
