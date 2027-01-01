use ext_common::api::{Page, SChapter, SManga, SourceError, UpdateStrategy};
use serde_json::{Map, Value};

use crate::proto::Message;

const STATUS_UNKNOWN: i32 = 0;
const UNNUMBERED: f32 = -1.0;

#[derive(Clone)]
pub(crate) struct Tag {
    pub id: i32,
    pub name: String,
}

#[derive(Clone, Default)]
pub(crate) struct SearchParameter {
    pub genres: Vec<Tag>,
    pub themes: Vec<Tag>,
    pub highlights: Vec<Tag>,
    pub ratings: Vec<Tag>,
}

pub(crate) struct SeriesEntry {
    pub id: i32,
    pub cover: Option<String>,
    pub name: String,
    pub views: Option<i64>,
    pub upload_time: Option<i64>,
    pub languages: Vec<String>,
}

impl SeriesEntry {
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.name.clone()),
            thumbnail_url: self.cover.clone(),
            author: None,
            artist: None,
            description: None,
            genre: None,
            status: STATUS_UNKNOWN,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

fn malformed(what: &str) -> SourceError {
    SourceError::Other(format!("malformed response: {what}"))
}

fn int32(value: Option<i64>) -> i32 {
    value
        .and_then(|number| i32::try_from(number).ok())
        .unwrap_or(0)
}

pub(crate) fn series_entries(
    root: &Message<'_>,
    field: u32,
) -> Result<Vec<SeriesEntry>, SourceError> {
    let Some(all) = root.message(field)? else {
        return Ok(Vec::new());
    };
    all.messages(1)?
        .iter()
        .map(|list| {
            let series = list
                .message(1)?
                .ok_or_else(|| malformed("series without details"))?;
            Ok(SeriesEntry {
                id: int32(series.int(1)),
                cover: series.string(2),
                name: series.string(3).unwrap_or_default(),
                views: series.int(7),
                upload_time: series.int(9),
                languages: list.strings(2),
            })
        })
        .collect()
}

fn tags(message: &Message<'_>, field: u32) -> Result<Vec<Tag>, SourceError> {
    message
        .messages(field)?
        .iter()
        .map(|tag| {
            Ok(Tag {
                id: int32(tag.int(1)),
                name: tag.string(2).unwrap_or_default(),
            })
        })
        .collect()
}

pub(crate) fn search_parameters(
    root: &Message<'_>,
) -> Result<Option<SearchParameter>, SourceError> {
    let Some(parameters) = root.message(21)? else {
        return Ok(None);
    };
    Ok(Some(SearchParameter {
        genres: tags(&parameters, 2)?,
        themes: tags(&parameters, 3)?,
        highlights: tags(&parameters, 4)?,
        ratings: tags(&parameters, 5)?,
    }))
}

pub(crate) fn details(root: &Message<'_>) -> Result<SManga, SourceError> {
    let entry = root
        .message(50)?
        .ok_or_else(|| malformed("missing title entry"))?;
    let details = entry
        .message(1)?
        .ok_or_else(|| malformed("missing title details"))?;
    let genres: Vec<String> = tags(&details, 4)?.into_iter().map(|tag| tag.name).collect();
    Ok(SManga {
        url: String::new(),
        title: Some(details.string(2).unwrap_or_default()),
        thumbnail_url: details.string(1),
        author: details.string(3),
        artist: None,
        description: details.string(7),
        genre: non_empty(genres.join(", ")),
        status: STATUS_UNKNOWN,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

fn non_empty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

pub(crate) fn chapters(root: &Message<'_>, title_id: &str) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters = Vec::new();
    if let Some(entry) = root.message(60)? {
        for group in entry.messages(2)? {
            for item in group.messages(2)? {
                let Some(id) = item.int(3) else {
                    continue;
                };
                let mut memo = Map::new();
                memo.insert("titleId".to_owned(), Value::String(title_id.to_owned()));
                chapters.push(SChapter {
                    url: id.to_string(),
                    name: item.string(2).unwrap_or_default(),
                    chapter_number: chapter_number(&item.string(1).unwrap_or_default())?,
                    scanlator: None,
                    date_upload: 0,
                    memo,
                    ..Default::default()
                });
            }
        }
    }
    fix_extra_chapter_numbers(&mut chapters);
    chapters.reverse();
    Ok(chapters)
}

fn chapter_number(raw: &str) -> Result<f32, SourceError> {
    let Some(numbers) = raw.strip_prefix('#') else {
        return Ok(UNNUMBERED);
    };
    let text = if numbers.contains(',') {
        numbers.split(',').next().unwrap_or_default().to_owned()
    } else if numbers.contains('-') {
        let mut parts = numbers.splitn(2, '-');
        let head = parts.next().unwrap_or_default();
        match parts.next() {
            Some(tail) if tail.len() < 3 => format!("{head}.{tail}"),
            _ => head.to_owned(),
        }
    } else {
        numbers.to_owned()
    };
    text.parse::<f32>()
        .map_err(|error| SourceError::Other(format!("chapter number {raw}: {error}")))
}

fn fix_extra_chapter_numbers(chapters: &mut [SChapter]) {
    let second = chapters.get(1).map(|chapter| chapter.chapter_number);
    let mut previous: Option<f32> = None;
    for chapter in chapters.iter_mut() {
        if chapter.chapter_number.to_bits() == UNNUMBERED.to_bits() {
            chapter.chapter_number = match (previous, second) {
                (Some(before), _) => before + 0.01,
                (None, Some(after)) => after - 0.01,
                (None, None) => 0.0,
            };
        }
        previous = Some(chapter.chapter_number);
    }
}

pub(crate) fn pages(root: &Message<'_>) -> Result<Vec<Page>, SourceError> {
    let viewer = root
        .message(70)?
        .ok_or_else(|| malformed("missing viewer"))?;
    let key = viewer.string(7).unwrap_or_default();
    let iv = viewer.string(8).unwrap_or_default();
    viewer
        .messages(1)?
        .iter()
        .enumerate()
        .map(|(index, page)| {
            let image = page.string(1).unwrap_or_default();
            Ok(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{image}#{key}:{iv}")),
                music_key: None,
            })
        })
        .collect()
}

pub(crate) fn access_token(root: &Message<'_>) -> Result<String, SourceError> {
    let token = root
        .message(170)?
        .ok_or_else(|| malformed("missing token"))?;
    token
        .string(1)
        .ok_or_else(|| malformed("missing access token"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_numbers_follow_the_site_notation() {
        assert_eq!(chapter_number("#12").ok(), Some(12.0));
        assert_eq!(chapter_number("#12,5").ok(), Some(12.0));
        assert_eq!(chapter_number("#12-5").ok(), Some(12.5));
        assert_eq!(chapter_number("#12-125").ok(), Some(12.0));
        assert_eq!(chapter_number("Extra").ok(), Some(-1.0));
        assert!(chapter_number("#abc").is_err());
    }

    fn chapter(number: f32) -> SChapter {
        SChapter {
            url: String::new(),
            name: String::new(),
            chapter_number: number,
            scanlator: None,
            date_upload: 0,
            memo: Map::new(),
            ..Default::default()
        }
    }

    #[test]
    fn unnumbered_chapters_borrow_from_their_neighbours() {
        let mut chapters = vec![chapter(-1.0), chapter(5.0), chapter(-1.0), chapter(-1.0)];
        fix_extra_chapter_numbers(&mut chapters);
        let expected = [4.99_f32, 5.0, 5.01, 5.02];
        for (chapter, want) in chapters.iter().zip(expected) {
            assert!((chapter.chapter_number - want).abs() < 1e-4);
        }
    }
}
