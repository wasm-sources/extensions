use chrono::{Local, TimeZone};
use ext_common::api::{SChapter, SManga};
use serde::Deserialize;
use serde_json::Map;

const BASE_URL: &str = "https://www.ganganonline.com";

#[derive(Deserialize)]
pub(crate) struct NextData<T> {
    pub props: Props<T>,
}

#[derive(Deserialize)]
pub(crate) struct Props<T> {
    #[serde(rename = "pageProps")]
    pub page_props: PageProps<T>,
}

#[derive(Deserialize)]
pub(crate) struct PageProps<T> {
    pub data: T,
}

#[derive(Deserialize)]
pub(crate) struct MangaListDto {
    #[serde(rename = "titleSections")]
    pub title_sections: Option<Vec<MangaSectionDto>>,
    pub sections: Option<Vec<SearchSectionDto>>,
    #[serde(rename = "ongoingTitleSection")]
    pub ongoing_title_section: Option<MangaSectionDto>,
    #[serde(rename = "finishedTitleSection")]
    pub finished_title_section: Option<MangaSectionDto>,
}

#[derive(Deserialize)]
pub(crate) struct MangaSectionDto {
    pub titles: Vec<MangaDto>,
}

#[derive(Deserialize)]
pub(crate) struct SearchSectionDto {
    #[serde(rename = "titleLinks")]
    pub title_links: Vec<MangaDto>,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    #[serde(rename = "titleId")]
    title_id: i64,
    #[serde(alias = "header", alias = "name")]
    title: String,
    #[serde(rename = "imageUrl")]
    image_url: Option<String>,
    #[serde(rename = "isNovel")]
    is_novel: Option<bool>,
}

impl MangaDto {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/title/{}", self.title_id),
            title: Some(self.title.clone()),
            thumbnail_url: Some(format!(
                "{BASE_URL}{}",
                self.image_url.as_deref().unwrap_or_default()
            )),
            ..SManga::default()
        }
    }

    #[must_use]
    pub(crate) fn is_novel(&self) -> bool {
        self.is_novel == Some(true)
    }
}

#[derive(Deserialize)]
pub(crate) struct PixivPageDto {
    #[serde(rename = "ganganTitles")]
    pub gangan_titles: Option<Vec<MangaDto>>,
}

#[derive(Deserialize)]
pub(crate) struct MangaDetailDto {
    default: MangaDetailDefaultDto,
}

#[derive(Deserialize)]
pub(crate) struct MangaDetailDefaultDto {
    #[serde(rename = "titleName")]
    title_name: String,
    author: String,
    description: String,
    #[serde(rename = "imageUrl")]
    image_url: String,
    pub chapters: Vec<ChapterDto>,
}

impl MangaDetailDto {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            title: Some(self.default.title_name.clone()),
            author: Some(self.default.author.clone()),
            description: Some(self.default.description.clone()),
            thumbnail_url: Some(format!("{BASE_URL}{}", self.default.image_url)),
            ..SManga::default()
        }
    }

    #[must_use]
    pub(crate) fn to_chapters(&self, manga_url: &str) -> Vec<SChapter> {
        self.default
            .chapters
            .iter()
            .filter(|chapter| chapter.status.is_none_or(|status| status >= 4))
            .map(|chapter| chapter.to_schapter(manga_url))
            .collect()
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    id: Option<i64>,
    pub status: Option<i32>,
    #[serde(rename = "mainText")]
    main_text: String,
    #[serde(rename = "subText")]
    sub_text: Option<String>,
    #[serde(rename = "publishingPeriod")]
    publishing_period: Option<String>,
}

impl ChapterDto {
    fn to_schapter(&self, manga_url: &str) -> SChapter {
        let mut name = self.main_text.clone();
        if let Some(sub_text) = self.sub_text.as_deref().filter(|text| !text.is_empty()) {
            name.push_str(" - ");
            name.push_str(sub_text);
        }
        let id = self.id.map_or_else(String::new, |id| id.to_string());
        SChapter {
            url: format!("{manga_url}/chapter/{id}"),
            name,
            chapter_number: -1.0,
            scanlator: None,
            date_upload: self.publishing_period.as_deref().map_or(0, |period| {
                parse_date(period.split('〜').next().unwrap_or(period))
            }),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct PageListDto {
    pub pages: Vec<PageDto>,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    image: Option<PageImageUrlDto>,
    #[serde(rename = "linkImage")]
    link_image: Option<PageImageUrlDto>,
}

impl PageDto {
    #[must_use]
    pub(crate) fn image_url(&self) -> Option<&str> {
        self.image
            .as_ref()
            .or(self.link_image.as_ref())
            .map(|image| image.image_url.as_str())
    }
}

#[derive(Deserialize)]
pub(crate) struct PageImageUrlDto {
    #[serde(rename = "imageUrl")]
    image_url: String,
}

pub(crate) fn parse_date(value: &str) -> i64 {
    let parts: Vec<&str> = value.split('.').collect();
    let [first, second, third] = parts.as_slice() else {
        return 0;
    };
    let (Ok(year), Ok(month), Ok(day)) = (
        first.parse::<i32>(),
        second.parse::<u32>(),
        third.parse::<u32>(),
    ) else {
        return 0;
    };
    match Local.with_ymd_and_hms(year, month, day, 0, 0, 0).single() {
        Some(date) => date.timestamp_millis(),
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_dates_are_the_start_of_the_day() {
        let expected = Local
            .with_ymd_and_hms(2026, 12, 7, 0, 0, 0)
            .single()
            .expect("date")
            .timestamp_millis();
        assert_eq!(parse_date("2026.12.7"), expected);
        assert_eq!(parse_date("2026.12.07"), expected);
        assert_eq!(parse_date("nope"), 0);
        assert_eq!(parse_date("2026.12"), 0);
    }

    #[test]
    fn chapter_names_append_the_sub_text() {
        let chapter = ChapterDto {
            id: Some(7),
            status: Some(4),
            main_text: "第1話".to_owned(),
            sub_text: Some("タイトル".to_owned()),
            publishing_period: Some("2026.12.07〜2026.12.14".to_owned()),
        };
        let chapter = chapter.to_schapter("/title/1");
        assert_eq!(chapter.url, "/title/1/chapter/7");
        assert_eq!(chapter.name, "第1話 - タイトル");
    }

    #[test]
    fn empty_sub_text_is_skipped() {
        let chapter = ChapterDto {
            id: None,
            status: None,
            main_text: "第1話".to_owned(),
            sub_text: Some(String::new()),
            publishing_period: None,
        };
        let chapter = chapter.to_schapter("/title/1");
        assert_eq!(chapter.name, "第1話");
        assert_eq!(chapter.date_upload, 0);
    }
}
