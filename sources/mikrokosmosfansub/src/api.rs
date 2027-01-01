use std::collections::HashSet;

use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{ContentRating, ExtraInfo, Page, SChapter, SManga, UpdateStrategy};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use scraper::{Html, Selector};
use serde::Deserialize;
use serde_json::Map;

const ISTANBUL_OFFSET_SECS: i32 = 3 * 3600;
const NOT_IMAGES: &[&str] = &["https://imgbox.com/", "http://www.w3.org/"];

#[derive(Deserialize)]
pub(crate) struct SeriesList {
    pub data: Vec<Series>,
}

#[derive(Deserialize)]
pub(crate) struct Series {
    pub slug: String,
    pub title: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub rating: f32,
    #[serde(default, rename = "isDraft")]
    pub is_draft: bool,
    #[serde(default, rename = "updatedAt")]
    pub updated_at: Option<String>,
    #[serde(default, rename = "coverImage")]
    pub cover_image: Option<String>,
    #[serde(default, rename = "bannerImage")]
    pub banner_image: Option<String>,
    #[serde(default)]
    pub synopsis: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default, rename = "is18Plus")]
    pub is_18_plus: bool,
    #[serde(default, rename = "releaseDay")]
    pub release_day: Option<String>,
    #[serde(default, rename = "releaseYear")]
    pub release_year: Option<String>,
}

impl Series {
    pub(crate) fn to_smanga(&self) -> SManga {
        let mut seen = HashSet::new();
        let mut genres = Vec::new();
        for item in std::iter::once(&self.kind).chain(self.genres.iter()) {
            let key = item.to_lowercase();
            if seen.insert(key) {
                genres.push(item.clone());
            }
        }
        let mut extra_info = Vec::new();
        if let Some(year) = self
            .release_year
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty() && *v != "Bilinmiyor")
        {
            extra_info.push(ExtraInfo {
                label: "Çıkış Yılı".to_owned(),
                value: year.to_owned(),
            });
        }
        if let Some(day) = self
            .release_day
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            extra_info.push(ExtraInfo {
                label: "Yayın Günü".to_owned(),
                value: day.to_owned(),
            });
        }
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_image.clone(),
            banner: self
                .banner_image
                .as_deref()
                .filter(|url| url.starts_with("http"))
                .map(str::to_owned),
            artist: self.artist.clone(),
            author: self.author.clone(),
            description: self.to_description(),
            genre: Some(genres.join(", ")),
            genres,
            status: match self.status.as_deref() {
                Some("Devam Ediyor") => 1,
                Some("Tamamlandı") => 2,
                _ => 0,
            },
            original_language: comic_type_language(&self.kind).map(str::to_owned),
            content_rating: self.is_18_plus.then_some(ContentRating::Adults),
            rating: rating_from_scale(f64::from(self.rating), 10.0, None),
            extra_info,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn to_description(&self) -> Option<String> {
        let synopsis = self.synopsis.as_deref()?;
        let fragment = Html::parse_fragment(synopsis);
        let mut md = MarkdownDescription::default();
        if let Ok(sel) = Selector::parse("#synopsis")
            && let Some(el) = fragment.select(&sel).next()
        {
            md.description_html(&el.inner_html(), "https://mikrokosmos.fans", false);
        } else {
            md.description_text(synopsis);
        }
        md.build()
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterList {
    pub chapters: Vec<Chapter>,
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    pub id: String,
    pub number: f64,
    #[serde(default, rename = "publishedDate")]
    pub published_date: Option<String>,
    pub title: String,
    #[serde(default, rename = "specialTag")]
    pub special_tag: Option<String>,
    #[serde(default)]
    pub images: Vec<String>,
}

impl Chapter {
    pub(crate) fn to_schapter(&self, slug: &str) -> SChapter {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is f32 (ADR-010)"
        )]
        let chapter_number = self.number as f32;
        SChapter {
            url: format!("{slug}/{}", self.id),
            name: self.title.clone(),
            chapter_number,
            number: Some(chapter_number_string(self.number)),
            scanlator: None,
            date_upload: parse_date(self.published_date.as_deref()),
            note: self
                .special_tag
                .as_deref()
                .filter(|tag| !tag.trim().is_empty())
                .map(str::to_owned),
            memo: Map::new(),
            ..Default::default()
        }
    }

    pub(crate) fn to_pages(&self) -> Vec<Page> {
        self.images
            .iter()
            .filter(|url| !NOT_IMAGES.iter().any(|prefix| url.starts_with(prefix)))
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(replace_size_segment(url)),
                music_key: None,
            })
            .collect()
    }
}

fn replace_size_segment(url: &str) -> String {
    if let Some((prefix, last)) = url.rsplit_once('/') {
        if !last.is_empty()
            && let Some(replaced) = replace_trailing_size(prefix)
        {
            return format!("{replaced}/{last}");
        }
        if let Some(replaced) = replace_trailing_size(url) {
            return replaced;
        }
    } else if let Some(replaced) = replace_trailing_size(url) {
        return replaced;
    }
    url.to_owned()
}

fn replace_trailing_size(text: &str) -> Option<String> {
    let delim_idx = text.rfind(['/', '='])?;
    let tail = text.get(delim_idx + 1..)?;
    let digits = tail.strip_prefix('s')?;
    if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        let mut out = String::with_capacity(delim_idx + 3);
        out.push_str(text.get(..=delim_idx)?);
        out.push_str("s0");
        Some(out)
    } else {
        None
    }
}

fn parse_date(date: Option<&str>) -> i64 {
    let Some(date) = date else {
        return 0;
    };
    let head: String = date.chars().take(10).collect();
    let Ok(naive) = NaiveDate::parse_from_str(&head, "%Y-%m-%d") else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(ISTANBUL_OFFSET_SECS) else {
        return 0;
    };
    naive
        .and_hms_opt(0, 0, 0)
        .and_then(|time| offset.from_local_datetime(&time).earliest())
        .map_or(0, |stamp| stamp.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_the_start_of_the_day_in_istanbul() {
        assert_eq!(parse_date(Some("2026-11-10")), 1_794_258_000_000);
        assert_eq!(
            parse_date(Some("2026-11-10T18:08:15.084Z")),
            1_794_258_000_000
        );
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("10.11.2026")), 0);
    }

    #[test]
    fn replaces_blogger_size_segments() {
        assert_eq!(
            replace_size_segment("https://blogger.googleusercontent.com/img/a/s1600/page1.jpg"),
            "https://blogger.googleusercontent.com/img/a/s0/page1.jpg"
        );
        assert_eq!(
            replace_size_segment("https://lh3.googleusercontent.com/abc=s1200"),
            "https://lh3.googleusercontent.com/abc=s0"
        );
        assert_eq!(
            replace_size_segment("https://example.com/s1600/dir/page1.jpg"),
            "https://example.com/s1600/dir/page1.jpg"
        );
    }
}
