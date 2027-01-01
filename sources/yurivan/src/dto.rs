use ext_common::api::{SChapter, SManga};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::markdown::MarkdownDescription;

pub(crate) const MEMO_STORY_ID: &str = "storyId";
pub(crate) const MEMO_CHAPTER_INDEX: &str = "chapterIndex";

#[derive(Deserialize)]
pub(crate) struct FeedResponse {
    pub data: FeedData,
}

#[derive(Deserialize)]
pub(crate) struct FeedData {
    pub items: Vec<FeedItem>,
    #[serde(rename = "has_more")]
    pub has_more: bool,
}

#[derive(Deserialize)]
pub(crate) struct FeedItem {
    id: String,
    title: String,
    #[serde(rename = "thumb_url", default)]
    thumb_url: Option<String>,
}

impl FeedItem {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.thumb_url.clone(),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct LdJsonScript {
    pub children: String,
}

#[derive(Deserialize)]
pub(crate) struct ComicSeriesDto {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    image: Option<String>,
    #[serde(default)]
    keywords: Option<String>,
    #[serde(rename = "creativeWorkStatus", default)]
    creative_work_status: Option<String>,
    #[serde(default)]
    author: Option<PersonDto>,
    #[serde(rename = "aggregateRating", default)]
    aggregate_rating: Option<RatingDto>,
}

impl ComicSeriesDto {
    #[must_use]
    pub(crate) fn to_smanga(&self, id: &str) -> SManga {
        let status = match self.creative_work_status.as_deref().map(str::to_lowercase) {
            Some(ref value) if value == "ongoing" => 1,
            Some(ref value) if value == "completed" => 2,
            _ => 0,
        };
        let mut builder = MarkdownDescription::default();
        if let Some(rating) = &self.aggregate_rating {
            builder.rating(rating.rating_value, 5.0, Some(rating.rating_count));
        }
        builder.separator();
        builder.description(self.description.as_deref());
        SManga {
            url: id.to_owned(),
            title: Some(self.name.clone()),
            thumbnail_url: self.image.clone(),
            author: self.author.as_ref().map(|person| person.name.clone()),
            rating: self
                .aggregate_rating
                .as_ref()
                .map(|r| r.rating_value)
                .and_then(|score| {
                    ext_common::metadata::rating_from_scale(
                        score,
                        5.0,
                        self.aggregate_rating
                            .as_ref()
                            .and_then(|r| i32::try_from(r.rating_count).ok()),
                    )
                }),
            genres: self
                .keywords
                .iter()
                .flat_map(|s| s.split(','))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
            genre: self.keywords.clone(),
            status,
            description: builder.build(),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct PersonDto {
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct RatingDto {
    #[serde(rename = "ratingValue")]
    rating_value: f64,
    #[serde(rename = "ratingCount")]
    rating_count: i64,
}

#[derive(Deserialize)]
pub(crate) struct ChapterListDto {
    #[serde(rename = "storyId")]
    story_id: String,
    chapters: Vec<ChapterDto>,
}

impl ChapterListDto {
    #[must_use]
    pub(crate) fn to_schapters(&self) -> Vec<SChapter> {
        let mut chapters: Vec<&ChapterDto> = self.chapters.iter().collect();
        chapters.sort_by_key(|chapter| -chapter.chapter_index);
        chapters
            .into_iter()
            .map(|chapter| chapter.to_schapter(&self.story_id))
            .collect()
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    id: String,
    #[serde(rename = "chapter_index")]
    chapter_index: i64,
    #[serde(default)]
    title: Option<String>,
    #[serde(rename = "created_at", default)]
    created_at: Option<String>,
}

impl ChapterDto {
    fn to_schapter(&self, story_id: &str) -> SChapter {
        let name = self
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
            .map_or_else(
                || format!("Chapter {}", self.chapter_index + 1),
                str::to_owned,
            );
        let mut memo = Map::new();
        memo.insert(MEMO_STORY_ID.to_owned(), Value::from(story_id));
        memo.insert(
            MEMO_CHAPTER_INDEX.to_owned(),
            Value::from(self.chapter_index),
        );
        SChapter {
            url: self.id.clone(),
            name,
            date_upload: crate::markdown::parse_instant(self.created_at.as_deref()),
            memo,
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ReaderChapterResponse {
    chapter: ReaderChapterDto,
}

impl ReaderChapterResponse {
    #[must_use]
    pub(crate) fn to_pages(&self) -> Vec<ext_common::api::Page> {
        self.chapter
            .pages
            .iter()
            .enumerate()
            .map(|(index, page)| ext_common::api::Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.url.clone()),
                music_key: None,
            })
            .collect()
    }
}

#[derive(Deserialize)]
pub(crate) struct ReaderChapterDto {
    pages: Vec<PageDto>,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    url: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_names_fall_back_to_the_index() {
        let chapters: ChapterListDto = serde_json::from_str(
            r#"{"storyId":"s","chapters":[
                {"id":"a","chapter_index":1,"title":"Chapter 09","created_at":"2026-05-24T13:06:12.516952+00:00"},
                {"id":"b","chapter_index":7,"title":"  "},
                {"id":"c","chapter_index":3}
            ]}"#,
        )
        .unwrap_or_else(|error| panic!("{error}"));
        let built = chapters.to_schapters();
        let names: Vec<&str> = built.iter().map(|chapter| chapter.name.as_str()).collect();
        assert_eq!(names, ["Chapter 8", "Chapter 4", "Chapter 09"]);
        assert_eq!(
            *built.get(2).unwrap().memo.get(MEMO_CHAPTER_INDEX).unwrap(),
            1
        );
        assert_eq!(built.get(2).unwrap().date_upload, 1_779_627_972_516);
    }
}
