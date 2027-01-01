use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct CatalogueDto {
    pub comics: Vec<ComicDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BrowseDto {
    pub comics: Vec<ComicDto>,
    pub has_more: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ComicDto {
    pub slug: String,
    pub title: String,
    pub cover: Option<String>,
    pub status: Option<String>,
    #[serde(default)]
    pub views: i32,
    pub last_updated: Option<String>,
    pub genres: Option<String>,
    pub publisher: Option<String>,
    #[serde(default)]
    pub issue_count: i32,
}

impl ComicDto {
    #[must_use]
    pub(crate) fn url(&self) -> String {
        format!("/comic/{}", self.slug)
    }

    #[must_use]
    pub(crate) fn manga_status(&self) -> i32 {
        match self.status.as_deref().map(str::to_lowercase).as_deref() {
            Some("ongoing") => 1,
            Some("completed") => 2,
            _ => 0,
        }
    }

    #[must_use]
    pub(crate) fn matches(
        &self,
        query: &str,
        publisher_name: Option<&str>,
        status_value: Option<&str>,
        genre: Option<&str>,
        week_start: i64,
    ) -> bool {
        let status_matches = match status_value {
            None => true,
            Some("week") => self.updated_at() >= week_start,
            Some(value) => self
                .status
                .as_deref()
                .unwrap_or_default()
                .to_lowercase()
                .contains(&value.to_lowercase()),
        };
        status_matches
            && searchable(&self.title).contains(&searchable(query))
            && publisher_name.is_none_or(|name| {
                self.publisher
                    .as_deref()
                    .unwrap_or_default()
                    .to_lowercase()
                    .contains(&name.to_lowercase())
            })
            && genre.is_none_or(|genre| {
                self.genres
                    .as_deref()
                    .unwrap_or_default()
                    .split(',')
                    .any(|option| option.trim() == genre)
            })
    }

    #[must_use]
    pub(crate) fn updated_at(&self) -> i64 {
        self.last_updated.as_deref().map_or(0, crate::parse_instant)
    }
}

fn searchable(value: &str) -> String {
    value
        .to_lowercase()
        .chars()
        .filter(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
        .collect()
}

#[derive(Deserialize)]
pub(crate) struct SeriesDto {
    name: String,
    image: Option<String>,
    description: Option<String>,
    #[serde(rename = "author")]
    writer: Option<PersonDto>,
    illustrator: Option<PersonDto>,
    publisher: Option<PersonDto>,
    #[serde(rename = "genre", default)]
    genres: Vec<String>,
}

impl SeriesDto {
    #[must_use]
    pub(crate) fn description(&self) -> Option<String> {
        crate::markdown::description(
            self.description.as_deref(),
            self.publisher.as_ref().map(|person| person.name.as_str()),
        )
    }

    #[must_use]
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub(crate) fn image(&self) -> Option<&str> {
        self.image.as_deref()
    }

    #[must_use]
    pub(crate) fn writer(&self) -> Option<&str> {
        self.writer.as_ref().map(|person| person.name.as_str())
    }

    #[must_use]
    pub(crate) fn illustrator(&self) -> Option<&str> {
        self.illustrator.as_ref().map(|person| person.name.as_str())
    }

    #[must_use]
    pub(crate) fn publisher(&self) -> Option<&str> {
        self.publisher.as_ref().map(|person| person.name.as_str())
    }

    #[must_use]
    pub(crate) fn genres(&self) -> Option<String> {
        (!self.genres.is_empty()).then(|| self.genres.join(", "))
    }
}

#[derive(Deserialize)]
pub(crate) struct PersonDto {
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct IssuesDto {
    pub issues: Vec<IssueDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IssueDto {
    title: String,
    slug: String,
    release_date: Option<String>,
}

impl IssueDto {
    #[must_use]
    pub(crate) fn to_s_chapter(&self, comic_url: &str) -> ext_common::api::SChapter {
        ext_common::api::SChapter {
            url: format!("{comic_url}/{}", self.slug),
            name: self.title.clone(),
            chapter_number: self.slug.parse::<f32>().unwrap_or(-1.0),
            number: self
                .slug
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
                .map(ext_common::metadata::chapter_number_string),
            date_upload: self
                .release_date
                .as_deref()
                .map_or(0, crate::parse_local_date),
            ..ext_common::api::SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct PagesDto {
    pages: Vec<PageDto>,
}

impl PagesDto {
    #[must_use]
    pub(crate) fn to_pages(&self) -> Vec<ext_common::api::Page> {
        self.pages
            .iter()
            .enumerate()
            .map(|(index, page)| ext_common::api::Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.url.clone()),
                music_key: None,
            })
            .collect()
    }
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    url: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comic(title: &str, status: &str, publisher: &str, genres: &str) -> ComicDto {
        ComicDto {
            slug: "slug".to_owned(),
            title: title.to_owned(),
            cover: None,
            status: Some(status.to_owned()),
            views: 1,
            last_updated: Some("2026-10-28T06:19:38.398Z".to_owned()),
            genres: Some(genres.to_owned()),
            publisher: Some(publisher.to_owned()),
            issue_count: 3,
        }
    }

    #[test]
    fn searches_ignore_punctuation_and_case() {
        let item = comic(
            "Sirens: Love Hurts (2026-)",
            "Ongoing",
            "DC Comics",
            "Action, Superhero",
        );
        assert!(item.matches("love hurts", None, None, None, 0));
        assert!(item.matches("SIRENS", None, None, None, 0));
        assert!(!item.matches("batman", None, None, None, 0));
    }

    #[test]
    fn filters_compare_publishers_statuses_and_genres() {
        let item = comic("Batman", "Ongoing", "DC Comics", "Action, Superhero");
        assert!(item.matches("", Some("DC"), None, None, 0));
        assert!(!item.matches("", Some("Marvel"), None, None, 0));
        assert!(item.matches("", None, Some("ongoing"), None, 0));
        assert!(!item.matches("", None, Some("completed"), None, 0));
        assert!(item.matches("", None, None, Some("Superhero"), 0));
        assert!(!item.matches("", None, None, Some("superhero"), 0));
        assert!(item.matches("", None, Some("week"), None, 0));
        assert!(!item.matches(
            "",
            None,
            Some("week"),
            None,
            crate::parse_instant("2026-10-29T00:00:00Z")
        ));
    }

    #[test]
    fn issues_become_chapters_with_numeric_slugs() {
        let issue = IssueDto {
            title: "Absolute Batman #25".to_owned(),
            slug: "25".to_owned(),
            release_date: Some("2026-10-27".to_owned()),
        };
        let chapter = issue.to_s_chapter("/comic/Absolute-Batman");
        assert_eq!(chapter.url, "/comic/Absolute-Batman/25");
        assert_eq!(chapter.name, "Absolute Batman #25");
        assert_eq!(chapter.chapter_number, 25.0);
        assert_eq!(chapter.date_upload, crate::parse_local_date("2026-10-27"));
    }

    #[test]
    fn pages_keep_their_order() {
        let json = r#"{"pages":[{"url":"https://cdn/p001.webp"},{"url":"https://cdn/p002.webp"}]}"#;
        let pages: PagesDto = serde_json::from_str(json).unwrap();
        let pages = pages.to_pages();
        assert_eq!(pages.first().unwrap().index, 0);
        assert_eq!(
            pages.get(1).unwrap().image_url.as_deref(),
            Some("https://cdn/p002.webp")
        );
    }
}
