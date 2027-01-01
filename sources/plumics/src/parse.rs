use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde_json::Map;

use crate::date::parse_instant;
use crate::dto::{Chapter, Project, ProjectDetails};
use crate::markdown::Builder;

const CATEGORIES: &[(&str, &str)] = &[
    ("manga", "Manga"),
    ("comics", "Comics"),
    ("webtoon", "Webtoon"),
    ("bd", "BD"),
];

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

pub(crate) fn project_to_manga(project: &Project, base_url: &str) -> SManga {
    SManga {
        url: format!("/{}/{}", project.category, project.slug),
        title: Some(project.name.clone()),
        thumbnail_url: storage_url(project.cover.as_deref(), base_url),
        ..empty_manga()
    }
}

pub(crate) fn details_to_manga(project: &ProjectDetails, base_url: &str) -> SManga {
    let creator = project
        .author_name
        .clone()
        .or_else(|| project.author.as_ref().map(|author| author.name.clone()));
    let publisher = project
        .user
        .as_ref()
        .map(|user| user.name.as_str())
        .filter(|name| Some(*name) != creator.as_deref());
    let mut genre_parts: Vec<String> = vec![category_label(&project.category)];
    genre_parts.extend(
        project
            .genre
            .as_deref()
            .unwrap_or_default()
            .split(',')
            .map(str::to_owned),
    );
    let genre = genre_parts
        .into_iter()
        .filter(|part| !part.trim().is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    let rating = project
        .rating
        .filter(|_| project.reviews_count.unwrap_or(0) > 0);
    let description = Builder::new()
        .rating(rating, 5, project.reviews_count)
        .description(project.description.as_deref())
        .field("Publisher", publisher)
        .build();
    SManga {
        url: format!("/{}/{}", project.category, project.slug),
        title: Some(project.name.clone()),
        artist: None,
        rating: rating.map(f64::from).and_then(|score| {
            ext_common::metadata::rating_from_scale(score, 5.0, project.reviews_count)
        }),
        extra_info: [("Publisher", publisher.map(str::to_owned))]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|v| !v.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.into(),
                        value,
                    })
            })
            .collect(),
        author: creator,
        description,
        genre: Some(genre),
        status: status_code(project.status.as_deref()),
        thumbnail_url: storage_url(project.cover.as_deref(), base_url),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

pub(crate) fn single_chapter(project: &ProjectDetails) -> SChapter {
    SChapter {
        url: format!("/reader/p/{}", project.id),
        name: "Chapter".to_owned(),
        chapter_number: -1.0,
        scanlator: None,
        date_upload: parse_instant(project.created_at.as_deref()),
        memo: Map::new(),
        ..Default::default()
    }
}

pub(crate) fn chapter_to_schapter(chapter: &Chapter) -> SChapter {
    let mut name = String::new();
    if chapter.coins > 0 {
        name.push_str("🔒 ");
    }
    name.push_str("Chapter ");
    name.push_str(&chapter_number_text(chapter.number));
    if let Some(title) = chapter.title.as_deref()
        && !title.trim().is_empty()
    {
        name.push_str(": ");
        name.push_str(title.trim());
    }
    SChapter {
        content_access: if chapter.coins > 0 {
            ext_common::api::ContentAccess::Locked
        } else {
            ext_common::api::ContentAccess::Open
        },
        url: format!("/reader/c/{}", chapter.id),
        name,
        number: Some(ext_common::metadata::chapter_number_string(chapter.number)),
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "Only the legacy chapter_number field requires f32"
        )]
        chapter_number: chapter.number as f32,
        scanlator: None,
        date_upload: parse_instant(chapter.published_at.as_deref()),
        memo: Map::new(),
        ..Default::default()
    }
}

fn empty_manga() -> SManga {
    SManga {
        url: String::new(),
        title: None,
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: STATUS_UNKNOWN,
        thumbnail_url: None,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn category_label(category: &str) -> String {
    CATEGORIES
        .iter()
        .find(|(key, _)| *key == category)
        .map_or_else(|| category.to_owned(), |(_, label)| (*label).to_owned())
}

fn storage_url(cover: Option<&str>, base_url: &str) -> Option<String> {
    cover.map(|cover| format!("{base_url}/storage/{cover}"))
}

fn status_code(status: Option<&str>) -> i32 {
    match status {
        Some("ongoing") => STATUS_ONGOING,
        Some("completed") => STATUS_COMPLETED,
        Some("paused") => STATUS_ON_HIATUS,
        _ => STATUS_UNKNOWN,
    }
}

fn chapter_number_text(number: f64) -> String {
    let text = format!("{number}");
    text.strip_suffix(".0")
        .map_or_else(|| text.clone(), str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_the_project_status() {
        assert_eq!(status_code(Some("ongoing")), 1);
        assert_eq!(status_code(Some("completed")), 2);
        assert_eq!(status_code(Some("paused")), 6);
        assert_eq!(status_code(Some("cancelled")), 0);
        assert_eq!(status_code(None), 0);
    }

    #[test]
    fn names_a_chapter_like_the_site_does() {
        let chapter: Chapter = serde_json::from_str(
            r#"{"id":366,"number":21,"title":"  À l'autre bout du fil... ","coins":40}"#,
        )
        .expect("chapter");
        let chapter = chapter_to_schapter(&chapter);
        assert_eq!(chapter.url, "/reader/c/366");
        assert_eq!(chapter.name, "🔒 Chapter 21: À l'autre bout du fil...");
        assert_eq!(chapter.chapter_number, 21.0);
        let plain: Chapter = serde_json::from_str(r#"{"id":1409,"number":0.5}"#).expect("chapter");
        let plain = chapter_to_schapter(&plain);
        assert_eq!(plain.name, "Chapter 0.5");
    }

    #[test]
    fn keeps_the_genre_order_and_skips_blanks() {
        let project: ProjectDetails = serde_json::from_str(
            r#"{"id":1,"name":"N","slug":"s_1","category":"manga","lang":"en","genre":"Romance,,Comedy","chapter_mode":true}"#,
        )
        .expect("project");
        let manga = details_to_manga(&project, "https://plumics.com");
        assert_eq!(manga.url, "/manga/s_1");
        assert_eq!(manga.genre.as_deref(), Some("Manga, Romance, Comedy"));
        assert_eq!(manga.status, 0);
        assert!(manga.description.is_none());
    }
}
