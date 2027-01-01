use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
pub(crate) struct ResultDto<T> {
    pub results: T,
}

#[derive(Deserialize)]
pub(crate) struct PageDto<T> {
    pub data: Vec<T>,
    pub pagination: Pagination,
}

#[derive(Deserialize)]
pub(crate) struct Pagination {
    #[serde(default)]
    current_page: Option<i32>,
    #[serde(default)]
    last_page: Option<i32>,
    #[serde(default)]
    has_more_pages: Option<bool>,
    #[serde(default)]
    pub next: Option<String>,
}

impl Pagination {
    pub(crate) fn has_next_page(&self) -> bool {
        self.has_more_pages.unwrap_or_else(|| {
            self.current_page
                .unwrap_or_default()
                .lt(&self.last_page.unwrap_or_default())
        })
    }
}

#[derive(Deserialize)]
pub(crate) struct Ranking {
    pub comic: ComicItem,
}

#[derive(Deserialize)]
pub(crate) struct ComicItem {
    #[serde(default)]
    id: Option<Value>,
    #[serde(default)]
    title_id: Option<String>,
    name: String,
    #[serde(default)]
    cover_thumbnail_url: Option<String>,
    #[serde(default)]
    author: Option<Vec<Named>>,
    #[serde(default)]
    genre: Option<Vec<Named>>,
    #[serde(default)]
    tag: Option<Vec<Named>>,
}

impl ComicItem {
    fn alias(&self) -> Option<String> {
        self.title_id.clone().or_else(|| match self.id.as_ref()? {
            Value::String(text) => Some(text.clone()),
            Value::Number(number) => Some(number.to_string()),
            Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
        })
    }
}

pub(crate) struct ComicSummary {
    pub url: String,
    pub title: String,
    pub thumbnail: Option<String>,
    pub author: Option<String>,
    pub genre: Option<String>,
}

impl ComicItem {
    pub(crate) fn to_summary(&self) -> Option<ComicSummary> {
        let url = self.alias()?;
        let author = self
            .author
            .as_deref()
            .map(join_names)
            .filter(|value| !value.is_empty());
        let genre = merge_genres(
            self.genre.as_deref().unwrap_or_default(),
            self.tag.as_deref().unwrap_or_default(),
        );
        Some(ComicSummary {
            url,
            title: self.name.clone(),
            thumbnail: self.cover_thumbnail_url.clone(),
            author,
            genre,
        })
    }
}

#[derive(Deserialize)]
pub(crate) struct Named {
    pub name: String,
}

fn join_names(items: &[Named]) -> String {
    items
        .iter()
        .map(|item| item.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn merge_genres(genres: &[Named], tags: &[Named]) -> Option<String> {
    let mut seen: Vec<&str> = Vec::new();
    for item in genres.iter().chain(tags) {
        if !seen.contains(&item.name.as_str()) {
            seen.push(item.name.as_str());
        }
    }
    let joined = seen.join(", ");
    (!joined.is_empty()).then_some(joined)
}

#[derive(Deserialize)]
pub(crate) struct ListDto {
    #[serde(default)]
    pub data: Vec<Named>,
}

#[derive(Deserialize)]
pub(crate) struct Comic {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub cover_image_url: Option<String>,
    #[serde(default)]
    pub copyright: Option<String>,
    pub author: ListDto,
    pub tag: ListDto,
    pub genre: ListDto,
    #[serde(default)]
    pub publisher: Option<Named>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterGroup {
    #[serde(default)]
    pub chapters: Vec<Episode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) struct Episode {
    #[serde(rename = "hash_id")]
    pub hash_id: String,
    pub name: String,
    viewable_type: String,
    is_bought: bool,
}

impl Episode {
    pub(crate) fn is_locked(&self) -> bool {
        self.viewable_type != "free" && !self.is_bought
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) struct Volume {
    #[serde(rename = "hash_id")]
    pub hash_id: String,
    pub name: String,
    viewable_type: String,
    is_bought: bool,
    is_allow_trial: bool,
}

impl Volume {
    pub(crate) fn is_locked(&self) -> bool {
        self.viewable_type != "free" && !self.is_bought
    }

    pub(crate) fn is_trial(&self) -> bool {
        self.is_locked() && self.is_allow_trial
    }
}

#[derive(Deserialize)]
pub(crate) struct Viewer {
    #[serde(rename = "image_paths", default)]
    pub images: Vec<Image>,
}

#[derive(Deserialize)]
pub(crate) struct Image {
    #[serde(rename = "image_path")]
    pub url: String,
}

#[derive(Deserialize)]
pub(crate) struct Error {
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(value: Value) -> ComicItem {
        serde_json::from_value(value).expect("item")
    }

    #[test]
    fn prefers_title_id_when_a_serialization_item_has_both_ids() {
        let parsed = item(json!({"id": "hash", "title_id": "yahang", "name": "夜行"}));
        assert_eq!(
            parsed.to_summary().map(|s| s.url),
            Some("yahang".to_owned())
        );
    }

    #[test]
    fn falls_back_to_the_plain_id_of_ranking_items() {
        let parsed = item(json!({"id": "loversano_p", "name": "x"}));
        assert_eq!(
            parsed.to_summary().map(|s| s.url),
            Some("loversano_p".to_owned())
        );
    }

    #[test]
    fn merges_genres_and_tags_without_duplicates() {
        let a = Named {
            name: "Action".to_owned(),
        };
        let b = Named {
            name: "Drama".to_owned(),
        };
        assert_eq!(
            merge_genres(
                &[a],
                &[
                    b,
                    Named {
                        name: "Action".to_owned()
                    }
                ]
            ),
            Some("Action, Drama".to_owned())
        );
        assert_eq!(merge_genres(&[], &[]), None);
    }

    #[test]
    fn knows_when_a_page_has_a_next_one() {
        let explicit: Pagination = serde_json::from_value(
            json!({"has_more_pages": false, "current_page": 1, "last_page": 3}),
        )
        .expect("pagination");
        assert!(!explicit.has_next_page());
        let derived: Pagination =
            serde_json::from_value(json!({"current_page": 1, "last_page": 2})).expect("pagination");
        assert!(derived.has_next_page());
    }
}
