use chrono::DateTime;
use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use ext_common::metadata::chapter_number_string;
use scraper::{Html, Selector};
use serde::Deserialize;
use serde_json::Map;
use url::Url;

use crate::markdown::build_description;

#[derive(Deserialize)]
pub(crate) struct MangaListDto {
    pub manga_list: Vec<MangaDto>,
    pub pagi: PagiDto,
}

impl MangaListDto {
    #[must_use]
    pub(crate) fn into_mangas_page(self) -> MangasPage {
        MangasPage {
            mangas: self
                .manga_list
                .into_iter()
                .map(MangaDto::into_s_manga)
                .collect(),
            has_next_page: self.pagi.button.next > 0,
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    #[serde(rename = "manga_id")]
    pub id: i32,
    #[serde(rename = "manga_name")]
    pub name: String,
    #[serde(rename = "manga_cover_img")]
    pub cover_img: Option<String>,
}

impl MangaDto {
    #[must_use]
    pub(crate) fn into_s_manga(self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.name),
            thumbnail_url: self.cover_img,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct PagiDto {
    pub button: ButtonDto,
}

#[derive(Deserialize)]
pub(crate) struct ButtonDto {
    pub next: i32,
}

#[derive(Deserialize)]
pub(crate) struct MangaDetailResponseDto {
    pub detail: MangaDetailDto,
    pub authors: Vec<AuthorDto>,
    pub tags: Vec<TagDto>,
    pub chapters: Vec<ChapterDto>,
}

impl MangaDetailResponseDto {
    #[must_use]
    pub(crate) fn manga_id(&self) -> i32 {
        self.detail.id
    }

    #[must_use]
    pub(crate) fn to_s_manga(&self) -> SManga {
        let author = join_non_empty(self.authors.iter().map(|a| a.author_name.as_str()));
        let genre = {
            let joined = self
                .tags
                .iter()
                .map(|t| to_title_case(&t.tag_name))
                .collect::<Vec<_>>()
                .join(", ");
            (!joined.is_empty()).then_some(joined)
        };
        let status = if self.detail.status { 2 } else { 1 };
        SManga {
            url: self.detail.id.to_string(),
            title: Some(self.detail.name.clone()),
            artist: None,
            author,
            description: build_description(
                self.detail.description.as_deref(),
                self.detail.others_name.as_deref(),
            ),
            alt_titles: clean_alt_titles(self.detail.others_name.as_deref(), &self.detail.name),
            genre,
            status,
            thumbnail_url: self
                .detail
                .cover_img_full
                .clone()
                .or_else(|| self.detail.cover_img.clone()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct MangaDetailDto {
    #[serde(rename = "manga_id")]
    pub id: i32,
    #[serde(rename = "manga_name")]
    pub name: String,
    #[serde(rename = "manga_others_name")]
    pub others_name: Option<String>,
    #[serde(rename = "manga_status")]
    pub status: bool,
    #[serde(rename = "manga_description")]
    pub description: Option<String>,
    #[serde(rename = "manga_cover_img")]
    pub cover_img: Option<String>,
    #[serde(rename = "manga_cover_img_full")]
    pub cover_img_full: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct AuthorDto {
    pub author_name: String,
}

#[derive(Deserialize)]
pub(crate) struct TagDto {
    pub tag_name: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    #[serde(rename = "chapter_title")]
    pub title: Option<String>,
    #[serde(rename = "chapter_number")]
    pub number: f64,
    #[serde(rename = "chapter_date_published")]
    pub date_published: Option<String>,
}

impl ChapterDto {
    #[must_use]
    pub(crate) fn number(&self) -> String {
        format_chapter_number(self.number)
    }

    #[must_use]
    pub(crate) fn to_s_chapter(&self, chapter_url: String) -> SChapter {
        let number_str = self.number();
        let name = self
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
            .map_or_else(
                || format!("Chapter {number_str}"),
                |title| format!("Ch. {number_str} - {title}"),
            );
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is f32 for pre-1.7 compatibility"
        )]
        let chapter_number = if self.number.is_finite() {
            self.number as f32
        } else {
            -1.0
        };
        SChapter {
            url: chapter_url,
            name,
            chapter_number,
            number: Some(chapter_number_string(self.number)),
            scanlator: None,
            date_upload: parse_instant(self.date_published.as_deref()),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterPageResponseDto {
    pub chapter_detail: ChapterPageDto,
}

impl ChapterPageResponseDto {
    pub(crate) fn into_page_list(self) -> Result<Vec<Page>, SourceError> {
        self.chapter_detail.into_page_list()
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterPageDto {
    pub server: String,
    pub chapter_content: String,
}

impl ChapterPageDto {
    pub(crate) fn into_page_list(self) -> Result<Vec<Page>, SourceError> {
        let selector = Selector::parse("img[data-src]")
            .map_err(|error| SourceError::Other(format!("invalid selector: {error}")))?;
        let fragment = Html::parse_fragment(&self.chapter_content);
        let base = Url::parse(&self.server).ok();
        let mut pages = Vec::new();
        for (index, img) in fragment.select(&selector).enumerate() {
            let image_url = img
                .attr("data-src")
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .and_then(|value| base.as_ref().and_then(|b| b.join(value).ok()))
                .map_or_default(String::from);
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            });
        }
        Ok(pages)
    }
}

fn join_non_empty<'a>(items: impl Iterator<Item = &'a str>) -> Option<String> {
    let joined = items.collect::<Vec<_>>().join(", ");
    (!joined.is_empty()).then_some(joined)
}

#[must_use]
fn clean_alt_titles(raw: Option<&str>, title: &str) -> Vec<String> {
    let title_trimmed = title.trim();
    let mut out = Vec::new();
    for part in raw.unwrap_or_default().split([',', ';']) {
        let trimmed = part.trim();
        if !trimmed.is_empty()
            && !trimmed.eq_ignore_ascii_case(title_trimmed)
            && !out.iter().any(|existing: &String| existing == trimmed)
        {
            out.push(trimmed.to_owned());
        }
    }
    out
}

pub(crate) fn format_chapter_number(number: f64) -> String {
    let formatted = number.to_string();
    formatted
        .strip_suffix(".0")
        .unwrap_or(&formatted)
        .to_owned()
}

#[must_use]
pub(crate) fn parse_instant(value: Option<&str>) -> i64 {
    value
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map_or(0, |dt| dt.timestamp_millis())
}

#[must_use]
pub(crate) fn to_title_case(input: &str) -> String {
    input
        .split(' ')
        .map(|word| {
            let lower = word.to_lowercase();
            let mut chars = lower.chars();
            match chars.next() {
                Some(first) => {
                    let mut out = first.to_uppercase().collect::<String>();
                    out.push_str(chars.as_str());
                    out
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_case_capitalizes_each_space_separated_word() {
        assert_eq!(to_title_case("slice of life"), "Slice Of Life");
        assert_eq!(to_title_case("SHOUNEN"), "Shounen");
        assert_eq!(to_title_case("sci-fi"), "Sci-fi");
        assert_eq!(to_title_case(""), "");
    }

    #[test]
    fn chapter_number_and_name_formatting() {
        let plain = ChapterDto {
            title: Some("  ".to_owned()),
            number: 370.0,
            date_published: Some("2026-12-01T16:52:00.000Z".to_owned()),
        };
        let chapter = plain.to_s_chapter("/read/579/chapter-370".to_owned());
        assert_eq!(chapter.name, "Chapter 370");
        assert_eq!(chapter.date_upload, 1_796_143_920_000);

        let titled = ChapterDto {
            title: Some("Final Kick".to_owned()),
            number: 364.2,
            date_published: None,
        };
        let chapter = titled.to_s_chapter("/read/579/chapter-364.2".to_owned());
        assert_eq!(chapter.name, "Ch. 364.2 - Final Kick");
        assert_eq!(chapter.date_upload, 0);
    }

    #[test]
    fn page_list_resolves_data_src_against_server() {
        let dto = ChapterPageDto {
            server: "https://s3.rawuwu.net/".to_owned(),
            chapter_content: r#"<div><img data-src="data/000.webp"/><img src="ignore.webp"/><img data-src="data/001.webp"/></div>"#.to_owned(),
        };
        let pages = dto.into_page_list().unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(pages.first().unwrap().index, 0);
        assert_eq!(
            pages.first().unwrap().image_url.as_deref(),
            Some("https://s3.rawuwu.net/data/000.webp")
        );
        assert_eq!(pages.get(1).unwrap().index, 1);
        assert_eq!(
            pages.get(1).unwrap().image_url.as_deref(),
            Some("https://s3.rawuwu.net/data/001.webp")
        );
    }
}
