use url::Url;

use crate::filters::genre_key;

#[derive(serde::Deserialize)]
pub(crate) struct SeriesListDto {
    pub series: Vec<SeriesDto>,
}

#[derive(Clone, serde::Deserialize)]
pub(crate) struct SeriesDto {
    pub title: String,
    #[serde(rename = "alt_titles")]
    pub alt_titles: String,
    pub slug: String,
    pub genres: Vec<String>,
    pub author: String,
    pub status: String,
    pub cover: String,
}

#[derive(serde::Deserialize)]
pub(crate) struct SeriesDataDto {
    pub chapters: Vec<String>,
    pub stats: StatsDto,
}

impl SeriesDataDto {
    pub(crate) fn views(&self) -> i64 {
        self.stats.views
    }

    pub(crate) fn last_update(&self) -> &str {
        self.stats.last_update.as_deref().unwrap_or_default()
    }

    pub(crate) fn chapter_count(&self) -> usize {
        self.chapters.len()
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct StatsDto {
    pub views: i64,
    #[serde(rename = "last_update")]
    pub last_update: Option<String>,
}

impl SeriesDto {
    pub(crate) fn matches(&self, term: &str, status: Option<&str>, genres: &[String]) -> bool {
        let keys: Vec<String> = self.genres.iter().map(|genre| genre_key(genre)).collect();
        [&self.title, &self.author, &self.alt_titles]
            .iter()
            .any(|field| field.to_lowercase().contains(term))
            && status.is_none_or(|status| self.status.to_lowercase() == status)
            && genres.iter().all(|genre| keys.contains(genre))
    }

    pub(crate) fn thumbnail(&self, cdn: &Url) -> Option<String> {
        cdn.join(&self.cover).ok().map(Into::into)
    }

    pub(crate) fn url(&self) -> String {
        format!("/manga/{}", self.slug)
    }
}
