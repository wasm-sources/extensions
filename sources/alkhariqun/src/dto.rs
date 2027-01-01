use ext_common::api::{SChapter, SManga};
use serde::Deserialize;

use crate::date::parse_date;
use crate::markdown::description_from_html;

#[derive(Deserialize)]
pub(crate) struct InertiaPage<T> {
    pub props: T,
}

#[derive(Deserialize)]
pub(crate) struct ComicsProps {
    pub comics: Paginated,
}

#[derive(Deserialize)]
pub(crate) struct Paginated {
    pub data: Vec<ComicListDto>,
    pub meta: PaginationMeta,
}

impl Paginated {
    #[must_use]
    pub(crate) fn has_next_page(&self) -> bool {
        self.meta.current_page < self.meta.last_page
    }
}

#[derive(Deserialize)]
pub(crate) struct PaginationMeta {
    #[serde(rename = "current_page")]
    current_page: i32,
    #[serde(rename = "last_page")]
    last_page: i32,
}

#[derive(Deserialize)]
pub(crate) struct ImageDto {
    path: String,
}

#[derive(Deserialize)]
pub(crate) struct ComicListDto {
    pub slug: String,
    title: String,
    author: Option<String>,
    categories: Option<String>,
    #[serde(rename = "featured_image")]
    featured_image: Option<ImageDto>,
}

impl ComicListDto {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/comics/{}", self.slug),
            title: Some(self.title.clone()),
            author: self.author.clone(),
            genre: self.categories.clone(),
            thumbnail_url: self.featured_image.as_ref().map(|image| image.path.clone()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ComicProps {
    pub locale: String,
    pub comic: ComicDto,
}

#[derive(Deserialize)]
pub(crate) struct ComicCategoryDto {
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct ComicDto {
    slug: String,
    title: String,
    description: Option<String>,
    author: Option<String>,
    categories: Vec<ComicCategoryDto>,
    pub chapters: Vec<ChapterDto>,
    #[serde(rename = "featured_image")]
    featured_image: Option<ImageDto>,
}

impl ComicDto {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/comics/{}", self.slug),
            title: Some(self.title.clone()),
            author: self.author.clone(),
            description: self.description.as_deref().and_then(description_from_html),
            genre: Some(
                self.categories
                    .iter()
                    .map(|category| category.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            thumbnail_url: self.featured_image.as_ref().map(|image| image.path.clone()),
            ..SManga::default()
        }
    }

    #[must_use]
    pub(crate) fn to_chapters(&self, locale: &str) -> Vec<SChapter> {
        self.chapters
            .iter()
            .map(|chapter| chapter.to_schapter(&self.slug, locale))
            .collect()
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    slug: String,
    title: String,
    number: f32,
    #[serde(rename = "publish_at")]
    publish_at: Option<String>,
}

impl ChapterDto {
    fn to_schapter(&self, comic_slug: &str, locale: &str) -> SChapter {
        SChapter {
            url: format!("/comics/{comic_slug}/chapters/{}", self.slug),
            name: self.title.clone(),
            chapter_number: self.number,
            date_upload: parse_date(self.publish_at.as_deref(), locale),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterProps {
    #[serde(rename = "chapterImages")]
    pub chapter_images: Vec<String>,
}
