use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct Envelope<T> {
    pub data: Option<T>,
    #[serde(default)]
    pub errors: Option<Vec<GraphQlError>>,
}

#[derive(Deserialize)]
pub(crate) struct GraphQlError {
    pub message: String,
}

#[derive(Deserialize)]
pub(crate) struct DataDto {
    pub comics: Option<Vec<MangaDto>>,
    #[serde(rename = "searchComicsAndAuthors")]
    search_comics_and_authors: Option<SearchDto>,
    #[serde(rename = "allCategory")]
    pub all_category: Option<Vec<ItemDto>>,
    #[serde(rename = "comicById")]
    pub comic_by_id: Option<MangaDto>,
    #[serde(rename = "chaptersByComicId")]
    pub chapters_by_comic_id: Option<Vec<ChapterDto>>,
    #[serde(rename = "imagesByChapterId")]
    pub images_by_chapter_id: Option<Vec<PageDto>>,
    #[serde(rename = "recommendComicById")]
    #[expect(
        dead_code,
        reason = "the original parses related comics without a trait hook"
    )]
    pub recommend_comic_by_id: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct SearchDto {
    comics: Option<Vec<MangaDto>>,
}

impl DataDto {
    pub(crate) fn listing(&self) -> Option<&Vec<MangaDto>> {
        self.comics
            .as_ref()
            .or_else(|| self.search_comics_and_authors.as_ref()?.comics.as_ref())
    }
}

#[derive(Deserialize)]
pub(crate) struct ItemDto {
    pub id: String,
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    id: String,
    title: String,
    description: String,
    status: String,
    #[serde(rename = "imageUrl")]
    image_url: String,
    authors: Vec<ItemDto>,
    categories: Vec<ItemDto>,
    warnings: Vec<String>,
}

impl MangaDto {
    pub(crate) fn url(&self) -> String {
        format!("/comic/{}", self.id)
    }

    pub(crate) fn to_smanga(&self) -> ext_common::api::SManga {
        use ext_common::api::{SManga, UpdateStrategy};

        let genre: Vec<String> = self
            .categories
            .iter()
            .map(|category| category.name.clone())
            .chain(self.warnings.iter().cloned())
            .collect();
        SManga {
            url: self.url(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(self.image_url.clone()),
            artist: None,
            author: Some(
                self.authors
                    .iter()
                    .map(|author| author.name.clone())
                    .collect::<Vec<_>>()
                    .join("，"),
            ),
            description: Some(self.description.clone()),
            genre: Some(genre.join(", ")),
            status: match self.status.as_str() {
                "ONGOING" => 1,
                "END" => 2,
                _ => 0,
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: !self.description.is_empty(),
            memo: serde_json::Map::default(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    id: String,
    pub serial: String,
    #[serde(rename = "type")]
    pub kind: String,
    size: i32,
    #[serde(rename = "dateCreated")]
    date_created: String,
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self, manga_url: &str) -> ext_common::api::SChapter {
        use ext_common::api::SChapter;

        let name = match self.kind.as_str() {
            "chapter" => format!("第 {} 話", self.serial),
            "book" => format!("第 {} 卷", self.serial),
            _ => self.serial.clone(),
        };
        SChapter {
            url: format!("{manga_url}/chapter/{}", self.id),
            name,
            chapter_number: self.serial.parse::<f32>().unwrap_or(-1.0),
            scanlator: Some(format!("{}P", self.size)),
            date_upload: crate::date::parse_required(&self.date_created).unwrap_or(0),
            memo: serde_json::Map::default(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    pub kid: String,
}
