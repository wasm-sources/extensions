use serde_json::Map;

use ext_common::api::{SChapter, SManga, SourceError, UpdateStrategy};

use crate::dto::{ChapterDto, ComicDto};

pub(crate) fn popular_manga(comic: &ComicDto) -> SManga {
    SManga {
        url: comic.url.clone(),
        title: Some(comic.title.clone()),
        thumbnail_url: Some(comic.thumbnail.clone()),
        ..SManga::default()
    }
}

pub(crate) fn latest_mangas(comics: &[ComicDto]) -> Vec<SManga> {
    let mut with_last: Vec<&ComicDto> = comics
        .iter()
        .filter(|comic| comic.last_chapter.is_some())
        .collect();
    with_last.sort_by(|a, b| published(a).cmp(published(b)).reverse());
    with_last.into_iter().take(10).map(popular_manga).collect()
}

fn published(comic: &ComicDto) -> &str {
    comic
        .last_chapter
        .as_ref()
        .map_or("", |chapter| chapter.published_on.as_str())
}

pub(crate) fn manga_details(comic: &ComicDto) -> SManga {
    SManga {
        title: Some(comic.title.clone()),
        thumbnail_url: Some(comic.thumbnail.clone()),
        artist: comic.artist.clone(),
        author: comic.author.clone(),
        description: comic.description.clone(),
        genre: None,
        genres: comic
            .genres
            .iter()
            .map(|genre| genre.name.clone())
            .collect(),
        status: status(comic.status.as_deref()),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..SManga::default()
    }
}

pub(crate) fn chapter(entry: &ChapterDto) -> Result<SChapter, SourceError> {
    let ch_num = chapter_number(entry.chapter, entry.subchapter)?;
    let number = if ch_num >= 0.0 && ch_num.is_finite() {
        Some(ext_common::metadata::chapter_number_string(f64::from(
            ch_num,
        )))
    } else {
        Some("nan".to_owned())
    };
    Ok(SChapter {
        url: entry.url.clone(),
        name: entry.full_title.clone(),
        chapter_number: ch_num,
        number,
        scanlator: None,
        scanlators: entry
            .teams
            .iter()
            .flatten()
            .map(|team| team.name.clone())
            .collect(),
        date_upload: date(entry.published_on.as_str()),
        memo: Map::new(),
        ..Default::default()
    })
}

fn chapter_number(chapter: Option<i64>, subchapter: Option<i64>) -> Result<f32, SourceError> {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "Kotlin Int.toFloat() rounds to the nearest f32, same as this cast"
    )]
    let whole = chapter.unwrap_or(-1) as f32;
    let sub = subchapter.map_or_else(|| "0".to_owned(), |value| value.to_string());
    let fraction: f32 = format!("0.{sub}")
        .parse()
        .map_err(|error| SourceError::Other(format!("invalid subchapter: {error}")))?;
    Ok(whole + fraction)
}

fn status(raw: Option<&str>) -> i32 {
    let Some(raw) = raw else {
        return 0;
    };
    let prefix: String = raw.chars().take(7).collect();
    match prefix.as_str() {
        "In cors" | "On goin" => 1,
        "Complet" | "Conclus" | "Conclud" => 2,
        "Licenzi" | "License" => 3,
        _ => 0,
    }
}

fn date(raw: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comic(published_on: &str) -> ComicDto {
        ComicDto {
            artist: None,
            author: None,
            chapters: Vec::new(),
            description: None,
            genres: Vec::new(),
            last_chapter: Some(ChapterDto {
                chapter: Some(1),
                full_title: String::new(),
                pages: Vec::new(),
                published_on: published_on.to_owned(),
                subchapter: None,
                teams: Vec::new(),
                url: String::new(),
            }),
            status: None,
            title: published_on.to_owned(),
            thumbnail: String::new(),
            url: String::new(),
        }
    }

    #[test]
    fn latest_takes_ten_newest_first() {
        let comics: Vec<ComicDto> = (1..=12)
            .map(|month| comic(&format!("2026-{month:02}-01T00:00:00.000000Z")))
            .collect();
        let mangas = latest_mangas(&comics);
        assert_eq!(mangas.len(), 10);
        assert_eq!(
            mangas.first().and_then(|manga| manga.title.as_deref()),
            Some("2026-12-01T00:00:00.000000Z")
        );
        assert_eq!(
            mangas.last().and_then(|manga| manga.title.as_deref()),
            Some("2026-03-01T00:00:00.000000Z")
        );
    }

    #[test]
    fn latest_skips_comics_without_a_last_chapter() {
        let mut comics = vec![comic("2026-01-01T00:00:00.000000Z")];
        comics.push(ComicDto {
            last_chapter: None,
            ..comic("2026-02-01T00:00:00.000000Z")
        });
        assert_eq!(latest_mangas(&comics).len(), 1);
    }

    #[test]
    fn chapter_numbers_follow_the_original_float_math() {
        assert_eq!(chapter_number(Some(157), None), Ok(157.0));
        assert_eq!(chapter_numbers_bits(Some(40), Some(5)), 40.5f32.to_bits());
        assert_eq!(chapter_numbers_bits(None, None), (-1.0f32).to_bits());
        assert_eq!(chapter_numbers_bits(Some(3), Some(10)), 3.1f32.to_bits());
        assert!(chapter_number(Some(1), Some(-2)).is_err());
    }

    fn chapter_numbers_bits(chapter: Option<i64>, subchapter: Option<i64>) -> u32 {
        chapter_number(chapter, subchapter).map_or(0, f32::to_bits)
    }

    #[test]
    fn status_prefixes_match_the_original() {
        assert_eq!(status(Some("In corso")), 1);
        assert_eq!(status(Some("On going")), 1);
        assert_eq!(status(Some("Ongoing")), 0);
        assert_eq!(status(Some("Completo")), 2);
        assert_eq!(status(Some("Concluso")), 2);
        assert_eq!(status(Some("Licenziato")), 3);
        assert_eq!(status(Some("Terminé")), 0);
        assert_eq!(status(None), 0);
    }

    #[test]
    fn dates_are_iso_instants_in_milliseconds() {
        assert_eq!(date("2026-05-09T15:54:00.000000Z"), 1_778_342_040_000);
        assert_eq!(date(""), 0);
        assert_eq!(date("not a date"), 0);
    }
}
