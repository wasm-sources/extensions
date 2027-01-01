use serde::Deserialize;

use ext_common::api::{SManga, SourceError, UpdateStrategy};

#[derive(Deserialize)]
pub(crate) struct Payload<T> {
    pub data: T,
}

#[derive(Deserialize)]
pub(crate) struct MangaListPage {
    list: Vec<Manga>,
    #[serde(rename = "totalPage")]
    total_page: i32,
    page: String,
}

impl MangaListPage {
    pub(crate) fn to_mangas_page(&self) -> Result<(Vec<SManga>, bool), SourceError> {
        let page = self
            .page
            .parse::<i32>()
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mangas = self.list.iter().map(Manga::to_smanga).collect();
        Ok((mangas, page < self.total_page))
    }
}

#[derive(Deserialize)]
pub(crate) struct Manga {
    id: String,
    name: String,
    slug: Option<String>,
    image: String,
    description: Option<String>,
    #[serde(rename = "genre_names")]
    genre_names: Option<String>,
    status: Option<String>,
    #[serde(default, rename = "news_chapters")]
    news_chapters: Vec<Chapter>,
}

impl Manga {
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: format!(
                "/{}?mid={}",
                self.slug.as_deref().unwrap_or("null"),
                self.id
            ),
            title: Some(self.name.clone()),
            artist: None,
            author: None,
            description: self.description.clone(),
            genre: self
                .genre_names
                .as_deref()
                .map(|names| names.replace(',', ", ")),
            status: status_code(self.status.as_deref()),
            thumbnail_url: Some(self.image.clone()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }

    pub(crate) fn to_schapter_list(&self) -> Vec<ext_common::api::SChapter> {
        self.news_chapters
            .iter()
            .map(|chapter| chapter.to_schapter(self.id.as_str(), self.slug.as_deref()))
            .collect()
    }
}

fn status_code(status: Option<&str>) -> i32 {
    match status {
        Some("Ongoing" | "Releasing") => 1,
        Some("Completed") => 2,
        Some("On Hiatus") => 6,
        _ => 0,
    }
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    id: String,
    name: String,
    slug: Option<String>,
    #[serde(rename = "chapter_number")]
    number: Option<String>,
    #[serde(rename = "published_date")]
    published_date: Option<String>,
    #[serde(default, rename = "chapter_images")]
    images: Vec<Image>,
}

impl Chapter {
    fn to_schapter(&self, manga_id: &str, manga_slug: Option<&str>) -> ext_common::api::SChapter {
        ext_common::api::SChapter {
            url: format!(
                "/{}/{slug}?cid={}&mid={manga_id}",
                manga_slug.unwrap_or("null"),
                self.id,
                slug = self.slug.as_deref().unwrap_or("null"),
            ),
            name: self.name.clone(),
            chapter_number: self
                .number
                .as_deref()
                .and_then(|number| number.parse::<f32>().ok())
                .unwrap_or(-1.0),
            scanlator: None,
            date_upload: crate::dates::parse_datetime(self.published_date.as_deref()),
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }

    pub(crate) fn to_page_list(&self) -> Vec<ext_common::api::Page> {
        self.images
            .iter()
            .enumerate()
            .map(|(index, image)| ext_common::api::Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.image.clone()),
                music_key: None,
            })
            .collect()
    }
}

#[derive(Deserialize)]
struct Image {
    image: String,
}
