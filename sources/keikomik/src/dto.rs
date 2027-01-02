use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::Map;

use crate::markdown;

#[derive(Deserialize)]
pub(crate) struct ListDto {
    pub data: Vec<ComicDto>,
    #[serde(rename = "hasNextPage")]
    pub has_next_page: bool,
}

#[derive(Deserialize)]
pub(crate) struct ComicDto {
    slug: String,
    name: String,
    image: Option<String>,
}

impl ComicDto {
    #[must_use]
    pub(crate) fn into_manga(self) -> SManga {
        SManga {
            url: format!("/komik/{}", self.slug),
            title: Some(self.name),
            thumbnail_url: self.image,
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct SeriesPageDto {
    item: SeriesDto,
    #[serde(rename = "komikList")]
    komik_list: Vec<ChapterDto>,
}

impl SeriesPageDto {
    #[must_use]
    pub(crate) fn into_manga(self) -> SManga {
        self.item.into_manga()
    }

    #[must_use]
    pub(crate) fn to_chapters(&self) -> Vec<SChapter> {
        self.komik_list
            .iter()
            .map(|chapter| chapter.to_chapter(&self.item.slug))
            .collect()
    }
}

#[derive(Deserialize)]
struct SeriesDto {
    slug: String,
    name: String,
    name2: Option<String>,
    image: Option<String>,
    author: Option<String>,
    description: Option<String>,
    status: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    rilis: Option<String>,
    rate: Option<f64>,
    #[serde(default)]
    genre: Vec<String>,
    #[serde(default)]
    themes: Vec<String>,
    #[serde(default)]
    demographic: Vec<String>,
}

impl SeriesDto {
    fn into_manga(self) -> SManga {
        let genres = self
            .genre
            .iter()
            .chain(&self.themes)
            .chain(&self.demographic)
            .fold(Vec::new(), |mut genres: Vec<String>, genre| {
                if !genres.iter().any(|existing| existing == genre) {
                    genres.push(genre.clone());
                }
                genres
            });
        let mut seen_alts = std::collections::HashSet::new();
        let alt_titles: Vec<String> = self
            .name2
            .as_deref()
            .into_iter()
            .flat_map(|names| names.split(','))
            .map(str::trim)
            .filter(|alt| {
                !alt.is_empty()
                    && !alt.eq_ignore_ascii_case(&self.name)
                    && seen_alts.insert(alt.to_lowercase())
            })
            .map(str::to_owned)
            .collect();
        let description = markdown::build(vec![
            markdown::Section::Inline(markdown::info_line(&[
                self.kind.as_deref(),
                self.rilis.as_deref(),
            ])),
            markdown::Section::Block(self.description.map(|text| {
                let text = text.trim();
                markdown::escape_markdown(text)
            })),
        ]);
        SManga {
            url: format!("/komik/{}", self.slug),
            title: Some(self.name),
            thumbnail_url: self.image,
            artist: None,
            author: self.author.filter(|author| !author.trim().is_empty()),
            original_language: self
                .kind
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            rating: self
                .rate
                .and_then(|score| ext_common::metadata::rating_from_scale(score, 10.0, None)),
            alt_titles,
            description,
            genre: None,
            genres,
            status: match self.status.as_deref().map(str::to_lowercase).as_deref() {
                Some("ongoing") => 1,
                Some("completed") => 2,
                Some("hiatus") => 6,
                _ => 0,
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct ChapterDto {
    id: f64,
    #[serde(rename = "CreateAt")]
    create_at: Option<i64>,
}

impl ChapterDto {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "SChapter.chapter_number is f32"
    )]
    fn to_chapter(&self, slug: &str) -> SChapter {
        let number = chapter_number_text(self.id);
        let chapter_number = self.id as f32;
        SChapter {
            url: format!("/chapter/{slug}-chapter-{number}"),
            name: format!("Chapter {number}"),
            number: Some(ext_common::metadata::chapter_number_string(self.id)),
            chapter_number,
            scanlator: None,
            date_upload: self.create_at.unwrap_or(0),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterPageDto {
    #[serde(rename = "subItem")]
    sub_item: ChapterImagesDto,
}

#[derive(Deserialize)]
struct ChapterImagesDto {
    #[serde(default)]
    img: Vec<String>,
}

impl ChapterPageDto {
    #[must_use]
    pub(crate) fn images(&self) -> &[String] {
        &self.sub_item.img
    }
}

fn chapter_number_text(id: f64) -> String {
    let text = format!("{id}");
    text.strip_suffix(".0")
        .map_or_else(|| text.clone(), ToOwned::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_chapter_ids_lose_the_decimal() {
        assert_eq!(chapter_number_text(945.0), "945");
        assert_eq!(chapter_number_text(945.5), "945.5");
        assert_eq!(chapter_number_text(12.25), "12.25");
    }

    #[test]
    fn chapters_name_their_number() {
        let dto = ChapterDto {
            id: 813.0,
            create_at: Some(1_769_899_680_640),
        };
        let chapter = dto.to_chapter("magic-emperor");
        assert_eq!(chapter.url, "/chapter/magic-emperor-chapter-813");
        assert_eq!(chapter.name, "Chapter 813");
        assert_eq!(chapter.date_upload, 1_769_899_680_640);
    }

    #[test]
    fn series_merge_the_tag_lists() {
        let series: SeriesDto = serde_json::from_value(serde_json::json!({
            "slug": "magic-emperor",
            "name": "Magic Emperor",
            "genre": ["Action", "Fantasy"],
            "themes": ["Magic", "Action"],
            "demographic": ["Shounen"],
        }))
        .unwrap();
        assert_eq!(
            series.into_manga().genres,
            vec!["Action", "Fantasy", "Magic", "Shounen"]
        );
    }
}
