use chrono::DateTime;
use ext_common::api::{ContentAccess, ExtraInfo, SChapter, SManga, UpdateStrategy};
use ext_common::metadata::{chapter_number_string, comic_type_language};
use serde::{Deserialize, Serialize};
use serde_json::Map;
use sha2::{Digest, Sha256};
use url::Url;

#[derive(Deserialize)]
pub(crate) struct ResponseDto<T> {
    pub data: T,
}

#[derive(Deserialize)]
pub(crate) struct ComicListDto {
    pub data: Vec<ComicDto>,
    meta: MetaDto,
}

impl ComicListDto {
    pub(crate) const fn has_next_page(&self) -> bool {
        self.meta.page < self.meta.total_pages
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MetaDto {
    page: i32,
    total_pages: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ComicDto {
    pub slug: String,
    title: String,
    cover: Option<String>,
    #[serde(default)]
    alt_titles: Vec<String>,
    description: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    #[serde(rename = "type")]
    comic_type: Option<String>,
    year: Option<i32>,
    status: Option<String>,
    #[serde(default)]
    genres: Vec<GenreDto>,
    #[serde(default)]
    pub chapters: Vec<ChapterDto>,
}

impl ComicDto {
    pub(crate) fn to_smanga(&self, cdn_url: &str) -> SManga {
        let year_str = self.year.map(|year| year.to_string());
        let extra_info = year_str
            .into_iter()
            .map(|value| ExtraInfo {
                label: "Year".to_owned(),
                value,
            })
            .collect();
        let mut alt_titles = Vec::new();
        let main_title = self.title.trim();
        for alt in &self.alt_titles {
            let trimmed = alt.trim();
            if !trimmed.is_empty()
                && !trimmed.eq_ignore_ascii_case(main_title)
                && !alt_titles.iter().any(|existing| existing == trimmed)
            {
                alt_titles.push(trimmed.to_owned());
            }
        }

        let mut tags = Vec::new();
        if let Some(comic_type) = &self.comic_type {
            tags.push(capitalize_first(&comic_type.to_lowercase()));
        }
        for genre in &self.genres {
            tags.push(genre.name.clone());
        }

        let status = match self.status.as_deref() {
            Some("ONGOING") => 1,
            Some("END") => 2,
            Some("END_SEASON") => 6,
            Some("DROP") => 7,
            _ => 0,
        };

        SManga {
            url: format!("/comic/{}", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: self
                .cover
                .as_deref()
                .and_then(|cover| cdn_cover_url(cdn_url, cover)),
            author: self.author.clone(),
            artist: self.artist.clone(),
            description: self
                .description
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned),
            genre: None,
            genres: tags,
            status,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            alt_titles,
            original_language: self
                .comic_type
                .as_deref()
                .and_then(comic_type_language)
                .map(str::to_owned),
            extra_info,
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct GenreDto {
    pub name: String,
    pub slug: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GenresDto {
    #[expect(
        dead_code,
        reason = "present in Next.js payload schema for type matching"
    )]
    pub page_key: String,
    pub genres: Vec<GenreDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    pub id: String,
    pub number: String,
    title: Option<String>,
    #[serde(default)]
    is_locked: bool,
    published_at: Option<String>,
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self, chapter_url: String) -> SChapter {
        let mut name = String::from("Chapter ");
        name.push_str(&self.number);
        if let Some(title) = self.title.as_deref().filter(|t| !t.trim().is_empty()) {
            name.push_str(": ");
            name.push_str(title);
        }

        let parsed_number = self
            .number
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .unwrap_or(f64::NAN);
        let chapter_number = self
            .number
            .parse::<f32>()
            .ok()
            .filter(|value| value.is_finite())
            .unwrap_or(-1.0);
        let date_upload = self
            .published_at
            .as_deref()
            .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
            .map_or(0, |dt| dt.timestamp_millis());

        SChapter {
            url: chapter_url,
            name,
            chapter_number,
            scanlator: None,
            date_upload,
            memo: Map::new(),
            number: Some(chapter_number_string(parsed_number)),
            content_access: if self.is_locked {
                ContentAccess::Locked
            } else {
                ContentAccess::Open
            },
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChallengeDto {
    pub challenge: String,
    salt: String,
    difficulty: usize,
}

fn to_base36(mut n: u32) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if n == 0 {
        return "0".to_owned();
    }
    let mut buf = Vec::new();
    while n > 0 {
        let rem = usize::try_from(n % 36).unwrap_or(0);
        if let Some(&ch) = DIGITS.get(rem) {
            buf.push(ch);
        }
        n /= 36;
    }
    buf.reverse();
    String::from_utf8(buf).unwrap_or_default()
}

impl ChallengeDto {
    pub(crate) fn solve(&self) -> Option<String> {
        for n in 0_u32..200_000 {
            let nonce = to_base36(n);
            let mut hasher = Sha256::new();
            hasher.update(self.salt.as_bytes());
            hasher.update(b":");
            hasher.update(nonce.as_bytes());
            let digest = hasher.finalize();
            let ok = (0..self.difficulty).all(|digit| {
                digest.get(digit / 2).is_some_and(|&byte| {
                    let nibble = if digit % 2 == 0 {
                        byte >> 4
                    } else {
                        byte & 0x0F
                    };
                    nibble == 0
                })
            });
            if ok {
                return Some(nonce);
            }
        }
        None
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ManifestRequestDto<'a> {
    pub chapter_id: &'a str,
    pub challenge: &'a str,
    pub pow_nonce: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReaderDto {
    pub locked: bool,
    pub reader_ticket: String,
    pub pages: Vec<PageDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageDto {
    pub order: i32,
    pub token: String,
    pub scramble_seed: Option<String>,
}

fn capitalize_first(input: &str) -> String {
    let mut chars = input.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = first.to_uppercase().to_string();
    out.push_str(chars.as_str());
    out
}

pub(crate) fn cdn_cover_url(cdn_url: &str, cover: &str) -> Option<String> {
    let mut url = Url::parse(cdn_url).ok()?;
    {
        let mut segments = url.path_segments_mut().ok()?;
        segments.pop_if_empty();
        segments.extend(cover.split(['/', '\\']));
    }
    Some(url.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cdn_cover_url_encodes_spaces_and_unicode() {
        assert_eq!(
            cdn_cover_url(
                "https://kumo.gorae.my.id",
                "comics/covers/zoo’s panic/file.webp"
            )
            .as_deref(),
            Some("https://kumo.gorae.my.id/comics/covers/zoo%E2%80%99s%20panic/file.webp")
        );
    }

    #[test]
    fn chapter_formatting_handles_locked_and_title() {
        let dto: ChapterDto = serde_json::from_str(
            r#"{"id":"abc","number":"39.5","title":"Hiatus","isLocked":true,"publishedAt":"2026-11-01T11:35:29.488Z"}"#,
        )
        .unwrap();
        let ch = dto.to_schapter("/comic/slug/chapter/abc".to_owned());
        assert_eq!(ch.name, "Chapter 39.5: Hiatus");
        assert_eq!(ch.content_access, ContentAccess::Locked);
        assert_eq!(ch.number.as_deref(), Some("39.5"));
        assert!((ch.chapter_number - 39.5).abs() < f32::EPSILON);
        assert_eq!(ch.date_upload, 1_793_532_929_488);
    }
}
