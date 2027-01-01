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
use serde::Deserialize;
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://project.koronaxscan.my.id";
const API_URL: &str = "https://asw.koronaxscan.my.id";
const SOURCE_ID: i64 = 6_708_509_143_976_405_352;
const NAME: &str = "KoronaxScan";

#[derive(Deserialize)]
struct MangaListDto {
    data: Vec<MangaDto>,
}

#[derive(Deserialize)]
struct MangaDetailDto {
    data: MangaDto,
}

#[derive(Deserialize)]
struct MangaDto {
    slug: String,
    title: String,
    #[serde(rename = "title_alt")]
    title_alt: Option<String>,
    description: Option<String>,
    #[serde(rename = "cover_image_url")]
    cover_image_url: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    status: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    rating: Option<String>,
    #[serde(default)]
    project: bool,
    available: Option<String>,
    #[serde(default)]
    genres: Vec<GenreDto>,
    #[serde(default)]
    chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
struct GenreDto {
    name: String,
}

#[derive(Deserialize)]
struct ChapterDto {
    #[serde(rename = "chapter_number")]
    chapter_number: f32,
    #[serde(rename = "isPremium", default)]
    is_premium: bool,
    #[serde(rename = "createdAt")]
    created_at: String,
}

#[derive(Deserialize)]
struct PagesDto {
    pages: Vec<PageDto>,
}

#[derive(Deserialize)]
struct PageDto {
    #[serde(rename = "image_url")]
    image_url: String,
}

impl MangaDto {
    fn is_listed(&self) -> bool {
        self.project && self.available.as_deref().unwrap_or("all") == "all"
    }

    fn rating_value(&self) -> f32 {
        self.rating
            .as_deref()
            .and_then(|rating| rating.parse::<f32>().ok())
            .unwrap_or(0.0)
    }

    fn latest_chapter_at(&self) -> Option<&str> {
        self.chapters
            .iter()
            .map(|chapter| chapter.created_at.as_str())
            .max()
    }

    fn to_smanga(&self) -> SManga {
        let mut description = String::new();
        if let Some(text) = trimmed(self.description.as_deref()) {
            description.push_str(text);
        }
        if let Some(alt) = trimmed(self.title_alt.as_deref()) {
            if !description.is_empty() {
                description.push_str("\n\n");
            }
            description.push_str("Alternative title:\n- ");
            description.push_str(alt);
        }
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_image_url.as_deref().map(to_image_url),
            author: trimmed(self.author.as_deref()).map(str::to_owned),
            artist: trimmed(self.artist.as_deref()).map(str::to_owned),
            alt_titles: self.title_alt.clone().into_iter().collect(),
            description: Some(description),
            genre: Some(join_genres(self.kind.as_deref(), &self.genres)),
            status: status_code(self.status.as_deref()),
            ..SManga::default()
        }
    }
}

impl ChapterDto {
    fn to_schapter(&self, slug: &str) -> SChapter {
        let number = chapter_number_text(self.chapter_number);
        SChapter {
            url: format!("{slug}/{number}"),
            name: if self.is_premium {
                format!("🔒 Chapter {number}")
            } else {
                format!("Chapter {number}")
            },
            number: Some(self.chapter_number.to_string()),
            content_access: if self.is_premium {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            chapter_number: self.chapter_number,
            date_upload: parse_instant(&self.created_at),
            ..SChapter::default()
        }
    }
}

pub struct KoronaxScan {
    info: SourceInfo,
    net: Net,
}

impl KoronaxScan {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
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
            .map_err(|error| SourceError::Other(format!("parse error: {error}")))
    }

    async fn fetch_mangas(&self) -> Result<Vec<MangaDto>, SourceError> {
        let list: MangaListDto = self.get_json(format!("{API_URL}/api/mangas")).await?;
        Ok(list.data.into_iter().filter(MangaDto::is_listed).collect())
    }

    async fn fetch_manga(&self, slug: &str) -> Result<MangaDto, SourceError> {
        let detail: MangaDetailDto = self
            .get_json(format!("{API_URL}/api/mangas/{slug}"))
            .await?;
        Ok(detail.data)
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

fn trimmed(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|text| !text.is_empty())
}

fn to_image_url(url: &str) -> String {
    if url.starts_with('/') {
        format!("{API_URL}{url}")
    } else {
        url.to_owned()
    }
}

fn join_genres(kind: Option<&str>, genres: &[GenreDto]) -> String {
    let mut names: Vec<&str> = kind.into_iter().collect();
    names.extend(genres.iter().map(|genre| genre.name.as_str()));
    names.join(", ")
}

fn status_code(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("hiatus") => 6,
        _ => 0,
    }
}

fn chapter_number_text(number: f32) -> String {
    format!("{number:?}")
        .strip_suffix(".0")
        .map_or_else(|| format!("{number:?}"), str::to_owned)
}

fn parse_instant(date: &str) -> i64 {
    DateTime::parse_from_rfc3339(date).map_or(0, |instant| instant.timestamp_millis())
}

fn mangas_page(mangas: &[MangaDto]) -> MangasPage {
    MangasPage {
        mangas: mangas.iter().map(MangaDto::to_smanga).collect(),
        has_next_page: false,
    }
}

#[async_trait]
impl Source for KoronaxScan {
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
        let mut mangas = self.fetch_mangas().await?;
        mangas.sort_by(|left, right| right.rating_value().total_cmp(&left.rating_value()));
        Ok(mangas_page(&mangas))
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mut mangas = self.fetch_mangas().await?;
        mangas.sort_by(|left, right| {
            let left = left.latest_chapter_at();
            let right = right.latest_chapter_at();
            right.cmp(&left)
        });
        Ok(mangas_page(&mangas))
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let needle = query.to_lowercase();
        let mangas = self
            .fetch_mangas()
            .await?
            .into_iter()
            .filter(|manga| {
                manga.title.to_lowercase().contains(&needle)
                    || manga
                        .title_alt
                        .as_deref()
                        .is_some_and(|alt| alt.to_lowercase().contains(&needle))
            })
            .collect::<Vec<MangaDto>>();
        Ok(mangas_page(&mangas))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let detail = self.fetch_manga(&manga.url).await?;
        let mut details = detail.to_smanga();
        details.initialized = true;
        let chapters = detail
            .chapters
            .iter()
            .map(|chapter| chapter.to_schapter(&detail.slug))
            .collect();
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/detail/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/reader/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let slug = chapter.url.split('/').next().unwrap_or_default();
        let number = chapter.url.split('/').nth(1).unwrap_or_default();
        let pages: PagesDto = self
            .get_json(format!("{API_URL}/api/mangas/{slug}/chapter/{number}"))
            .await?;
        Ok(pages
            .pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(to_image_url(&page.image_url)),
                music_key: None,
            })
            .collect())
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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

    #[test]
    fn whole_chapter_numbers_drop_the_decimal() {
        assert_eq!(chapter_number_text(228.0), "228");
        assert_eq!(chapter_number_text(228.5), "228.5");
        assert_eq!(chapter_number_text(0.0), "0");
    }

    #[test]
    fn relative_image_paths_live_on_the_api_host() {
        assert_eq!(
            to_image_url("/public/uploads/1.jpg"),
            "https://asw.koronaxscan.my.id/public/uploads/1.jpg"
        );
        assert_eq!(
            to_image_url("https://kintil.anichi.my.id/1.jpg"),
            "https://kintil.anichi.my.id/1.jpg"
        );
    }

    #[test]
    fn statuses_map_like_the_source() {
        assert_eq!(status_code(Some("ONGOING")), 1);
        assert_eq!(status_code(Some("Completed")), 2);
        assert_eq!(status_code(Some("HIATUS")), 6);
        assert_eq!(status_code(Some("Licensed")), 0);
    }

    #[test]
    fn instants_parse_to_milliseconds() {
        assert_eq!(parse_instant("2026-12-03T17:59:35.531Z"), 1_796_320_775_531);
        assert_eq!(parse_instant("not a date"), 0);
    }
}
