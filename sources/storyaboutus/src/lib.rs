#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::chapter_number_string;
use ext_common::{Net, Request};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://storyabout-us.com";
const CDN_URL: &str = "https://cdn.storyabout-us.com";
const SOURCE_ID: i64 = 2_424_286_971_640_099_156;
const STATUSES: &[&str] = &["Semua", "Berjalan", "Tamat", "Akhir Season", "Hiatus"];
const STATUS_VALUES: &[&str] = &["", "ongoing", "end", "end-season", "hiatus"];

#[derive(Deserialize)]
struct MangaDto {
    id: String,
    title: String,
    summary: String,
    status: String,
    cover: String,
    #[serde(default)]
    chapters: Vec<ChapterDto>,
}

impl MangaDto {
    fn to_smanga(&self) -> SManga {
        let mut md = MarkdownDescription::default();
        md.description_text(&self.summary);
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(self.cover.clone()),
            description: md.build(),
            status: status_code(&self.status),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct ChapterDto {
    number: f64,
    key: String,
    #[serde(default)]
    label: Option<String>,
    #[serde(default, rename = "uploaded_at")]
    uploaded_at: i64,
}

impl ChapterDto {
    fn to_schapter(&self) -> SChapter {
        let num_str = chapter_number_string(self.number);
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is f32 (ADR-010)"
        )]
        let chapter_number = self.number as f32;
        SChapter {
            url: self.key.clone(),
            name: self
                .label
                .clone()
                .unwrap_or_else(|| format!("Chapter {num_str}")),
            chapter_number,
            number: Some(num_str),
            date_upload: self.uploaded_at,
            ..SChapter::default()
        }
    }
}

pub struct StoryAboutUs {
    info: SourceInfo,
    net: Net,
}

impl StoryAboutUs {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Story About Us".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Story About Us ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn fetch_manga(&self, id: &str) -> Result<MangaDto, SourceError> {
        let url = format!("{BASE_URL}/api/manga/{id}");
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse manga: {error}")))
    }

    async fn search_mangas(&self, query: &str, status: &str) -> Result<MangasPage, SourceError> {
        let response = self
            .net
            .send(
                Request::get(format!("{BASE_URL}/api/manga"))
                    .header("X-Requested-With", "XMLHttpRequest"),
            )
            .await?
            .success()?;
        let mangas: Vec<MangaDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse mangas: {error}")))?;
        let needle = query.trim().to_lowercase();
        let mangas = mangas
            .iter()
            .filter(|manga| manga.title.to_lowercase().contains(&needle))
            .filter(|manga| status.is_empty() || manga.status == status)
            .map(MangaDto::to_smanga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/chapter.html?title={}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        let id = chapter
            .url
            .split('/')
            .nth(1)
            .unwrap_or_default()
            .split('/')
            .next()
            .unwrap_or_default();
        format!("{BASE_URL}/chapter.html?title={id}")
    }
}

fn status_code(status: &str) -> i32 {
    match status {
        "ongoing" => 1,
        "end" => 2,
        "end-season" | "hiatus" => 6,
        _ => 0,
    }
}

fn status_for_selection(selection: Option<i32>) -> &'static str {
    selection
        .and_then(|value| usize::try_from(value).ok())
        .and_then(|index| STATUS_VALUES.get(index))
        .copied()
        .unwrap_or_default()
}

fn selected_status(filters: &[FilterChange]) -> &'static str {
    status_for_selection(
        filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state),
    )
}

#[async_trait]
impl Source for StoryAboutUs {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Status".to_owned(),
            values: STATUSES.iter().map(|name| (*name).to_owned()).collect(),
            default: 0,
        }])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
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
        self.search_mangas("", "").await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.search_mangas(query, selected_status(filters)).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let dto = self.fetch_manga(&manga.url).await?;
        let mut details = dto.to_smanga();
        details.initialized = true;
        let mut chapters: Vec<SChapter> =
            dto.chapters.iter().map(ChapterDto::to_schapter).collect();
        chapters.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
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
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|c| Some(Self::chapter_url(c)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let _ = self
            .net
            .send(Request::get(format!("{CDN_URL}/{}", chapter.url)))
            .await?;
        Err(SourceError::Other(
            "PDF page rendering is not available".to_owned(),
        ))
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_map_to_the_smanga_codes() {
        assert_eq!(status_code("ongoing"), 1);
        assert_eq!(status_code("end"), 2);
        assert_eq!(status_code("end-season"), 6);
        assert_eq!(status_code("hiatus"), 6);
        assert_eq!(status_code("unknown"), 0);
    }

    #[test]
    fn chapter_numbers_drop_a_trailing_zero_fraction() {
        assert_eq!(chapter_number_string(28.0), "28");
        assert_eq!(chapter_number_string(39.5), "39.5");
        assert_eq!(chapter_number_string(0.5), "0.5");
    }

    #[test]
    fn chapter_urls_keep_only_the_series_id() {
        let chapter = SChapter {
            url: "pdf/3-1-2/028.pdf".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            StoryAboutUs::chapter_url(&chapter),
            "https://storyabout-us.com/chapter.html?title=3-1-2"
        );
    }

    #[test]
    fn status_selection_out_of_range_stays_empty() {
        assert_eq!(status_for_selection(None), "");
        assert_eq!(status_for_selection(Some(0)), "");
        assert_eq!(status_for_selection(Some(1)), "ongoing");
        assert_eq!(status_for_selection(Some(4)), "hiatus");
        assert_eq!(status_for_selection(Some(99)), "");
        assert_eq!(status_for_selection(Some(-1)), "");
    }
}
