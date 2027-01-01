use ext_common::api::{MangasPage, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::Map;

#[derive(Deserialize)]
pub(crate) struct ComicListDto {
    #[serde(default)]
    pub comics: Vec<ComicDto>,
    #[serde(rename = "current_page", default = "one")]
    current_page: i32,
    #[serde(rename = "total_pages", default = "one")]
    total_pages: i32,
}

const fn one() -> i32 {
    1
}

impl ComicListDto {
    pub(crate) fn to_mangas_page(&self) -> MangasPage {
        let mangas: Vec<SManga> = self
            .comics
            .iter()
            .filter(|comic| !comic.is_novel())
            .filter_map(ComicDto::to_smanga)
            .collect();
        MangasPage {
            mangas,
            has_next_page: self.current_page < self.total_pages,
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ComicDto {
    pub id: Option<String>,
    pub title: String,
    pub thumbnail: Option<String>,
    #[serde(rename = "banner_image_url")]
    pub banner_image_url: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
}

impl ComicDto {
    fn is_novel(&self) -> bool {
        self.kind
            .as_deref()
            .is_some_and(|kind| kind.eq_ignore_ascii_case("novel"))
    }

    fn to_smanga(&self) -> Option<SManga> {
        let slug = self.id.as_ref()?;
        Some(SManga {
            url: format!("/comics/{slug}"),
            title: Some(self.title.clone()),
            thumbnail_url: non_blank(self.thumbnail.as_deref())
                .or_else(|| non_blank(self.banner_image_url.as_deref())),
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::default(),
            ..SManga::default()
        })
    }
}

pub(crate) fn non_blank(value: Option<&str>) -> Option<String> {
    value.filter(|text| !text.is_empty()).map(str::to_owned)
}

#[derive(Deserialize)]
pub(crate) struct ComicDetailsDto {
    #[serde(rename = "type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub other_names: Vec<String>,
    pub total_views: Option<i64>,
    pub followers: Option<String>,
    pub author: Option<Translator>,
    pub uploader: Option<Translator>,
    pub title: String,
    pub thumbnail: Option<String>,
    #[serde(rename = "banner_image_url")]
    pub banner_image_url: Option<String>,
    pub description: Option<String>,
    pub authors: Option<String>,
    pub status: Option<String>,
    #[serde(default)]
    pub genres: Vec<GenreDto>,
    #[serde(default)]
    pub chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct Translator {
    pub name: Option<String>,
    #[serde(rename = "fullName")]
    pub full_name: Option<String>,
}
#[derive(Deserialize)]
pub(crate) struct GenreDto {
    #[expect(dead_code, reason = "the original DTO parses it without using it")]
    pub id: Option<String>,
    pub name: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    pub views: Option<i64>,
    pub id: Option<i64>,
    pub name: Option<String>,
    #[serde(rename = "coinPrice")]
    pub coin_price: Option<i32>,
    #[serde(rename = "unlockAt")]
    pub unlock_at: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterPagesDto {
    #[serde(default)]
    pub images: Vec<PageImageDto>,
    #[serde(rename = "coinPrice")]
    pub coin_price: Option<i32>,
    #[serde(rename = "isPurchased")]
    pub is_purchased: Option<bool>,
}

#[derive(Deserialize)]
pub(crate) struct PageImageDto {
    pub src: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ApiErrorDto {
    pub message: Option<String>,
}
