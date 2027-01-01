use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct ComicsResponse {
    #[serde(default)]
    pub response: Vec<ComicData>,
}

#[derive(Deserialize)]
pub(crate) struct ComicData {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub slug: String,
    #[serde(default, rename = "urlImg")]
    pub url_img: Option<String>,
    #[serde(default, rename = "alternativeName")]
    pub alternative_name: Option<String>,
    #[serde(default, rename = "state_id")]
    pub state_id: Option<i32>,
    #[serde(default)]
    pub origins: Vec<OriginItem>,
    #[serde(default)]
    pub genders: Vec<GenderItem>,
    #[serde(default)]
    pub trending: Option<Trending>,
    #[serde(default, rename = "actualizacionCap")]
    pub actualizacion_cap: Option<String>,
    #[serde(default, rename = "averageRating")]
    pub average_rating: Option<f64>,
}

impl ComicData {
    pub(crate) fn contains_query(&self, query: &str) -> bool {
        contains_ignore_case(&self.name, query)
            || self
                .alternative_name
                .as_deref()
                .is_some_and(|name| contains_ignore_case(name, query))
    }

    pub(crate) fn genre_names(&self) -> Vec<String> {
        self.genders
            .iter()
            .filter_map(|item| item.gender.as_ref())
            .filter_map(|named| named.name.as_deref())
            .map(str::to_lowercase)
            .collect()
    }

    pub(crate) fn origin_names(&self) -> Vec<&str> {
        self.origins
            .iter()
            .filter_map(|item| item.origin.as_ref())
            .filter_map(|named| named.name.as_deref())
            .collect()
    }

    pub(crate) fn views(&self) -> i64 {
        self.trending
            .as_ref()
            .map_or(0, |trending| trending.visitas)
    }
}

fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

#[derive(Deserialize)]
pub(crate) struct OriginItem {
    #[serde(default)]
    pub origin: Option<Named>,
}

#[derive(Deserialize)]
pub(crate) struct GenderItem {
    #[serde(default)]
    pub gender: Option<Named>,
}

#[derive(Deserialize)]
pub(crate) struct Named {
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Trending {
    #[serde(default)]
    pub visitas: i64,
}

#[derive(Deserialize)]
pub(crate) struct ProjectDetailsResponse {
    pub response: ProjectDetails,
}

#[derive(Deserialize)]
pub(crate) struct ProjectDetails {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub sinopsis: Option<String>,
    #[serde(default)]
    pub slug: String,
    #[serde(default, rename = "alternativeName")]
    pub alternative_name: Option<String>,
    #[serde(default, rename = "urlImg")]
    pub url_img: Option<String>,
    #[serde(default)]
    pub banner: Option<String>,
    #[serde(default, rename = "averageRating")]
    pub average_rating: Option<f64>,
    #[serde(default, rename = "ratingCount")]
    pub rating_count: Option<i32>,
    #[serde(default)]
    pub trending: Option<Trending>,
    #[serde(default)]
    pub state: Option<ProjectState>,
    #[serde(default)]
    pub genders: Vec<GenderItem>,
    #[serde(default)]
    pub origins: Vec<OriginItem>,
    #[serde(default)]
    pub autors: Vec<Named>,
    #[serde(default)]
    pub artists: Vec<Named>,
    #[serde(default, rename = "lastChapters")]
    pub last_chapters: Vec<Chapter>,
}

impl ProjectDetails {
    pub(crate) fn genre_names(&self) -> Vec<&str> {
        let origins = self
            .origins
            .iter()
            .filter_map(|item| item.origin.as_ref())
            .filter_map(|named| named.name.as_deref());
        let genders = self
            .genders
            .iter()
            .filter_map(|item| item.gender.as_ref())
            .filter_map(|named| named.name.as_deref());
        let mut names: Vec<&str> = Vec::new();
        for name in origins.chain(genders) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }
}

#[derive(Deserialize)]
pub(crate) struct ProjectState {
    #[serde(default)]
    pub estado: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    #[serde(default)]
    pub num: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub portada: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ReaderDto {
    #[serde(default)]
    pub pages: Option<PagesDto>,
}

#[derive(Deserialize)]
pub(crate) struct PagesDto {
    #[serde(rename = "urlImg")]
    pub url_img: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comics_tolerate_missing_optional_fields() {
        let comic: ComicData = serde_json::from_str(r#"{"name":"A","slug":"a"}"#).unwrap();
        assert_eq!(comic.slug, "a");
        assert_eq!(comic.views(), 0);
        assert_eq!(comic.state_id, None);
        assert_eq!(comic.average_rating, None);
    }

    #[test]
    fn queries_match_name_and_alternative_name() {
        let comic: ComicData = serde_json::from_str(
            r#"{"name":"Ama a tu prójimo","slug":"a","alternativeName":"Love thy neighbour"}"#,
        )
        .unwrap();
        assert!(comic.contains_query("prójimo"));
        assert!(comic.contains_query("LOVE"));
        assert!(!comic.contains_query("zzz"));
    }

    #[test]
    fn genre_names_skip_entries_without_a_name() {
        let comic: ComicData = serde_json::from_str(
            r#"{"name":"A","slug":"a","genders":[{"gender":{"name":"Drama"}},{}]}"#,
        )
        .unwrap();
        assert_eq!(comic.genre_names(), vec!["drama"]);
    }
}
