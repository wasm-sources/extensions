use ext_common::api::SManga;
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct IndexDto {
    #[serde(rename = "docs")]
    pub(crate) mangas: Vec<MangaDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaDto {
    slug: String,
    title: String,
    #[serde(default)]
    alt_titles: Vec<String>,
    cover: String,
    #[serde(rename = "type")]
    pub(crate) kind: String,
    pub(crate) is_colored: bool,
    pub(crate) status: String,
    #[serde(default)]
    pub(crate) genres: Vec<String>,
}

impl MangaDto {
    pub(crate) fn matches(&self, words: &[String]) -> bool {
        self.alt_titles
            .iter()
            .chain(std::iter::once(&self.title))
            .any(|title| {
                let lower = title.to_lowercase();
                words.iter().all(|word| lower.contains(word))
            })
    }

    pub(crate) fn to_smanga(&self, image_url: &str) -> SManga {
        let cover_path = self
            .cover
            .split_once(".r2.dev/")
            .map_or(self.cover.as_str(), |(_, rest)| rest);
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(format!("{image_url}/{cover_path}-480.jpg")),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ImageDto {
    pub(crate) src: String,
}

#[derive(Clone, Deserialize)]
pub(crate) struct GenreDto {
    pub(crate) name: String,
    pub(crate) slug: String,
}
