use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
pub(crate) struct RankDto {
    #[serde(rename = "initialProjects")]
    pub initial_projects: Vec<ProjectDto>,
}

#[derive(Deserialize)]
pub(crate) struct GenresDto {
    #[serde(rename = "availableGenders")]
    pub available_genders: Vec<NameDto>,
}

#[derive(Deserialize)]
pub(crate) struct NameDto {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct ProjectDto {
    id: String,
    title: String,
    #[serde(rename = "cover_image")]
    cover_image: Option<String>,
    link: String,
}

impl ProjectDto {
    #[must_use]
    pub(crate) fn into_card(self) -> (String, String, Option<String>) {
        let link = self
            .link
            .strip_prefix('/')
            .map_or(self.link.as_str(), |rest| rest);
        let url = format!("/{}/{link}", self.id);
        (url, self.title, self.cover_image)
    }
}

#[derive(Deserialize)]
pub(crate) struct MangaPageDto {
    pub project: ProjectDetailsDto,
    pub groups: Vec<GroupDto>,
}

#[derive(Deserialize)]
pub(crate) struct ProjectDetailsDto {
    title: String,
    synopsis: Option<String>,
    #[serde(rename = "cover_image")]
    cover_image: Option<String>,
    status: Option<String>,
    #[serde(default)]
    authors: Vec<NameDto>,
    #[serde(default)]
    artists: Vec<NameDto>,
    #[serde(default)]
    genders: Vec<NameDto>,
}

impl ProjectDetailsDto {
    #[must_use]
    pub(crate) fn details(self) -> Details {
        let author = join_names(&self.authors);
        let artist = join_names(&self.artists);
        let genre = join_names(&self.genders);
        Details {
            title: self.title,
            description: self.synopsis,
            thumbnail_url: self.cover_image,
            author,
            artist,
            genre,
            status: status_code(self.status.as_deref()),
        }
    }
}

pub(crate) struct Details {
    pub title: String,
    pub description: Option<String>,
    pub thumbnail_url: Option<String>,
    pub author: Option<String>,
    pub artist: Option<String>,
    pub genre: Option<String>,
    pub status: i32,
}

fn join_names(names: &[NameDto]) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    Some(
        names
            .iter()
            .map(|name| name.name.as_str())
            .collect::<Vec<_>>()
            .join(", "),
    )
}

fn status_code(status: Option<&str>) -> i32 {
    match status {
        Some("ACTIVE" | "UP_TO_DATE") => 1,
        Some("FINISHED") => 2,
        Some("HIATUS") => 6,
        Some("DROPPED") => 5,
        _ => 0,
    }
}

#[derive(Deserialize)]
pub(crate) struct GroupDto {
    #[serde(default)]
    pub chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    title: Value,
    #[serde(rename = "created_at")]
    created_at: Option<String>,
    #[serde(rename = "accessType")]
    access_type: Option<String>,
}

impl ChapterDto {
    #[must_use]
    pub(crate) fn content(&self) -> String {
        match &self.title {
            Value::String(text) => text.clone(),
            other @ (Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::Array(_)
            | Value::Object(_)) => other.to_string(),
        }
    }

    #[must_use]
    pub(crate) fn number(&self) -> f32 {
        self.content().parse::<f32>().unwrap_or(0.0)
    }

    #[must_use]
    pub(crate) fn chapter_name(&self) -> String {
        let lock = matches!(self.access_type.as_deref(), Some("VIP_ONLY" | "COINS"));
        if lock {
            format!("🔒 Capítulo {}", self.content())
        } else {
            format!("Capítulo {}", self.content())
        }
    }

    #[must_use]
    pub(crate) fn date_upload(&self) -> i64 {
        self.created_at
            .as_deref()
            .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
            .map_or(0, |date| date.timestamp_millis())
    }
}

#[derive(Deserialize)]
pub(crate) struct PagesDto {
    pub pages: Vec<PageDto>,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    #[serde(rename = "pageNumber")]
    pub page_number: i32,
    pub photo: String,
}
