use std::collections::HashSet;
use std::iter::once;
use std::ops::RangeInclusive;

use chrono::DateTime;
use ext_common::api::{SChapter, SManga, UpdateStrategy};
use ext_common::markdown::MarkdownDescription;
use serde::Deserialize;
use serde_json::{Map, Value};
use unicode_normalization::UnicodeNormalization;

const COMBINING_MARKS: RangeInclusive<char> = '\u{0300}'..='\u{036f}';

#[derive(Deserialize)]
pub(crate) struct ApiResponse<T> {
    pub data: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Catalogue {
    pub data: Vec<WorkCard>,
    pub meta: Pagination,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Pagination {
    pub has_next: bool,
}

#[derive(Deserialize)]
pub(crate) struct NamedValue {
    pub name: String,
    pub code: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkCard {
    pub id: i64,
    pub title: String,
    pub slug: String,
    pub view_count: i64,
    #[serde(rename = "type")]
    pub kind: NamedValue,
    pub synopsis: Option<String>,
    pub publication_status: Option<NamedValue>,
    pub work_images: Vec<CardImage>,
    pub work_genres: Vec<WorkGenre>,
    pub work_content_warnings: Vec<WorkWarning>,
}

#[derive(Deserialize)]
pub(crate) struct CardImage {
    pub image_type: NamedValue,
    pub image_url: String,
}

#[derive(Deserialize)]
pub(crate) struct WorkGenre {
    pub genre: NamedValue,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkWarning {
    pub content_warning: NamedValue,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkDetails {
    pub id: i64,
    pub title: String,
    pub slug: String,
    pub synopsis: Option<String>,
    pub publication_status: Option<NamedValue>,
    #[serde(rename = "type")]
    pub kind: NamedValue,
    pub work_images: Vec<DetailImage>,
    pub work_content_warnings: Vec<ContentWarning>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DetailImage {
    pub image_type_code: String,
    pub image_url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ContentWarning {
    pub name: String,
    pub min_age: i64,
    pub description: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AlternativeName {
    pub alternative_name: String,
    pub sort_ordex: i64,
}

#[derive(Deserialize)]
pub(crate) struct Scan {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct Joint {
    pub scan: Scan,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkContent {
    pub chapters: Option<Vec<Chapter>>,
    pub volumes: Option<Vec<Volume>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Volume {
    pub order_index: i64,
    pub display_number: Option<String>,
    pub chapters: Vec<Chapter>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Chapter {
    pub id: i64,
    pub title: String,
    pub display_number: String,
    pub order_index: i64,
    pub created_at: Option<String>,
    pub need_lector_images: bool,
}

#[derive(Deserialize)]
pub(crate) struct Reader {
    pub chapter: ReaderChapter,
}

#[derive(Deserialize)]
pub(crate) struct ReaderChapter {
    pub images: Vec<PageImage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageImage {
    pub page_index: i64,
    pub image_url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Home {
    pub new_chapters_mangas: Vec<UpdatedChapter>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdatedChapter {
    pub work_id: i64,
}

impl WorkCard {
    #[must_use]
    pub(crate) fn has_genre(&self, name: &str) -> bool {
        self.work_genres
            .iter()
            .any(|genre| genre.genre.name == name)
    }

    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        let images: Vec<(Option<&str>, &str)> = self
            .work_images
            .iter()
            .map(|image| (image.image_type.code.as_deref(), image.image_url.as_str()))
            .collect();
        let genres = distinct(
            once(self.kind.name.clone())
                .chain(
                    self.work_genres
                        .iter()
                        .map(|genre| genre.genre.name.clone()),
                )
                .chain(
                    self.work_content_warnings
                        .iter()
                        .map(|warning| warning.content_warning.name.clone()),
                ),
        );
        base_manga(
            self.id,
            &self.slug,
            &self.title,
            self.synopsis.clone(),
            pick_thumbnail(&images),
            status(self.publication_status.as_ref()),
            &genres,
        )
    }
}

impl WorkDetails {
    #[must_use]
    pub(crate) fn to_smanga(
        &self,
        genres: &[NamedValue],
        alternatives: &[AlternativeName],
        groups: &[String],
    ) -> SManga {
        let images: Vec<(Option<&str>, &str)> = self
            .work_images
            .iter()
            .map(|image| {
                (
                    Some(image.image_type_code.as_str()),
                    image.image_url.as_str(),
                )
            })
            .collect();
        let tags = distinct(
            once(self.kind.name.clone())
                .chain(genres.iter().map(|genre| genre.name.clone()))
                .chain(
                    self.work_content_warnings
                        .iter()
                        .map(|warning| warning.name.clone()),
                ),
        );
        let mut manga = base_manga(
            self.id,
            &self.slug,
            &self.title,
            None,
            pick_thumbnail(&images),
            status(self.publication_status.as_ref()),
            &tags,
        );
        manga.description = Some(self.description(alternatives, groups));
        manga.original_language = self
            .kind
            .code
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned);
        manga.content_rating = self
            .work_content_warnings
            .iter()
            .map(|warning| warning.min_age)
            .max()
            .map(|age| {
                if age < 13 {
                    ext_common::api::ContentRating::Everyone
                } else if age < 16 {
                    ext_common::api::ContentRating::Teen
                } else if age < 18 {
                    ext_common::api::ContentRating::Mature
                } else {
                    ext_common::api::ContentRating::Adults
                }
            });
        let mut extra_info = Vec::new();
        if !groups.is_empty() {
            extra_info.push(ext_common::api::ExtraInfo {
                label: "Traducción".to_owned(),
                value: groups.join(", "),
            });
        }
        if !self.work_content_warnings.is_empty() {
            extra_info.push(ext_common::api::ExtraInfo {
                label: "Advertencias de contenido".to_owned(),
                value: self
                    .work_content_warnings
                    .iter()
                    .map(|warning| format!("{} ({}+)", warning.name, warning.min_age))
                    .collect::<Vec<_>>()
                    .join(", "),
            });
        }
        manga.extra_info = extra_info;
        let mut sorted: Vec<&AlternativeName> = alternatives.iter().collect();
        sorted.sort_by_key(|alternative| alternative.sort_ordex);
        manga.alt_titles = sorted
            .into_iter()
            .map(|alternative| alternative.alternative_name.clone())
            .collect();
        manga
    }

    fn description(&self, alternatives: &[AlternativeName], groups: &[String]) -> String {
        let mut markdown = MarkdownDescription::default();
        markdown.info(&self.kind.name);
        if let Some(synopsis) = &self.synopsis {
            markdown.description_text(synopsis);
        }
        let translators = groups.join(", ");
        markdown.field("Traducción", Some(translators.as_str()));
        let warnings: Vec<String> = self
            .work_content_warnings
            .iter()
            .map(|warning| {
                once(format!("{} ({}+)", warning.name, warning.min_age))
                    .chain(warning.description.clone())
                    .collect::<Vec<_>>()
                    .join(": ")
            })
            .collect();
        markdown.alt_titles(&warnings, "Advertencias de contenido");
        let mut sorted: Vec<&AlternativeName> = alternatives.iter().collect();
        sorted.sort_by_key(|alternative| alternative.sort_ordex);
        let names: Vec<String> = sorted
            .iter()
            .map(|alternative| alternative.alternative_name.clone())
            .collect();
        markdown.alt_titles(&names, "Nombres alternativos");
        markdown.build().unwrap_or_default()
    }
}

impl WorkContent {
    #[must_use]
    pub(crate) fn to_chapters(
        &self,
        work_id: &str,
        work_slug: &str,
        scanlator: Option<&str>,
    ) -> Vec<SChapter> {
        let mut chapters: Vec<SChapter> =
            lector_chapters(self.chapters.as_deref().unwrap_or_default())
                .into_iter()
                .map(|chapter| chapter.to_schapter(work_id, work_slug, scanlator, None))
                .collect();
        let mut volumes: Vec<&Volume> = self.volumes.iter().flatten().collect();
        volumes.sort_by_key(|volume| volume.order_index);
        for volume in volumes {
            for chapter in lector_chapters(&volume.chapters) {
                chapters.push(chapter.to_schapter(
                    work_id,
                    work_slug,
                    scanlator,
                    volume.display_number.as_deref(),
                ));
            }
        }
        let mut seen = HashSet::new();
        let mut unique: Vec<SChapter> = chapters
            .into_iter()
            .filter(|chapter| seen.insert(chapter.url.clone()))
            .collect();
        unique.reverse();
        unique
    }
}

impl Chapter {
    fn to_schapter(
        &self,
        work_id: &str,
        work_slug: &str,
        scanlator: Option<&str>,
        volume: Option<&str>,
    ) -> SChapter {
        let name = once(volume.map(|volume| format!("Vol. {volume}")))
            .chain([
                Some(format!("Cap. {}", self.display_number)),
                Some(self.title.clone()),
            ])
            .flatten()
            .collect::<Vec<_>>()
            .join(" - ");
        let mut memo = Map::new();
        memo.insert("workId".to_owned(), Value::String(work_id.to_owned()));
        memo.insert("workSlug".to_owned(), Value::String(work_slug.to_owned()));
        memo.insert("slug".to_owned(), Value::String(slugify(&self.title)));
        SChapter {
            url: self.id.to_string(),
            name,
            date_upload: self
                .created_at
                .as_deref()
                .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
                .map_or(0, |instant| instant.timestamp_millis()),
            chapter_number: self.display_number.parse::<f32>().unwrap_or(-1.0),
            number: self
                .display_number
                .parse::<f64>()
                .ok()
                .map(ext_common::metadata::chapter_number_string),
            volume: volume
                .and_then(|value| value.parse::<i32>().ok())
                .map(|value| value.to_string()),
            scanlator: scanlator.map(str::to_owned),
            memo,
            ..Default::default()
        }
    }
}

fn lector_chapters(chapters: &[Chapter]) -> Vec<&Chapter> {
    let mut selected: Vec<&Chapter> = chapters
        .iter()
        .filter(|chapter| chapter.need_lector_images)
        .collect();
    selected.sort_by_key(|chapter| chapter.order_index);
    selected
}

#[must_use]
pub(crate) fn slugify(title: &str) -> String {
    let mut slug = String::new();
    for character in title
        .to_lowercase()
        .nfd()
        .filter(|character| !COMBINING_MARKS.contains(character))
    {
        if character.is_ascii_lowercase() || character.is_ascii_digit() {
            slug.push(character);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.trim_matches('-').to_owned()
}

fn base_manga(
    id: i64,
    slug: &str,
    title: &str,
    description: Option<String>,
    thumbnail_url: Option<String>,
    status: i32,
    genres: &[String],
) -> SManga {
    let mut memo = Map::new();
    memo.insert("slug".to_owned(), Value::String(slug.to_owned()));
    SManga {
        url: id.to_string(),
        title: Some(title.to_owned()),
        artist: None,
        author: None,
        description,
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        status,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo,
        ..Default::default()
    }
}

fn pick_thumbnail(images: &[(Option<&str>, &str)]) -> Option<String> {
    ["card", "cover"].iter().find_map(|wanted| {
        images
            .iter()
            .find(|(code, url)| *code == Some(*wanted) && !url.trim().is_empty())
            .map(|(_, url)| (*url).to_owned())
    })
}

fn status(publication: Option<&NamedValue>) -> i32 {
    match publication.and_then(|value| value.code.as_deref()) {
        Some("finalized") => 2,
        Some("on-broadcast" | "in-translation") => 1,
        _ => 0,
    }
}

fn distinct(values: impl Iterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    values.filter(|value| seen.insert(value.clone())).collect()
}
