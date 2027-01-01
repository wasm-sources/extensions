#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mayochuu.xyz";
const AUTHOR: &str = "Masakuni Igarashi";
const TITLES: [(&str, &str); 3] = [
    ("en", "Tune In to the Midnight Heart"),
    ("ja", "真夜中ハートチューン"),
    ("all", "Mayonaka Heart Tune"),
];

#[derive(Deserialize)]
struct ChapterDto {
    id: String,
    title: String,
    number: f32,
    #[serde(rename = "pageCount")]
    page_count: i32,
    date: String,
}

impl ChapterDto {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "Kotlin Float.toInt() truncates and saturates like an f32 to i32 cast"
    )]
    fn number_str(&self) -> String {
        if self.number.fract() == 0.0 {
            format!("{}", self.number as i32)
        } else {
            self.number.to_string()
        }
    }

    fn chapter_title(&self) -> String {
        let number = self.number_str();
        if self.title.trim().is_empty() {
            format!("Chapter {number}")
        } else {
            format!("Chapter {number}: {}", self.title)
        }
    }

    fn chapter_url(&self, endpoint: &str) -> String {
        format!(
            "/api/{endpoint}/chapters?id={}&number={}",
            self.id,
            self.number_str()
        )
    }

    fn date_timestamp(&self) -> i64 {
        DateTime::parse_from_rfc3339(&self.date).map_or(0, |date| date.timestamp_millis())
    }
}

pub struct MayoTune {
    info: SourceInfo,
    endpoint: &'static str,
    title: &'static str,
    net: Net,
}

fn title_for(lang: &str) -> &'static str {
    TITLES
        .iter()
        .find(|(code, _)| *code == lang)
        .or_else(|| TITLES.iter().find(|(code, _)| *code == "all"))
        .map_or("", |(_, title)| *title)
}

impl MayoTune {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = if lang == "ja" {
            6_644_592_287_307_303_034
        } else {
            1_480_743_237_782_384_863
        };
        Self {
            info: SourceInfo {
                id,
                name: "MayoTune".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MayoTune ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            endpoint: if lang == "ja" { "raw" } else { "" },
            title: title_for(lang),
            net,
        }
    }

    fn source(&self) -> SManga {
        SManga {
            url: "/".to_owned(),
            title: Some(self.title.to_owned()),
            thumbnail_url: Some(format!("{BASE_URL}/img/cover.jpg")),
            author: Some(AUTHOR.to_owned()),
            ..SManga::default()
        }
    }

    async fn fetch_details(&self) -> Result<SManga, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/")))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid response url: {error}")))?;
        let status_text = doc
            .select(&selector("div.text-center")?)
            .find(|element| jsoup_text(*element).to_lowercase().contains("status"))
            .map(jsoup_text)
            .and_then(|text| {
                text.split("Status")
                    .next()
                    .map(str::trim)
                    .map(str::to_owned)
            });
        let thumbnail = doc
            .select(&selector("img.object-contain")?)
            .next()
            .map(|image| {
                let url = abs_url(&base, image, "src");
                if url.is_empty() {
                    format!("{BASE_URL}/img/cover.jpg")
                } else {
                    url
                }
            });
        Ok(SManga {
            url: "/".to_owned(),
            title: Some(self.title.to_owned()),
            artist: None,
            author: Some(AUTHOR.to_owned()),
            description: doc.select(&selector(".text-lg")?).next().map(jsoup_text),
            genre: doc
                .select(&selector("span.text-sm:nth-child(2)")?)
                .next()
                .map(jsoup_text)
                .map(|text| text.replace('•', ",")),
            status: status_code(status_text.as_deref()),
            thumbnail_url: thumbnail,
            ..SManga::default()
        })
    }

    async fn fetch_chapter_list(&self) -> Result<Vec<SChapter>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!(
                "{BASE_URL}/api/{}/chapters",
                self.endpoint
            )))
            .await?
            .success()?;
        let mut chapters: Vec<ChapterDto> = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("chapter list: {error}")))?;
        chapters.sort_by(|left, right| right.number.total_cmp(&left.number));
        Ok(chapters
            .iter()
            .map(|chapter| SChapter {
                url: chapter.chapter_url(self.endpoint),
                name: chapter.chapter_title(),
                chapter_number: chapter.number,
                date_upload: chapter.date_timestamp(),
                ..SChapter::default()
            })
            .collect())
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn status_code(status: Option<&str>) -> i32 {
    match status {
        Some("Ongoing") => 1,
        Some("Completed") => 2,
        Some("Cancelled") => 3,
        Some("Hiatus") => 6,
        Some("Finished") => 4,
        _ => 0,
    }
}

fn chapter_id(url: &Url) -> Option<String> {
    url.query_pairs()
        .find(|(key, _)| key == "id")
        .map(|(_, value)| value.into_owned())
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    match element.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

#[async_trait]
impl Source for MayoTune {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: vec![self.source()],
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: vec![self.source()],
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let query = query.to_lowercase();
        let matches = TITLES
            .iter()
            .any(|(_, title)| title.to_lowercase().contains(&query))
            || AUTHOR.to_lowercase().contains(&query);
        let mangas = if matches {
            vec![self.source()]
        } else {
            Vec::new()
        };
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut details = if fetch_details {
            self.fetch_details().await?
        } else {
            manga
        };
        details.initialized = true;
        let chapters = if fetch_chapters {
            self.fetch_chapter_list().await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            let url = Url::parse(&format!("{BASE_URL}{}", chapter.url))
                .map_err(|error| SourceError::Other(format!("chapter url: {error}")))?;
            let id = chapter_id(&url).unwrap_or_default();
            chapter_urls.push(Some(format!("{BASE_URL}/{}/chapter/{id}", self.endpoint)));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", chapter.url)))
            .await?
            .success()?;
        let chapter: ChapterDto = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("chapter pages: {error}")))?;
        Ok((0..chapter.page_count)
            .map(|index| Page {
                index,
                url: String::new(),
                image_url: Some(format!("{BASE_URL}/api/manga/{}/{}", chapter.id, index + 1)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page.image_url.clone().ok_or(SourceError::Unsupported)?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chapter(number: f32, title: &str) -> ChapterDto {
        ChapterDto {
            id: "1".to_owned(),
            title: title.to_owned(),
            number,
            page_count: 3,
            date: "2026-12-01T00:00:00.000Z".to_owned(),
        }
    }

    #[test]
    fn whole_numbers_lose_their_fraction() {
        assert_eq!(chapter(139.0, "x").number_str(), "139");
        assert_eq!(chapter(12.5, "x").number_str(), "12.5");
    }

    #[test]
    fn chapter_titles_skip_the_blank_title() {
        assert_eq!(
            chapter(139.0, "TENDER WHISPERS").chapter_title(),
            "Chapter 139: TENDER WHISPERS"
        );
        assert_eq!(chapter(3.5, "  ").chapter_title(), "Chapter 3.5");
    }

    #[test]
    fn chapter_urls_carry_the_endpoint_and_number() {
        assert_eq!(
            chapter(139.0, "x").chapter_url(""),
            "/api//chapters?id=1&number=139"
        );
        assert_eq!(
            chapter(139.0, "x").chapter_url("raw"),
            "/api/raw/chapters?id=1&number=139"
        );
    }

    #[test]
    fn dates_need_a_full_instant() {
        assert_eq!(chapter(1.0, "x").date_timestamp(), 1_796_083_200_000);
        let mut dto = chapter(1.0, "x");
        dto.date = "2026-12-01".to_owned();
        assert_eq!(dto.date_timestamp(), 0);
        dto.date = "not a date".to_owned();
        assert_eq!(dto.date_timestamp(), 0);
    }

    #[test]
    fn statuses_map_to_the_host_codes() {
        assert_eq!(status_code(Some("Ongoing")), 1);
        assert_eq!(status_code(Some("Hiatus")), 6);
        assert_eq!(status_code(Some("Finished")), 4);
        assert_eq!(status_code(None), 0);
    }

    #[test]
    fn titles_fall_back_to_the_shared_name() {
        assert_eq!(title_for("en"), "Tune In to the Midnight Heart");
        assert_eq!(title_for("ja"), "真夜中ハートチューン");
        assert_eq!(title_for("all"), "Mayonaka Heart Tune");
    }
}
