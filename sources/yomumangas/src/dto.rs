use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::Map;

const B2_SCHEME: &str = "b2://";
const B2_HOST: &str = "https://b2.yomumangas.com/";

pub(crate) fn replace_b2_uri(value: &str) -> String {
    value.replace(B2_SCHEME, B2_HOST)
}

fn base_manga(url: String, title: String, thumbnail_url: Option<String>) -> SManga {
    SManga {
        url,
        title: Some(title),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn status_code(status: Option<&str>) -> i32 {
    match status {
        Some("ONGOING") => 1,
        Some("COMPLETE") => 2,
        Some("HIATUS") => 6,
        Some("CANCELLED") => 5,
        _ => 0,
    }
}

#[derive(Deserialize)]
pub(crate) struct LatestUpdatesResponse {
    #[serde(default)]
    pub medias: Vec<MangaDto>,
}

#[derive(Deserialize)]
pub(crate) struct SearchResponse {
    #[serde(default)]
    pub mangas: Vec<SearchMangaDto>,
    #[serde(default = "default_pages")]
    pub pages: i32,
}

fn default_pages() -> i32 {
    1
}

#[derive(Deserialize)]
pub(crate) struct SearchMangaDto {
    id: i64,
    slug: String,
    title: String,
    cover: String,
}

impl SearchMangaDto {
    pub(crate) fn to_manga(&self) -> SManga {
        base_manga(
            format!("{}#{}", self.id, self.slug),
            self.title.clone(),
            Some(replace_b2_uri(&self.cover)),
        )
    }
}

#[derive(Deserialize)]
pub(crate) struct MangaDetailsResponse {
    pub manga: MangaDto,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    id: i64,
    slug: String,
    title: String,
    cover: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    authors: Vec<String>,
    #[serde(default)]
    artists: Vec<String>,
    #[serde(default)]
    genres: Vec<TagDto>,
    #[serde(default)]
    tags: Vec<TagDto>,
}

impl MangaDto {
    pub(crate) fn to_manga(&self) -> SManga {
        let mut manga = base_manga(
            format!("{}#{}", self.id, self.slug),
            self.title.clone(),
            Some(replace_b2_uri(&self.cover)),
        );
        manga.author = Some(self.authors.join(", "));
        manga.artist = Some(self.artists.join(", "));
        manga.description.clone_from(&self.description);
        let mut names: Vec<&str> = Vec::new();
        for name in self
            .genres
            .iter()
            .chain(&self.tags)
            .map(|tag| tag.name.as_str())
        {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        manga.genre = Some(names.join(", "));
        manga.status = status_code(self.status.as_deref());
        manga
    }
}

#[derive(Deserialize)]
pub(crate) struct TagDto {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct ChaptersResponse {
    #[serde(default)]
    pub chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    #[serde(rename = "chapter")]
    chapter_number: String,
    title: Option<String>,
    #[serde(rename = "uploaded_at")]
    uploaded_at: Option<String>,
}

impl ChapterDto {
    pub(crate) fn to_chapter(&self, manga_id: &str, manga_slug: &str) -> SChapter {
        let title = self
            .title
            .as_deref()
            .map(str::trim)
            .map(|title| title.strip_prefix('-').unwrap_or(title).trim())
            .filter(|title| !title.is_empty());
        let name = match title {
            Some(title) => format!("Capítulo {} - {title}", self.chapter_number),
            None => format!("Capítulo {}", self.chapter_number),
        };
        SChapter {
            url: format!("/mangas/{manga_id}/{manga_slug}/{}", self.chapter_number),
            name,
            date_upload: parse_instant_millis(self.uploaded_at.as_deref()),
            chapter_number: -1.0,
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

pub(crate) fn parse_instant_millis(value: Option<&str>) -> i64 {
    value
        .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
        .map_or(0, |time| time.timestamp_millis())
}

#[derive(Deserialize, Clone, Default)]
pub(crate) struct FilterData {
    #[serde(default)]
    pub tags: Vec<NamedId>,
    #[serde(default)]
    pub genres: Vec<NamedId>,
}

#[derive(Deserialize, Clone)]
pub(crate) struct NamedId {
    pub id: i64,
    pub name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instants_parse_as_epoch_millis_and_fail_to_zero() {
        assert_eq!(
            parse_instant_millis(Some("2024-01-01T00:00:01Z")),
            1_704_067_201_000
        );
        assert_eq!(parse_instant_millis(Some("yesterday")), 0);
        assert_eq!(parse_instant_millis(None), 0);
    }

    #[test]
    fn chapter_titles_drop_one_leading_dash() {
        let chapter = ChapterDto {
            chapter_number: "7".to_owned(),
            title: Some(" - Prólogo ".to_owned()),
            uploaded_at: None,
        };
        let parsed = chapter.to_chapter("12", "slug");
        assert_eq!(parsed.name, "Capítulo 7 - Prólogo");
        assert_eq!(parsed.url, "/mangas/12/slug/7");
    }
}
