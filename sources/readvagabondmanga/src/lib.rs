#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://readbagabondo.com";
const SOURCE_ID: i64 = 5_300_358_436_613_908_601;
const SCANLATOR: &str = "Read Vagabond Manga";
const IMAGE_URL: &str = "https://pub.moleve.net";

pub struct ReadVagabondManga {
    info: SourceInfo,
    net: Net,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum MangaStatus {
    #[default]
    Ongoing,
    Completed,
    Hiatus,
}

#[derive(Deserialize)]
struct ChapterDto {
    number: i32,
    title: String,
    #[serde(default)]
    volume: Option<i32>,
    #[serde(rename = "mangaId")]
    manga_id: i32,
    #[serde(rename = "releaseDate")]
    release_date: String,
    #[serde(rename = "pageCount")]
    page_count: i32,
}

#[derive(Deserialize)]
struct MangaDto {
    id: i32,
    title: String,
    author: String,
    artist: String,
    description: String,
    #[serde(default)]
    status: MangaStatus,
    cover: String,
}

impl ChapterDto {
    fn to_schapter(&self) -> SChapter {
        SChapter {
            name: self.title.clone(),
            chapter_number: number_to_f32(self.number),
            url: format!(
                "/volume-{}/chapter-{}/#{}",
                self.volume
                    .map_or_else(|| "null".to_owned(), |volume| volume.to_string()),
                self.number,
                self.manga_id
            ),
            date_upload: parse_instant(&self.release_date),
            scanlator: Some(SCANLATOR.to_owned()),
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn page_url(&self, page: i32) -> String {
        format!("{IMAGE_URL}/chapter-{}/page-{page}.png", self.number)
    }
}

impl MangaDto {
    fn to_smanga(&self) -> SManga {
        SManga {
            title: Some(self.title.clone()),
            url: format!("/#{}", self.id),
            thumbnail_url: Some(self.cover.clone()),
            author: Some(self.author.clone()),
            artist: Some(self.artist.clone()),
            description: Some(self.description.clone()),
            status: match self.status {
                MangaStatus::Ongoing => 1,
                MangaStatus::Completed => 2,
                MangaStatus::Hiatus => 6,
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

impl ReadVagabondManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Read Vagabond Manga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Read Vagabond Manga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid json response: {error}")))
    }

    async fn fetch_chapters(&self, manga_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let chapters: Vec<ChapterDto> = self
            .get_json(format!("{BASE_URL}/api/mihon/mangas/{manga_id}/chapters"))
            .await?;
        Ok(chapters.iter().map(ChapterDto::to_schapter).collect())
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "SChapter.chapter_number is f32 (ADR-010)"
)]
fn number_to_f32(number: i32) -> f32 {
    number as f32
}

fn parse_instant(value: &str) -> i64 {
    DateTime::parse_from_rfc3339(value).map_or(0, |date| date.timestamp_millis())
}

fn fragment_of(path: &str) -> Result<Option<String>, SourceError> {
    let raw = format!("{BASE_URL}{path}");
    let url = Url::parse(&raw)
        .map_err(|error| SourceError::Other(format!("invalid url {raw}: {error}")))?;
    Ok(url.fragment().map(str::to_owned))
}

fn manga_id(path: &str) -> Result<String, SourceError> {
    Ok(fragment_of(path)?.unwrap_or_else(|| "null".to_owned()))
}

#[async_trait]
impl Source for ReadVagabondManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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
        let mangas: Vec<MangaDto> = self
            .get_json(format!("{BASE_URL}/api/mihon/mangas"))
            .await?;
        Ok(MangasPage {
            mangas: mangas.iter().map(MangaDto::to_smanga).collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/api/mihon/mangas"))
            .map_err(|error| SourceError::Other(format!("invalid search url: {error}")))?;
        url.query_pairs_mut()
            .append_pair("q", query)
            .append_pair("page", &page.to_string());
        let mangas: Vec<MangaDto> = self.get_json(url.into()).await?;
        Ok(MangasPage {
            mangas: mangas.iter().map(MangaDto::to_smanga).collect(),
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
        let id = manga_id(&manga.url)?;
        let details = if fetch_details {
            let dto: MangaDto = self
                .get_json(format!("{BASE_URL}/api/mihon/mangas/{id}"))
                .await?;
            dto.to_smanga()
        } else {
            manga
        };
        let mut details = details;
        details.initialized = true;
        let chapter_list = if fetch_chapters {
            self.fetch_chapters(&id).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|_| BASE_URL.to_owned());
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let id = manga_id(&chapter.url)?;
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "the chapter number is an integer in the API"
        )]
        let number = chapter.chapter_number as i32;
        let dto: ChapterDto = self
            .get_json(format!(
                "{BASE_URL}/api/mihon/mangas/{id}/chapters/{number}"
            ))
            .await?;
        Ok((1..=dto.page_count)
            .map(|page| Page {
                index: page - 1,
                url: String::new(),
                image_url: Some(dto.page_url(page)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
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

    fn manga_dto(status: MangaStatus) -> MangaDto {
        MangaDto {
            id: 7,
            title: "Title".to_owned(),
            author: "Author".to_owned(),
            artist: "Artist".to_owned(),
            description: "Description".to_owned(),
            status,
            cover: "https://pub.moleve.net/covers/1.jpg".to_owned(),
        }
    }

    #[test]
    fn manga_urls_keep_the_id_in_the_fragment() {
        assert_eq!(manga_dto(MangaStatus::Ongoing).to_smanga().url, "/#7");
    }

    #[test]
    fn status_names_map_to_the_typed_codes() {
        assert_eq!(manga_dto(MangaStatus::Ongoing).to_smanga().status, 1);
        assert_eq!(manga_dto(MangaStatus::Completed).to_smanga().status, 2);
        assert_eq!(manga_dto(MangaStatus::Hiatus).to_smanga().status, 6);
    }

    #[test]
    fn chapter_urls_use_volume_number_and_manga_id() {
        let chapter = ChapterDto {
            number: 322,
            title: "Vol. 37 Ch. 322 - Dragonflies".to_owned(),
            volume: Some(37),
            manga_id: 1,
            release_date: "2014-07-23T05:00:00.000Z".to_owned(),
            page_count: 35,
        };
        let chapter = chapter.to_schapter();
        assert_eq!(chapter.url, "/volume-37/chapter-322/#1");
        assert_eq!(chapter.chapter_number, 322.0);
        assert_eq!(chapter.scanlator.as_deref(), Some(SCANLATOR));
        assert_eq!(chapter.date_upload, 1_406_091_600_000);
    }

    #[test]
    fn a_missing_volume_is_written_as_null() {
        let chapter = ChapterDto {
            number: 5,
            title: "Chapter".to_owned(),
            volume: None,
            manga_id: 2,
            release_date: "not a date".to_owned(),
            page_count: 1,
        };
        let chapter = chapter.to_schapter();
        assert_eq!(chapter.url, "/volume-null/chapter-5/#2");
        assert_eq!(chapter.date_upload, 0);
    }

    #[test]
    fn page_urls_follow_the_chapter_number() {
        let chapter = ChapterDto {
            number: 12,
            title: "Chapter".to_owned(),
            volume: Some(1),
            manga_id: 1,
            release_date: "2014-07-23T05:00:00.000Z".to_owned(),
            page_count: 3,
        };
        assert_eq!(
            chapter.page_url(2),
            "https://pub.moleve.net/chapter-12/page-2.png"
        );
    }

    #[test]
    fn fragments_become_the_api_manga_id() {
        assert_eq!(manga_id("/#1").unwrap(), "1");
        assert_eq!(manga_id("/volume-37/chapter-322/#1").unwrap(), "1");
        assert_eq!(manga_id("/zzzz-missing").unwrap(), "null");
        assert_eq!(fragment_of("/#1").unwrap().as_deref(), Some("1"));
        assert_eq!(fragment_of("/zzzz-missing").unwrap(), None);
    }
}
