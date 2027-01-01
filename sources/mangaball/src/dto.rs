use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::markdown::MarkdownDescription;

const COVER_BASE_URL: &str = "https://bulbasaur.poke-black-and-white.net/covers/";

#[derive(Deserialize)]
pub(crate) struct SearchResponse {
    pub data: Vec<MangaDto>,
    pagination: Pagination,
}

#[derive(Deserialize)]
struct Pagination {
    page: i32,
    total_pages: i32,
}

impl SearchResponse {
    pub(crate) fn has_next_page(&self) -> bool {
        self.pagination.page < self.pagination.total_pages
    }
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    id: String,
    slug: Option<String>,
    name: Option<String>,
    image: Option<ImageDto>,
}

impl MangaDto {
    pub(crate) fn to_s_manga(&self) -> Option<SManga> {
        let slug = self.slug.clone()?;
        let name = self.name.clone()?;
        Some(SManga {
            url: slug,
            title: Some(name),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            thumbnail_url: self.image.as_ref().and_then(ImageDto::url),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: id_memo(&self.id),
            ..Default::default()
        })
    }
}

#[derive(Deserialize)]
pub(crate) struct TitleResponse {
    pub data: TitleDto,
}

#[derive(Deserialize)]
pub(crate) struct TitleDto {
    id: String,
    slug: String,
    name: String,
    image: Option<ImageDto>,
    #[serde(default)]
    description: Vec<String>,
    #[serde(default, rename = "alternateName")]
    alternate_name: Vec<String>,
    #[serde(default)]
    tags: Vec<NamedDto>,
    #[serde(default)]
    author: Vec<NamedDto>,
    status: Option<String>,
    ratings: Option<RatingsDto>,
}

#[derive(Deserialize)]
struct RatingsDto {
    rating_average: f64,
    total_rating: i32,
}

#[derive(Deserialize)]
struct NamedDto {
    name: String,
}

impl TitleDto {
    pub(crate) fn to_s_manga(&self) -> SManga {
        let authors = self
            .author
            .iter()
            .map(|author| author.name.clone())
            .collect::<Vec<_>>()
            .join(", ");
        let genres = self
            .tags
            .iter()
            .map(|tag| tag.name.clone())
            .collect::<Vec<_>>();
        let genre = genres.join(", ");
        SManga {
            url: self.slug.clone(),
            title: Some(self.name.clone()),
            artist: None,
            author: Some(authors),
            description: self.description_text(),
            genres,
            rating: self
                .ratings
                .as_ref()
                .filter(|r| r.total_rating > 0)
                .map(|r| r.rating_average)
                .and_then(|score| {
                    ext_common::metadata::rating_from_scale(
                        score,
                        10.0,
                        self.ratings.as_ref().map(|r| r.total_rating),
                    )
                }),
            alt_titles: self
                .alternate_name
                .iter()
                .filter(|s| s.to_lowercase() != self.name.to_lowercase())
                .cloned()
                .collect(),
            genre: Some(genre),
            status: status_code(self.status.as_deref()),
            thumbnail_url: self.image.as_ref().and_then(ImageDto::url),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: id_memo(&self.id),
            ..Default::default()
        }
    }

    fn description_text(&self) -> Option<String> {
        let mut builder = MarkdownDescription::default();
        if let Some(ratings) = &self.ratings
            && ratings.total_rating > 0
        {
            builder.rating(Some(ratings.rating_average), Some(ratings.total_rating));
        }
        builder.separator();
        for text in &self.description {
            builder.markdown(Some(text));
        }
        let name = self.name.to_lowercase();
        let titles = self
            .alternate_name
            .iter()
            .filter(|title| title.to_lowercase() != name)
            .cloned()
            .collect::<Vec<_>>();
        builder.alt_titles(&titles);
        builder.build()
    }
}

#[derive(Deserialize)]
struct ImageDto {
    file: Option<String>,
    cdn_mangadex: Option<String>,
    cdn_mangaupdate: Option<String>,
    cdn_mangaupdates: Option<String>,
    cover: Option<CoverDto>,
}

impl ImageDto {
    fn url(&self) -> Option<String> {
        self.cover.as_ref().and_then(CoverDto::url).or_else(|| {
            [
                self.file.as_ref(),
                self.cdn_mangadex.as_ref(),
                self.cdn_mangaupdate.as_ref(),
                self.cdn_mangaupdates.as_ref(),
            ]
            .into_iter()
            .flatten()
            .find(|url| !url.trim().is_empty())
            .cloned()
        })
    }
}

#[derive(Deserialize)]
struct CoverDto {
    path: Option<String>,
}

impl CoverDto {
    fn url(&self) -> Option<String> {
        let path = self.path.as_ref()?.trim().replace('\\', "/");
        if path.is_empty() {
            return None;
        }
        Some(if path.starts_with("http") {
            path
        } else {
            format!("{COVER_BASE_URL}{path}")
        })
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterListResponse {
    pub data: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    id: String,
    name: Option<String>,
    number: Option<f64>,
    #[serde(default)]
    volume: f64,
    lang: String,
    group: Option<NamedDto>,
    created_at: Option<String>,
}

impl ChapterDto {
    pub(crate) fn to_s_chapter(&self, langs: &[&str]) -> Option<SChapter> {
        if !langs.contains(&self.lang.as_str()) {
            return None;
        }
        let chapter_name = self.name.clone().unwrap_or_default().trim().to_owned();
        let number_text = self.number.map_or_else(|| "null".to_owned(), float_text);
        let mut name = String::new();
        if self.volume > 0.0 {
            name.push_str("Vol. ");
            name.push_str(&float_text(self.volume));
            name.push(' ');
        }
        if chapter_name.contains(&number_text) {
            name.push_str(&chapter_name);
        } else {
            name.push_str("Ch. ");
            name.push_str(&number_text);
            if !chapter_name.is_empty() {
                name.push(' ');
                name.push_str(&chapter_name);
            }
        }
        Some(SChapter {
            url: self.id.clone(),
            name,
            date_upload: parse_utc_ms(self.created_at.as_deref()),
            number: self.number.map(ext_common::metadata::chapter_number_string),
            volume: (self.volume > 0.0).then(|| self.volume.trunc().to_string()),
            scanlators: self.group.iter().map(|g| g.name.clone()).collect(),
            chapter_number: self
                .number
                .and_then(|n| n.to_string().parse().ok())
                .unwrap_or(-1.0),
            scanlator: self.group.as_ref().map(|group| group.name.clone()),
            memo: Map::new(),
            ..Default::default()
        })
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterDetailResponse {
    pub data: ChapterDetailData,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDetailData {
    pub chapter: ChapterDetailDto,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDetailDto {
    #[serde(default)]
    pub pages: Vec<String>,
}

#[derive(serde::Serialize)]
pub(crate) struct TitleIdRequest<'a> {
    pub title_id: &'a str,
}

#[derive(serde::Serialize)]
pub(crate) struct ViewRequest<'a> {
    pub object_id: &'a str,
    pub object_type: &'a str,
}

fn id_memo(id: &str) -> Map<String, Value> {
    let mut memo = Map::new();
    let _ = memo.insert("id".to_owned(), Value::String(id.to_owned()));
    memo
}

fn status_code(status: Option<&str>) -> i32 {
    match status {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("cancelled") => 5,
        Some("hiatus") => 6,
        _ => 0,
    }
}

fn float_text(value: f64) -> String {
    value.to_string().trim_end_matches(".0").to_owned()
}

fn parse_utc_ms(text: Option<&str>) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f")
        .or_else(|_| chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M"))
        .map_or(0, |datetime| datetime.and_utc().timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chapter(name: Option<&str>, number: Option<f64>, volume: f64, lang: &str) -> ChapterDto {
        ChapterDto {
            id: "id".to_owned(),
            name: name.map(str::to_owned),
            number,
            volume,
            lang: lang.to_owned(),
            group: None,
            created_at: None,
        }
    }

    #[test]
    fn builds_chapter_names_like_the_extension() {
        let named = chapter(Some("Chapter 121"), Some(121.0), 0.0, "en");
        assert_eq!(named.to_s_chapter(&["en"]).unwrap().name, "Chapter 121");
        let number_only = chapter(Some("90.2"), Some(90.2), 0.0, "en");
        assert_eq!(number_only.to_s_chapter(&["en"]).unwrap().name, "90.2");
        let extra = chapter(Some("Extra"), Some(12.0), 0.0, "en");
        assert_eq!(extra.to_s_chapter(&["en"]).unwrap().name, "Ch. 12 Extra");
        let volume = chapter(Some(""), Some(3.0), 2.0, "en");
        assert_eq!(volume.to_s_chapter(&["en"]).unwrap().name, "Vol. 2 Ch. 3");
        let missing = chapter(None, None, 0.0, "en");
        assert_eq!(missing.to_s_chapter(&["en"]).unwrap().name, "Ch. null");
    }

    #[test]
    fn keeps_only_chapters_in_the_source_languages() {
        let english = chapter(Some("1"), Some(1.0), 0.0, "en");
        assert!(english.to_s_chapter(&["pt-br", "pt-pt"]).is_none());
        assert!(english.to_s_chapter(&["en"]).is_some());
    }

    #[test]
    fn parses_utc_timestamps_and_falls_back_to_zero() {
        assert_eq!(
            parse_utc_ms(Some("2026-10-05T13:58:59.943000")),
            1_791_208_739_943
        );
        assert_eq!(parse_utc_ms(Some("2026-10-05T13:58")), 1_791_208_680_000);
        assert_eq!(parse_utc_ms(Some("not a date")), 0);
        assert_eq!(parse_utc_ms(None), 0);
    }

    #[test]
    fn floors_the_chapter_number_to_minus_one_when_missing() {
        let chapter = chapter(Some("1"), None, 0.0, "en");
        assert_eq!(chapter.to_s_chapter(&["en"]).unwrap().chapter_number, -1.0);
    }
}
