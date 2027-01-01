use chrono::DateTime;
use ext_common::api::{SChapter, SManga};
use scraper::Html;
use serde::Deserialize;

const THUMBNAIL_URL: &str = "https://i.mangaraw.lat";

#[derive(Deserialize)]
pub(crate) struct ConfigDto {
    #[serde(rename = "apiImage")]
    pub api_image: String,
}

#[derive(Deserialize)]
pub(crate) struct RankingDto {
    pub mangas: Vec<MangaDto>,
    pub manga18s: Vec<MangaDto>,
}

#[derive(Deserialize)]
pub(crate) struct ListingDto {
    pub results: Vec<MangaDto>,
    pagination: PaginationDto,
}

impl ListingDto {
    pub(crate) fn has_next_page(&self) -> bool {
        self.pagination.current_page < self.pagination.total_page
    }
}

#[derive(Deserialize)]
struct PaginationDto {
    current_page: i32,
    total_page: i32,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    name: String,
    slug: String,
    #[serde(default)]
    image: Option<String>,
}

impl MangaDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.name.clone()),
            thumbnail_url: self
                .image
                .as_deref()
                .map(|image| format!("{THUMBNAIL_URL}/{image}")),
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
    #[serde(default)]
    pub alt_names: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    pub views: i64,
    pub genres: Vec<i32>,
    #[serde(default)]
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
                .as_deref()
                .map(|image| format!("{THUMBNAIL_URL}/{image}")),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct GenreDto {
    pub id: i32,
    pub name: String,
    pub slug: String,
    pub total: i32,
}

#[derive(Deserialize)]
pub(crate) struct MangaPageDto {
    pub manga: MangaDetailsDto,
}

#[derive(Deserialize)]
pub(crate) struct MangaDetailsDto {
    name: String,
    slug: String,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default, rename = "type")]
    manga_type: Option<String>,
    #[serde(default)]
    image: Option<String>,
    #[serde(default)]
    names: Vec<NameDto>,
    #[serde(default)]
    genres: Vec<NameDto>,
    chapters: Vec<ChapterDto>,
}

impl MangaDetailsDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        let status = match self.manga_type.as_deref() {
            Some("incomplete") => 1,
            Some("complete") => 2,
            _ => 0,
        };
        let genre = (!self.genres.is_empty()).then(|| {
            self.genres
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        });
        let description = self.build_description();
        SManga {
            url: self.slug.clone(),
            title: Some(self.name.clone()),
            author: self
                .author
                .as_deref()
                .filter(|author| *author != "更新中")
                .map(str::to_owned),
            status,
            genre,
            thumbnail_url: self
                .image
                .as_deref()
                .map(|image| format!("{THUMBNAIL_URL}/{image}")),
            description,
            alt_titles: self.names.iter().map(|entry| entry.name.clone()).collect(),
            initialized: true,
            ..SManga::default()
        }
    }

    fn build_description(&self) -> Option<String> {
        let mut out = String::new();
        if let Some(raw_content) = self.content.as_deref()
            && let Ok(parsed) = serde_json::from_str::<ContentDto>(raw_content)
        {
            for block in parsed.blocks {
                if let Some(text) = block.data.text {
                    out.push_str(&html_fragment_text(&text));
                    out.push_str("\n\n");
                }
                if let Some(items) = block.data.items {
                    for item in items {
                        out.push_str("- ");
                        out.push_str(&html_fragment_text(&item));
                        out.push('\n');
                    }
                }
            }
        }
        if !self.names.is_empty() {
            out.push_str("別名: ");
            out.push_str(
                &self
                    .names
                    .iter()
                    .map(|item| item.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        }
        let trimmed = out.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    }

    pub(crate) fn to_schapter_list(&self) -> Vec<SChapter> {
        self.chapters.iter().map(ChapterDto::to_schapter).collect()
    }
}

fn html_fragment_text(html: &str) -> String {
    let fragment = Html::parse_fragment(html);
    let raw: String = fragment.root_element().text().collect();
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
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    items: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct ChapterDto {
    #[serde(default)]
    name: Option<f64>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    path: String,
}

impl ChapterDto {
    fn to_schapter(&self) -> SChapter {
        let mut parts = Vec::new();
        if let Some(number) = self.name {
            let formatted = number.to_string();
            let clean = formatted.strip_suffix(".0").unwrap_or(&formatted);
            parts.push(format!("第{clean}話"));
        }
        if let Some(title) = self.title.as_deref() {
            parts.push(title.to_owned());
        }
        let date_upload = self
            .published_at
            .as_deref()
            .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
            .map_or(0, |dt| dt.timestamp_millis());
        SChapter {
            url: self.path.clone(),
            name: parts.join(" "),
            number: self.name.map(ext_common::metadata::chapter_number_string),
            date_upload,
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterPageDto {
    pub chapter: ChapterDataDto,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDataDto {
    #[serde(rename = "s_id")]
    pub id: i64,
    pub mode: String,
    pub uuid: String,
    pub updated_at: String,
    #[serde(rename = "_b")]
    pub image_host: String,
    pub manga: ChapterMangaDto,
}

#[derive(Deserialize)]
pub(crate) struct ChapterMangaDto {
    #[serde(rename = "s_id")]
    pub id: i64,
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
