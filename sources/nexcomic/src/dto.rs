use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::Map;

#[derive(Deserialize)]
pub(crate) struct SeriesListDto {
    pub data: Vec<SeriesDto>,
}

#[derive(Deserialize)]
pub(crate) struct PopularDto {
    pub data: Vec<PopularEntryDto>,
}

#[derive(Deserialize)]
pub(crate) struct PopularEntryDto {
    pub slug: String,
}

#[derive(Deserialize)]
pub(crate) struct CatalogDto {
    pub series: Vec<SeriesDto>,
    pub chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeriesDto {
    pub slug: String,
    pub title: String,
    #[serde(rename = "type")]
    kind: Option<String>,
    status: Option<String>,
    description: Option<String>,
    #[serde(default)]
    pub alternative_titles: Vec<String>,
    #[serde(default)]
    genres: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    authors: Vec<String>,
    #[serde(default)]
    artists: Vec<String>,
    avatar: Option<AssetDto>,
}

#[derive(Deserialize)]
pub(crate) struct AssetDto {
    url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    id: String,
    pub series_slug: String,
    chapter_number: f64,
    title: Option<String>,
    #[serde(default)]
    pub locked: bool,
    published_at: Option<i64>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterPagesDto {
    pub pages: Vec<PageDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageDto {
    pub page_number: i32,
    pub url: String,
}

impl SeriesDto {
    pub(crate) fn kind_is(&self, kinds: &[String]) -> bool {
        self.kind
            .as_deref()
            .is_some_and(|kind| kinds.iter().any(|value| value == kind))
    }

    pub(crate) fn status_is(&self, statuses: &[String]) -> bool {
        self.status
            .as_deref()
            .is_some_and(|status| statuses.iter().any(|value| value == status))
    }

    pub(crate) fn to_smanga(&self, base_url: &str, initialized: bool) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            artist: join_or_none(&self.artists),
            author: join_or_none(&self.authors),
            description: Some(self.build_description()),
            genre: Some(self.genre_string()),
            status: self.parse_status(),
            thumbnail_url: self
                .avatar
                .as_ref()
                .map(|avatar| format!("{base_url}{}", avatar.url)),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized,
            memo: Map::new(),
            original_language: self
                .kind
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            alt_titles: self.alternative_titles.clone(),
            ..Default::default()
        }
    }

    fn genre_string(&self) -> String {
        let mut out: Vec<&str> = Vec::new();
        for item in self
            .kind
            .iter()
            .map(String::as_str)
            .chain(self.genres.iter().map(String::as_str))
            .chain(self.tags.iter().map(String::as_str))
        {
            if !out.contains(&item) {
                out.push(item);
            }
        }
        out.join(", ")
    }

    fn build_description(&self) -> String {
        let mut description = self.description.clone().unwrap_or_default();
        let alternatives: Vec<&str> = self
            .alternative_titles
            .iter()
            .map(String::as_str)
            .filter(|title| *title != self.title)
            .collect();
        if !alternatives.is_empty() {
            description.push_str("\n\nAlternative Titles:\n");
            description.push_str(&alternatives.join("\n"));
        }
        description.trim().to_owned()
    }

    fn parse_status(&self) -> i32 {
        match self.status.as_deref().map(str::to_lowercase).as_deref() {
            Some("ongoing") => 1,
            Some("completed") => 2,
            Some("hiatus") => 6,
            Some("cancelled") => 5,
            Some("dropped") => 7,
            _ => 0,
        }
    }
}

fn join_or_none(items: &[String]) -> Option<String> {
    (!items.is_empty()).then(|| items.join(", "))
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self) -> SChapter {
        let mut name = format!("Chapter {}", self.chapter_number);
        if let Some(title) = self
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
        {
            name.push_str(" - ");
            name.push_str(title);
        }
        SChapter {
            url: format!(
                "{}/{}",
                self.series_slug,
                self.id
                    .split_once(':')
                    .map_or(self.id.as_str(), |(_, id)| id)
            ),
            name,
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "SChapter.chapter_number is f32"
            )]
            chapter_number: self.chapter_number as f32,
            number: Some(ext_common::metadata::chapter_number_string(
                self.chapter_number,
            )),
            scanlator: None,
            date_upload: self.published_at.unwrap_or(0),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn chapter_name_and_url_follow_the_original() {
        let dto: ChapterDto = serde_json::from_value(json!({
            "id": "series-slug:chapter-7",
            "seriesSlug": "series-slug",
            "chapterNumber": 7,
            "title": "",
            "locked": false,
            "publishedAt": 17
        }))
        .expect("chapter");
        let chapter = dto.to_schapter();
        assert_eq!(chapter.url, "series-slug/chapter-7");
        assert_eq!(chapter.name, "Chapter 7");
        assert_eq!(chapter.date_upload, 17);
        assert!((chapter.chapter_number - 7.0).abs() < f32::EPSILON);
    }

    #[test]
    fn titled_chapters_keep_their_title() {
        let dto: ChapterDto = serde_json::from_value(json!({
            "id": "id:no-prefix",
            "seriesSlug": "s",
            "chapterNumber": 3.5,
            "title": "Bonus"
        }))
        .expect("chapter");
        let chapter = dto.to_schapter();
        assert_eq!(chapter.url, "s/no-prefix");
        assert_eq!(chapter.name, "Chapter 3.5 - Bonus");
        assert_eq!(chapter.date_upload, 0);
    }

    #[test]
    fn series_genres_are_deduplicated_in_order() {
        let dto: SeriesDto = serde_json::from_value(json!({
            "slug": "s",
            "title": "T",
            "type": "Manga",
            "genres": ["Action", "Manga", "Comedy"],
            "tags": ["Comedy", "Ninja"],
            "alternativeTitles": ["T", "Other"]
        }))
        .expect("series");
        assert_eq!(dto.genre_string(), "Manga, Action, Comedy, Ninja");
        let manga = dto.to_smanga("https://example.test", false);
        assert_eq!(
            manga.description.as_deref(),
            Some("Alternative Titles:\nOther")
        );
        assert_eq!(manga.status, 0);
    }
}
