mod dto;
mod html;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{LatestUpdatesDto, PageListDto, SeriesDetailsDto, SeriesListDto};
use crate::html::{encode_component, http_url};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://aerotoon.vercel.app";
const SOURCE_ID: i64 = 1_538_587_979_414_015_537;
const SOURCE_NAME: &str = "AeroToon";
const SERIES_PATHS: &[&str] = &["seri", "series"];
const SORTS: &[(&str, &str)] = &[
    ("Son Güncellenen", "latest"),
    ("En Popüler", "popular"),
    ("En Yüksek Puan", "rating"),
    ("A-Z", "title"),
];
const STATUSES: &[(&str, Option<&str>)] = &[
    ("Tümü", None),
    ("Devam Ediyor", Some("ongoing")),
    ("Güncel", Some("current")),
    ("Tamamlandı", Some("completed")),
    ("Ara Verildi", Some("hiatus")),
    ("İptal Edildi", Some("cancelled")),
];
const TYPES: &[(&str, Option<&str>)] = &[
    ("Tümü", None),
    ("Manga", Some("manga")),
    ("Manhwa", Some("manhwa")),
    ("Manhua", Some("manhua")),
    ("Çizgi Roman", Some("comic")),
];
const GENRES: &[(&str, &str, &str)] = &[
    ("Aksiyon", "Action", "aksiyon"),
    ("Macera", "Adventure", "macera"),
    ("Komedi", "Comedy", "komedi"),
    ("Drama", "Drama", "drama"),
    ("Fantastik", "Fantasy", "fantastik"),
    ("Tarihi", "Historical", "tarihi"),
    ("Korku", "Horror", "korku"),
    ("Isekai", "Isekai", "isekai"),
    ("Dövüş Sanatları", "Martial Arts", "dovus-sanatlari"),
    ("Gizem", "Mystery", "gizem"),
    ("Reenkarnasyon", "Reincarnation", "reenkarnasyon"),
    ("Romantik", "Romance", "romantik"),
    ("Okul", "School", "okul"),
    ("Bilim Kurgu", "Sci-Fi", "bilim-kurgu"),
    ("Doğaüstü", "Supernatural", "dogaustu"),
    ("Gerilim", "Thriller", "gerilim"),
    ("Ecchi", "Ecchi", "ecchi"),
    ("Harem", "Harem", "harem"),
    ("Josei", "Josei", "josei"),
    ("Yetişkin", "Mature", "yetiskin"),
    ("Mecha", "Mecha", "mecha"),
    ("Psikolojik", "Psychological", "psikolojik"),
    ("Seinen", "Seinen", "seinen"),
    ("Shoujo", "Shoujo", "shoujo"),
    ("Shounen", "Shounen", "shounen"),
    ("Günlük Yaşam", "Slice of Life", "gunluk-yasam"),
    ("Spor", "Sports", "spor"),
    ("Trajedi", "Tragedy", "trajedi"),
    ("Webtoon", "Webtoon", "webtoon"),
    ("Manhwa", "Manhwa", "manhwa"),
    ("Manhua", "Manhua", "manhua"),
];

pub struct AeroToon {
    info: SourceInfo,
    net: Net,
}

impl AeroToon {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: SOURCE_ID,
            name: SOURCE_NAME.to_owned(),
            lang: lang.to_owned(),
            supports_latest: true,
            is_configurable: false,
            display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
            base_url: Some(BASE_URL.to_owned()),
            home_url: Some(BASE_URL.to_owned()),
        };
        Self { info, net }
    }

    fn api_url(path: &str) -> String {
        format!("{BASE_URL}/api{path}")
    }

    fn series_url(page: i32, sort: &str) -> String {
        format!(
            "{}?sort={}&limit=24&page={page}",
            Self::api_url("/series"),
            encode_component(sort)
        )
    }

    async fn get_series(&self, url: &str) -> Result<MangasPage, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let data: SeriesListDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid series json: {error}")))?;
        Ok(MangasPage {
            mangas: data
                .series
                .iter()
                .filter(|series| !series.is_novel())
                .map(crate::dto::SeriesDto::to_smanga)
                .collect(),
            has_next_page: data.has_more,
        })
    }

    async fn series_details(&self, series: &str) -> Result<SeriesDetailsDto, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::api_url(&format!("/series/{series}"))))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid series json: {error}")))
    }

    async fn search_by_url(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        if url.host_str() != base_host().as_deref() {
            return Ok(MangasPage::default());
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.first().copied() == Some("tur") {
            let Some((_, name, _)) = segments
                .get(1)
                .and_then(|slug| GENRES.iter().find(|(_, _, genre_slug)| genre_slug == slug))
            else {
                return Ok(MangasPage::default());
            };
            let url = format!(
                "{}&genre={}",
                Self::series_url(page, "latest"),
                encode_component(name)
            );
            return self.get_series(&url).await;
        }
        if !segments
            .first()
            .is_some_and(|first| SERIES_PATHS.contains(first))
        {
            return Ok(MangasPage::default());
        }
        let Some(series) = segments.get(1).filter(|series| !series.is_empty()) else {
            return Ok(MangasPage::default());
        };
        let details = self.series_details(series).await?;
        let mangas = if details.series.is_novel() {
            Vec::new()
        } else {
            let mut manga = details.series.to_smanga();
            manga.initialized = true;
            vec![manga]
        };
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    fn search_url(page: i32, query: &str, filters: &[FilterChange]) -> String {
        let mut sort = "popular";
        let mut status: Option<&str> = None;
        let mut kind: Option<&str> = None;
        let mut genres: Vec<&str> = Vec::new();
        for change in filters {
            match change.position {
                0 => {
                    if let Some(index) = change
                        .select_state
                        .and_then(|value| usize::try_from(value).ok())
                        && let Some((_, value)) = SORTS.get(index)
                    {
                        sort = value;
                    }
                }
                1 => {
                    if let Some(index) = change
                        .select_state
                        .and_then(|value| usize::try_from(value).ok())
                        && let Some((_, value)) = STATUSES.get(index)
                    {
                        status = *value;
                    }
                }
                2 => {
                    if let Some(index) = change
                        .select_state
                        .and_then(|value| usize::try_from(value).ok())
                        && let Some((_, value)) = TYPES.get(index)
                    {
                        kind = *value;
                    }
                }
                3 => {
                    if let Some(inner) = change.group_change.as_deref()
                        && inner.check_box_state == Some(true)
                        && let Ok(index) = usize::try_from(inner.position)
                        && let Some((_, name, _)) = GENRES.get(index)
                    {
                        genres.push(name);
                    }
                }
                _ => {}
            }
        }
        let mut url = Self::series_url(page, sort);
        if !query.trim().is_empty() {
            url.push_str("&search=");
            url.push_str(&encode_component(query.trim()));
        }
        if let Some(status) = status {
            url.push_str("&status=");
            url.push_str(&encode_component(status));
        }
        if let Some(kind) = kind {
            url.push_str("&type=");
            url.push_str(&encode_component(kind));
        }
        if !genres.is_empty() {
            url.push_str("&genre=");
            url.push_str(&encode_component(&genres.join(",")));
        }
        url
    }

    fn build_filters() -> Vec<Filter> {
        vec![
            Filter::Select {
                name: "Sıralama".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 1,
            },
            Filter::Select {
                name: "Durum".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Format".to_owned(),
                values: TYPES.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Group {
                name: "Türler".to_owned(),
                filters: GENRES
                    .iter()
                    .map(|(label, _, _)| Filter::CheckBox {
                        name: (*label).to_owned(),
                        default: false,
                    })
                    .collect(),
            },
        ]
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

fn base_host() -> Option<String> {
    Url::parse(BASE_URL)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
}

#[async_trait]
impl Source for AeroToon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Self::build_filters())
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_series(&Self::series_url(page, "popular")).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}?page={page}", Self::api_url("/series/latest-updates"));
        let response = self.net.send(Request::get(url)).await?.success()?;
        let data: LatestUpdatesDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid updates json: {error}")))?;
        Ok(MangasPage {
            mangas: data
                .updates
                .iter()
                .filter(|series| !series.is_novel())
                .map(crate::dto::SeriesDto::to_smanga)
                .collect(),
            has_next_page: data.has_more,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = http_url(query) {
            return self.search_by_url(&url, page).await;
        }
        let url = Self::search_url(page, query, filters);
        self.get_series(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(SourceError::Other(
                "getMangaUpdate called with nothing to fetch".to_owned(),
            ));
        }
        let details = self.series_details(&manga.url).await?;
        let mut updated = if fetch_details {
            details.series.to_smanga()
        } else {
            manga
        };
        updated.initialized = true;
        let chapters = if fetch_chapters {
            details.to_chapter_list(&updated.url)
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/seri/{}", manga.url));
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            let series = chapter
                .memo
                .get("series")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| SourceError::Other("missing chapter series".to_owned()))?;
            let number = chapter
                .memo
                .get("number")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| SourceError::Other("missing chapter number".to_owned()))?;
            chapter_urls.push(Some(format!("{BASE_URL}/seri/{series}/bolum/{number}")));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::api_url(&format!(
                "/chapters/{}",
                chapter.url
            ))))
            .await?
            .success()?;
        let data: PageListDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid pages json: {error}")))?;
        Ok(data
            .pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.display_image),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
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
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
    fn series_urls_keep_the_recorded_parameter_order() {
        assert_eq!(
            AeroToon::series_url(1, "popular"),
            "https://aerotoon.vercel.app/api/series?sort=popular&limit=24&page=1"
        );
        assert_eq!(
            AeroToon::series_url(2, "title"),
            "https://aerotoon.vercel.app/api/series?sort=title&limit=24&page=2"
        );
    }

    #[test]
    fn search_urls_append_query_and_filters() {
        let url = AeroToon::search_url(1, " love ", &[]);
        assert_eq!(
            url,
            "https://aerotoon.vercel.app/api/series?sort=popular&limit=24&page=1&search=love"
        );
        let changes = [
            FilterChange {
                position: 0,
                select_state: Some(2),
                ..FilterChange::default()
            },
            FilterChange {
                position: 1,
                select_state: Some(1),
                ..FilterChange::default()
            },
        ];
        let url = AeroToon::search_url(1, "", &changes);
        assert_eq!(
            url,
            "https://aerotoon.vercel.app/api/series?sort=rating&limit=24&page=1&status=ongoing"
        );
    }

    #[test]
    fn genre_slugs_resolve_to_api_names() {
        let genre = GENRES.iter().find(|(_, _, slug)| *slug == "bilim-kurgu");
        assert_eq!(genre.map(|(_, name, _)| *name), Some("Sci-Fi"));
    }
}
