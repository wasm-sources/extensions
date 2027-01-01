use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaPageDto {
    pub manga: MangaDetailsDto,
    #[serde(default)]
    pub initial_chapters: Vec<ChapterDto>,
    #[serde(default)]
    pub initial_has_more: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaDetailsDto {
    #[serde(rename = "_id")]
    pub id: String,
    pub name: String,
    pub slug: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub cover_image: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub genres: Option<Vec<GenreDto>>,
    #[serde(default)]
    pub volumes: Option<Vec<VolumeDto>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GenreDto {
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VolumeDto {
    #[serde(rename = "startChapter")]
    pub start_chapter: f64,
    #[serde(rename = "endChapter")]
    pub end_chapter: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    #[serde(default)]
    pub chapter_number: Option<f64>,
    #[serde(default)]
    pub title: String,
    pub slug: String,
    #[serde(default)]
    pub upload_date: Option<String>,
}

impl ChapterDto {
    #[must_use]
    pub(crate) fn chapter_name(&self) -> String {
        let titled =
            self.chapter_number.is_none() || self.title.to_lowercase().starts_with("bölüm");
        if titled {
            return self.title.clone();
        }
        let number = self.chapter_number.map_or_else(String::new, kotlin_float);
        if self.title.trim().is_empty() {
            format!("Bölüm {number}")
        } else {
            format!("Bölüm {number}: {}", self.title)
        }
    }

    #[must_use]
    pub(crate) fn chapter_number(&self) -> f32 {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "The legacy chapter_number field requires f32 alongside the full precision number"
        )]
        {
            self.chapter_number.unwrap_or(-1.0) as f32
        }
    }

    #[must_use]
    pub(crate) fn date_upload(&self) -> i64 {
        self.upload_date
            .as_deref()
            .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
            .map_or(0, |date| date.timestamp_millis())
    }
}

#[must_use]
pub(crate) fn kotlin_float(value: f64) -> String {
    let text = if value.fract() == 0.0 {
        format!("{value:.1}")
    } else {
        format!("{value}")
    };
    text.strip_suffix(".0")
        .map_or_else(|| text.clone(), str::to_owned)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterListResponseDto {
    #[serde(default)]
    pub data: Vec<ChapterDto>,
    #[serde(default)]
    pub has_more: bool,
    #[serde(default)]
    pub next_offset: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterPageDto {
    pub chapter: ChapterContentDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterContentDto {
    #[serde(default)]
    pub content: Option<Vec<String>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chapter(number: Option<f64>, title: &str) -> ChapterDto {
        ChapterDto {
            chapter_number: number,
            title: title.to_owned(),
            slug: "bolum-1".to_owned(),
            upload_date: None,
        }
    }

    #[test]
    fn names_numbered_chapters() {
        assert_eq!(
            chapter(Some(122.0), "Bölüm 122").chapter_name(),
            "Bölüm 122"
        );
        assert_eq!(
            chapter(Some(12.5), "Yan Hikaye").chapter_name(),
            "Bölüm 12.5: Yan Hikaye"
        );
        assert_eq!(chapter(Some(7.0), "").chapter_name(), "Bölüm 7");
    }

    #[test]
    fn keeps_titles_without_a_number() {
        assert_eq!(chapter(None, "Son Söz").chapter_name(), "Son Söz");
        assert_eq!(
            chapter(Some(3.0), "Son Söz").chapter_name(),
            "Bölüm 3: Son Söz"
        );
    }

    #[test]
    fn formats_numbers_like_kotlin() {
        assert_eq!(kotlin_float(122.0), "122");
        assert_eq!(kotlin_float(12.5), "12.5");
        assert_eq!(kotlin_float(1.25), "1.25");
    }
}
