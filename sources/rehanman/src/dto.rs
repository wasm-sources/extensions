use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct EntriesResponse {
    pub entries: EntryPage,
}

#[derive(Deserialize)]
pub(crate) struct EntryPage {
    pub docs: Vec<Entry>,
    #[serde(rename = "totalPages")]
    pub total_pages: i32,
}

#[derive(Deserialize)]
pub(crate) struct EntryResponse {
    pub entry: Option<Entry>,
}

#[derive(Deserialize)]
pub(crate) struct Entry {
    title: String,
    #[serde(rename = "title_normalized")]
    title_normalized: String,
    thumbnail: Option<String>,
    description: Option<String>,
    status: Option<String>,
    #[serde(rename = "modified_date")]
    modified_date: Option<String>,
    #[serde(default)]
    authors: Vec<Name>,
    #[serde(default)]
    genres: Vec<Name>,
    #[serde(rename = "entries_setting", default)]
    settings: Vec<Setting>,
    #[serde(rename = "entries_data")]
    data: Option<EntryData>,
}

#[derive(Deserialize)]
pub(crate) struct Name {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct Setting {
    premium: bool,
}

#[derive(Deserialize)]
pub(crate) struct EntryData {
    #[serde(rename = "volume_name")]
    volume_name: String,
    chapters: Vec<Chapter>,
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    name: String,
    index: i32,
    #[serde(default)]
    images: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct GenresResponse {
    pub genres: Vec<Genre>,
}

#[derive(Deserialize, Clone)]
pub(crate) struct Genre {
    pub name: String,
    pub uid: String,
}

impl Entry {
    pub(crate) fn to_smanga(&self, cdn_url: &str) -> SManga {
        let author = join_names(&self.authors);
        let genre = join_names(&self.genres);
        SManga {
            url: self.title_normalized.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self
                .thumbnail
                .as_ref()
                .map(|thumbnail| format!("{cdn_url}/{thumbnail}")),
            author: (!author.is_empty()).then_some(author),
            description: self.description.clone(),
            genre: (!genre.is_empty()).then_some(genre),
            status: match self.status.as_deref().unwrap_or_default() {
                "on-going" => 1,
                "completed" => 2,
                _ => 0,
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            ..SManga::default()
        }
    }

    pub(crate) fn to_schapter_list(&self) -> Vec<SChapter> {
        let Some(data) = self.data.as_ref() else {
            return Vec::new();
        };
        let premium = self.settings.first().is_some_and(|setting| setting.premium);
        let mut chapters: Vec<SChapter> = data
            .chapters
            .iter()
            .map(|chapter| SChapter {
                url: format!(
                    "/webtoon/{}/{}/ch-{}",
                    self.title_normalized,
                    data.volume_name,
                    chapter.index + 1
                ),
                name: if premium && chapter.index >= 2 {
                    format!("🔒 {}", chapter.name)
                } else {
                    chapter.name.clone()
                },
                chapter_number: -1.0,
                date_upload: 0,
                scanlator: None,
                memo: serde_json::Map::new(),
                ..Default::default()
            })
            .collect();
        chapters.reverse();
        if let Some(first) = chapters.first_mut() {
            first.date_upload = parse_instant(self.modified_date.as_deref());
        }
        chapters
    }

    pub(crate) fn chapter_images(&self, index: i32) -> Vec<String> {
        self.data
            .as_ref()
            .and_then(|data| data.chapters.iter().find(|chapter| chapter.index == index))
            .map_or_else(Vec::new, |chapter| chapter.images.clone())
    }
}

fn join_names(names: &[Name]) -> String {
    names
        .iter()
        .map(|name| name.name.clone())
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn parse_instant(date: Option<&str>) -> i64 {
    date.and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
        .map_or(0, |parsed| parsed.timestamp_millis())
}
