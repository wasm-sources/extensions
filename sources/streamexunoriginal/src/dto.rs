use ext_common::api::{MangasPage, SChapter, SManga, SourceError, UpdateStrategy};
use ext_common::markdown::MarkdownDescription;
use serde::Deserialize;
use serde_json::Map;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
pub struct ListDto {
    results: Vec<MediaDto>,
    page: i32,
    #[serde(rename = "total_pages")]
    total_pages: i32,
}

impl ListDto {
    pub fn into_mangas_page(self) -> Result<MangasPage, SourceError> {
        let has_next_page = self.page < self.total_pages;
        let mangas = self
            .results
            .into_iter()
            .map(MediaDto::into_manga)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaDto {
    id: i32,
    title: TitleDto,
    cover_image: Option<CoverDto>,
    description: Option<String>,
    status: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    format: Option<String>,
    staff: Option<StaffDto>,
}

impl MediaDto {
    pub fn into_manga(self) -> Result<SManga, SourceError> {
        let main = self.title.main()?;
        let author = join_names(&self.staff_names(&["Story", "Original"]));
        let artist = join_names(&self.staff_names(&["Art", "Story & Art"]));
        let format = self.format.as_deref().map(format_label);
        let mut description = MarkdownDescription::default();
        description.description_html(self.description.as_deref().unwrap_or_default(), "", false);
        description.field("Format", format.as_deref());
        description.alt_titles(&self.title.others(), "Alternative Names");
        let genre = (!self.genres.is_empty()).then(|| self.genres.join(", "));
        Ok(SManga {
            url: self.id.to_string(),
            title: Some(main),
            artist,
            author,
            description: description.build(),
            genre,
            status: status_code(self.status.as_deref()),
            thumbnail_url: self.cover_image.and_then(CoverDto::best),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
        })
    }

    fn staff_names(&self, roles: &[&str]) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        let edges = self.staff.as_ref().map_or(&[][..], |staff| &staff.edges);
        for edge in edges {
            if roles.iter().any(|role| edge.role.starts_with(role)) {
                let name = edge.node.name.full.clone();
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        names
    }
}

fn join_names(names: &[String]) -> Option<String> {
    (!names.is_empty()).then(|| names.join(", "))
}

fn format_label(format: &str) -> String {
    let lowered = format.replace('_', " ").to_lowercase();
    let mut chars = lowered.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn status_code(status: Option<&str>) -> i32 {
    match status {
        Some("RELEASING") => STATUS_ONGOING,
        Some("FINISHED") => STATUS_COMPLETED,
        Some("HIATUS") => STATUS_ON_HIATUS,
        Some("CANCELLED") => STATUS_CANCELLED,
        _ => STATUS_UNKNOWN,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TitleDto {
    english: Option<String>,
    romaji: Option<String>,
    native: Option<String>,
}

impl TitleDto {
    fn all(&self) -> Vec<String> {
        let mut titles: Vec<String> = Vec::new();
        for title in [&self.english, &self.romaji, &self.native]
            .into_iter()
            .flatten()
        {
            if !title.trim().is_empty() && !titles.contains(title) {
                titles.push(title.clone());
            }
        }
        titles
    }

    fn main(&self) -> Result<String, SourceError> {
        self.all()
            .into_iter()
            .next()
            .ok_or_else(|| SourceError::Other("media without a title".to_owned()))
    }

    fn others(&self) -> Vec<String> {
        self.all().into_iter().skip(1).collect()
    }
}

#[derive(Deserialize)]
pub struct CoverDto {
    large: Option<String>,
    #[serde(rename = "extraLarge")]
    extra_large: Option<String>,
}

impl CoverDto {
    fn best(self) -> Option<String> {
        self.extra_large.or(self.large)
    }
}

#[derive(Deserialize)]
pub struct StaffDto {
    #[serde(default)]
    edges: Vec<StaffEdgeDto>,
}

#[derive(Deserialize)]
pub struct StaffEdgeDto {
    role: String,
    node: StaffNodeDto,
}

#[derive(Deserialize)]
pub struct StaffNodeDto {
    name: NameDto,
}

#[derive(Deserialize)]
pub struct NameDto {
    full: String,
}

#[derive(Deserialize)]
pub struct ChaptersDto {
    #[serde(default)]
    pub chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub struct ChapterDto {
    id: String,
    title: String,
    chapter: Option<String>,
}

impl ChapterDto {
    pub fn into_chapter(self, manga_id: &str) -> SChapter {
        SChapter {
            url: format!("/manga/read/{manga_id}?chapterId={}", self.id),
            name: self.title,
            date_upload: 0,
            chapter_number: self
                .chapter
                .and_then(|number| number.parse::<f32>().ok())
                .unwrap_or(-1.0),
            scanlator: None,
            memo: Map::new(),
        }
    }
}

#[derive(Deserialize)]
pub struct PageDto {
    pub img: String,
}
