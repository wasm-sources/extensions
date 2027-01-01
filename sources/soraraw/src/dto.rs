use chrono::DateTime;
use ext_common::api::{SChapter, SManga};
use scraper::Html;
use serde::Deserialize;

const THUMBNAIL_URL: &str = "https://i.mangaraw.lat";

#[derive(Deserialize)]
pub(crate) struct ConfigDto {
    #[serde(rename = "apiImage")]
    pub api_image: String,
    #[serde(rename = "m")]
    pub catalog_pages: usize,
}

#[derive(Deserialize)]
pub(crate) struct RankingDto {
    pub mangas: Vec<MangaDto>,
    pub manga18s: Vec<MangaDto>,
}

#[derive(Deserialize)]
pub(crate) struct ListingDto {
    pub results: Vec<MangaDto>,
    pub pagination: PaginationDto,
}

impl ListingDto {
    pub(crate) fn has_next_page(&self) -> bool {
        self.pagination.current_page < self.pagination.total_page
    }
}

#[derive(Deserialize)]
pub(crate) struct PaginationDto {
    pub current_page: i32,
    pub total_page: i32,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    name: String,
    slug: String,
    image: Option<String>,
}

impl MangaDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.name.clone()),
            thumbnail_url: self
                .image
                .as_ref()
                .map(|img| format!("{THUMBNAIL_URL}/{img}")),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct CatalogDto {
    pub list: Vec<CatalogEntryDto>,
}

#[derive(Deserialize)]
pub(crate) struct CatalogEntryDto {
    pub name: String,
    slug: String,
    pub alt_names: Option<String>,
    pub author: Option<String>,
    pub views: i64,
    pub genres: Vec<i32>,
    img: Option<String>,
    #[serde(rename = "is_adult")]
    adult: String,
}

impl CatalogEntryDto {
    pub(crate) fn is_adult(&self) -> bool {
        self.adult == "yes"
    }

    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.name.clone()),
            thumbnail_url: self
                .img
                .as_ref()
                .map(|img| format!("{THUMBNAIL_URL}/{img}")),
            ..SManga::default()
        }
    }
}

#[derive(Clone, Deserialize)]
pub(crate) struct GenreDto {
    pub id: i32,
    pub name: String,
    pub slug: String,
    pub total: i32,
    #[serde(rename = "is_adult")]
    adult: String,
}

impl GenreDto {
    pub(crate) fn is_adult(&self) -> bool {
        self.adult == "yes"
    }
}

#[derive(Deserialize)]
pub(crate) struct MangaPageDto {
    pub manga: MangaDetailsDto,
}

#[derive(Deserialize)]
pub(crate) struct MangaDetailsDto {
    name: String,
    slug: String,
    author: Option<String>,
    content: Option<String>,
    #[serde(rename = "type")]
    manga_type: Option<String>,
    image: Option<String>,
    #[serde(default)]
    names: Vec<NameDto>,
    #[serde(default)]
    genres: Vec<NameDto>,
    chapters: Vec<ChapterDto>,
}

impl MangaDetailsDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        let author = self.author.clone().filter(|value| value != "更新中");
        let status = match self.manga_type.as_deref() {
            Some("incomplete") => 1,
            Some("complete") => 2,
            _ => 0,
        };
        let genre = if self.genres.is_empty() {
            None
        } else {
            Some(
                self.genres
                    .iter()
                    .map(|item| item.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            )
        };
        let thumbnail_url = self
            .image
            .as_ref()
            .map(|img| format!("{THUMBNAIL_URL}/{img}"));
        let description = self.build_description();

        SManga {
            url: self.slug.clone(),
            title: Some(self.name.clone()),
            author,
            status,
            genre,
            thumbnail_url,
            alt_titles: self.names.iter().map(|t| t.name.clone()).collect(),
            description,
            initialized: true,
            ..SManga::default()
        }
    }

    fn build_description(&self) -> Option<String> {
        let mut out = String::new();
        if let Some(raw) = &self.content
            && let Ok(parsed) = serde_json::from_str::<ContentDto>(raw)
        {
            for block in parsed.blocks {
                if let Some(text) = block.data.text {
                    out.push_str(&html_fragment_text(&text));
                    out.push_str("\n\n");
                }
                if let Some(items) = block.data.items {
                    for item in items {
                        out.push_str("• ");
                        out.push_str(&html_fragment_text(&item));
                        out.push('\n');
                    }
                }
            }
        }
        if !self.names.is_empty() {
            out.push_str("別名: ");
            let joined = self
                .names
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&joined);
        }
        let trimmed = out.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        }
    }

    pub(crate) fn to_schapter_list(&self) -> Vec<SChapter> {
        self.chapters
            .iter()
            .map(|chapter| chapter.to_schapter(&self.slug))
            .collect()
    }
}

fn html_fragment_text(fragment: &str) -> String {
    let doc = Html::parse_fragment(fragment);
    let raw: String = doc.root_element().text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Deserialize)]
struct NameDto {
    name: String,
}

#[derive(Deserialize)]
struct ContentDto {
    blocks: Vec<ContentBlockDto>,
}

#[derive(Deserialize)]
struct ContentBlockDto {
    data: ContentDataDto,
}

#[derive(Deserialize)]
struct ContentDataDto {
    text: Option<String>,
    items: Option<Vec<String>>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    name: Option<f32>,
    title: Option<String>,
    published_at: Option<String>,
    path: String,
}

impl ChapterDto {
    fn to_schapter(&self, manga_slug: &str) -> SChapter {
        let prefix = format!("{manga_slug}-");
        let suffix = self.path.strip_prefix(&prefix).unwrap_or(&self.path);
        let url = format!("{manga_slug}/{suffix}");
        let mut parts = Vec::new();
        if let Some(number) = self.name {
            let formatted = format_chapter_number(number);
            parts.push(format!("第{formatted}話"));
        }
        if let Some(title) = &self.title {
            parts.push(title.clone());
        }
        let date_upload = self
            .published_at
            .as_deref()
            .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
            .map_or(0, |dt| dt.timestamp_millis());
        SChapter {
            url,
            number: self.name.map(|n| n.to_string()),
            name: parts.join(" "),
            date_upload,
            ..SChapter::default()
        }
    }
}

fn format_chapter_number(value: f32) -> String {
    let text = value.to_string();
    text.strip_suffix(".0").unwrap_or(&text).to_owned()
}

#[derive(Deserialize)]
pub(crate) struct ChapterPageDto {
    pub chapter: ChapterDataDto,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDataDto {
    pub id: i64,
    pub mode: String,
    pub token: Option<String>,
    pub uuid: String,
    pub manga_id: i64,
    pub updated_at: String,
    #[serde(rename = "_b")]
    pub image_host: String,
}

#[derive(Deserialize)]
pub(crate) struct ManifestDto {
    pub d: String,
}

#[derive(Deserialize)]
pub(crate) struct ManifestEntryDto {
    pub order: f32,
    pub b: String,
}
