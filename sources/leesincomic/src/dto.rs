use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct ComicsResponse {
    #[serde(default)]
    pub comics: Vec<CatalogComic>,
}

#[derive(Deserialize)]
pub(crate) struct ComicResponse {
    pub comic: Comic,
}

#[derive(Deserialize)]
pub(crate) struct ChapterResponse {
    pub chapter: ChapterImages,
}

#[derive(Deserialize)]
pub(crate) struct CatalogComic {
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default, rename = "cover_image")]
    pub cover_image: Option<String>,
    #[serde(default, rename = "other_names")]
    pub other_names: Option<String>,
    #[serde(default, rename = "updated_at")]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub views: i64,
    #[serde(default)]
    pub likes: i64,
    #[serde(default)]
    pub rating: f64,
}

#[derive(Deserialize)]
pub(crate) struct Comic {
    pub banner_image: Option<String>,
    pub team_name: Option<String>,
    pub views: Option<i64>,
    pub likes: Option<i64>,
    pub follows: Option<i64>,
    pub rating: Option<f64>,
    pub rating_count: Option<i32>,
    pub is_18_plus: Option<i32>,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default, rename = "cover_image")]
    pub cover_image: Option<String>,
    #[serde(default, rename = "other_names")]
    pub other_names: Option<String>,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub chapters: Vec<Chapter>,
}

impl Comic {
    pub(crate) fn alt_titles(&self) -> Vec<String> {
        parse_alt_titles(self.other_names.as_deref())
    }
}

fn parse_alt_titles(other_names: Option<&str>) -> Vec<String> {
    other_names
        .filter(|names| names.starts_with('['))
        .and_then(|names| serde_json::from_str::<Vec<String>>(names).ok())
        .unwrap_or_default()
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    pub views: Option<i64>,
    #[serde(rename = "teamName")]
    pub team_name_camel: Option<String>,
    pub team_name: Option<String>,
    #[serde(default, rename = "chapter_number")]
    pub number_snake: Option<f64>,
    #[serde(default, rename = "chapterNumber")]
    pub number_camel: Option<f64>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default, rename = "createdAt")]
    pub created_at_camel: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default, rename = "updatedAt")]
    pub updated_at_camel: Option<String>,
}

impl Chapter {
    pub(crate) fn number(&self) -> Option<f64> {
        self.number_snake.or(self.number_camel)
    }

    pub(crate) fn created(&self) -> Option<&str> {
        self.created_at
            .as_deref()
            .or(self.created_at_camel.as_deref())
    }

    pub(crate) fn updated(&self) -> Option<&str> {
        self.updated_at
            .as_deref()
            .or(self.updated_at_camel.as_deref())
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterImages {
    #[serde(default)]
    pub images: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_comics_tolerate_missing_fields() {
        let comic: CatalogComic =
            serde_json::from_str(r#"{"slug":"a","title":"A","views":3}"#).unwrap();
        assert_eq!(comic.slug, "a");
        assert_eq!(comic.views, 3);
        assert_eq!(comic.likes, 0);
        assert_eq!(comic.genres.len(), 0);
        assert_eq!(comic.cover_image, None);
    }

    #[test]
    fn chapters_accept_either_number_spelling() {
        let snake: Chapter = serde_json::from_str(r#"{"chapter_number":17.1}"#).unwrap();
        let camel: Chapter = serde_json::from_str(r#"{"chapterNumber":17.1}"#).unwrap();
        assert_eq!(snake.number(), Some(17.1));
        assert_eq!(camel.number(), Some(17.1));
    }

    #[test]
    fn chapters_tolerate_both_spellings_at_once() {
        let chapter: Chapter = serde_json::from_str(
            r#"{"chapter_number":17.1,"chapterNumber":17.1,"created_at":"14/11/2025","createdAt":"14/11/2025"}"#,
        )
        .unwrap();
        assert_eq!(chapter.number(), Some(17.1));
        assert_eq!(chapter.created(), Some("14/11/2025"));
    }

    #[test]
    fn alt_titles_need_a_json_array() {
        let comic: Comic =
            serde_json::from_str(r#"{"slug":"a","title":"A","other_names":"[\"One\",\"Two\"]"}"#)
                .unwrap();
        assert_eq!(comic.alt_titles(), vec!["One".to_owned(), "Two".to_owned()]);
        let plain: Comic =
            serde_json::from_str(r#"{"slug":"a","title":"A","other_names":"One"}"#).unwrap();
        assert_eq!(plain.alt_titles().len(), 0);
    }
}
