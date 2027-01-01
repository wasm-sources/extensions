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
use scraper::{Html, Node};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://nemesisscans.com";
const API_URL: &str = "https://yahsirou.xyz";
const SOURCE_ID: i64 = 4_325_951_682_189_741_537;
const LATEST_LIMIT: &str = "50";

const SORT_LABELS: &[&str] = &["En Yeni", "En Eski", "A-Z"];
const SORT_VALUES: &[&str] = &["newest", "oldest", "title"];

const GENRES: &[(&str, &str)] = &[
    ("Tümü", ""),
    ("Aksiyon", "Action"),
    ("Macera", "Adventure"),
    ("Komedi", "Comedy"),
    ("Dram", "Drama"),
    ("Fantastik", "Fantasy"),
    ("Korku", "Horror"),
    ("Gizem", "Mystery"),
    ("Romantizm", "Romance"),
    ("Bilim Kurgu", "Sci-Fi"),
    ("Günlük Yaşam", "Slice of Life"),
    ("Spor", "Sports"),
    ("Doğaüstü", "Supernatural"),
    ("Gerilim", "Thriller"),
    ("Mecha", "Mecha"),
    ("Müzik", "Music"),
    ("Psikolojik", "Psychological"),
    ("Ecchi", "Ecchi"),
    ("Yetişkin", "Hentai"),
    ("Yaoi", "Yaoi"),
    ("Yuri", "Yuri"),
    ("Shounen", "Shounen"),
    ("Shoujo", "Shoujo"),
    ("Seinen", "Seinen"),
    ("Josei", "Josei"),
    ("Isekai", "Isekai"),
    ("Tarihi", "Historical"),
    ("Okul", "School"),
    ("Harem", "Harem"),
];

pub struct Nemesisscans {
    info: SourceInfo,
    net: Net,
}

#[derive(Deserialize)]
struct PaginationDto {
    page: i64,
    pages: i64,
}

#[derive(Deserialize)]
struct SeriesListDto {
    data: Vec<SeriesDto>,
    pagination: PaginationDto,
}

#[derive(Deserialize)]
struct LatestDto {
    data: Vec<LatestEpisodeDto>,
}

#[derive(Deserialize)]
struct LatestEpisodeDto {
    series: SeriesDto,
}

#[derive(Deserialize)]
struct SeriesDetailDto {
    series: SeriesDto,
    episodes: Vec<EpisodeDto>,
}

#[derive(Deserialize)]
struct TitleDto {
    romaji: String,
    #[serde(default)]
    english: Option<String>,
}

#[derive(Deserialize)]
struct SeriesDto {
    #[serde(rename = "_id")]
    id: i64,
    title: TitleDto,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(rename = "isFinished", default)]
    is_finished: bool,
    #[serde(default)]
    poster: Option<String>,
}

#[derive(Deserialize)]
struct EpisodeDto {
    #[serde(rename = "episodeNumber")]
    episode_number: f32,
    #[serde(rename = "episodeName", default)]
    episode_name: Option<String>,
    #[serde(rename = "createdAt", default)]
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct EpisodePagesDto {
    episode: EpisodeImagesDto,
}

#[derive(Deserialize)]
struct EpisodeImagesDto {
    images: Vec<ImageDto>,
}

#[derive(Deserialize)]
struct ImageDto {
    url: String,
    order: i64,
}

fn parse_instant(text: Option<&str>) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    DateTime::parse_from_rfc3339(text).map_or(0, |datetime| datetime.timestamp_millis())
}

fn format_number(number: f32) -> String {
    number.to_string().trim_end_matches(".0").to_owned()
}

fn whole_text(fragment: &str) -> String {
    let html = fragment.replace('\n', "");
    let doc = Html::parse_document(&html);
    let mut out = String::new();
    for node in doc.root_element().descendants() {
        match node.value() {
            Node::Text(text) => out.push_str(&text.text),
            Node::Element(element) if element.name() == "br" => out.push('\n'),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    out.trim().to_owned()
}

fn status_code(series: &SeriesDto) -> i32 {
    if series.is_finished {
        2
    } else {
        match series.status.as_deref() {
            Some("FINISHED") => 2,
            Some("RELEASING") => 1,
            Some("HIATUS") => 6,
            Some("CANCELLED") => 5,
            _ => 0,
        }
    }
}

impl SeriesDto {
    fn to_manga(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(
                self.title
                    .english
                    .clone()
                    .unwrap_or_else(|| self.title.romaji.clone()),
            ),
            thumbnail_url: self.poster.clone(),
            description: self.description.as_deref().map(whole_text),
            genre: Some(self.genres.join(", ")),
            status: status_code(self),
            ..SManga::default()
        }
    }
}

impl EpisodeDto {
    fn to_chapter(&self, series_id: i64) -> SChapter {
        let number = format_number(self.episode_number);
        let mut name = format!("Bölüm {number}");
        if let Some(extra) = self.episode_name.as_deref()
            && !extra.trim().is_empty()
        {
            name.push_str(" - ");
            name.push_str(extra);
        }
        SChapter {
            url: format!("{series_id}/{number}"),
            name,
            chapter_number: self.episode_number,
            date_upload: parse_instant(self.created_at.as_deref()),
            ..SChapter::default()
        }
    }
}

impl Nemesisscans {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Nemesisscans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Nemesisscans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn read<T: DeserializeOwned>(&self, url: Url) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }
}

fn selected_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0)
}

#[async_trait]
impl Source for Nemesisscans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sırala".to_owned(),
                values: SORT_LABELS
                    .iter()
                    .map(|label| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Tür".to_owned(),
                values: GENRES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ])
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
        self.search(page, "", &[]).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let url = Url::parse(&format!("{API_URL}/latestepisodes?limit={LATEST_LIMIT}"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let latest: LatestDto = self.read(url).await?;
        let mut seen: Vec<i64> = Vec::new();
        let mangas = latest
            .data
            .iter()
            .filter(|item| {
                if seen.contains(&item.series.id) {
                    false
                } else {
                    seen.push(item.series.id);
                    true
                }
            })
            .map(|item| item.series.to_manga())
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = if query.trim().is_empty() {
            Url::parse(&format!("{API_URL}/series/browse"))
                .map_err(|error| SourceError::Other(error.to_string()))?
        } else {
            Url::parse(&format!("{API_URL}/series/search"))
                .map_err(|error| SourceError::Other(error.to_string()))?
        };
        {
            let mut pairs = url.query_pairs_mut();
            if query.trim().is_empty() {
                let sort = SORT_VALUES
                    .get(selected_state(filters, 0))
                    .copied()
                    .unwrap_or("newest");
                pairs.append_pair("sort", sort);
                let genre = GENRES
                    .get(selected_state(filters, 1))
                    .map_or("", |(_, value)| *value);
                if !genre.is_empty() {
                    pairs.append_pair("genre", genre);
                }
            } else {
                pairs.append_pair("q", query.trim());
            }
            pairs.append_pair("page", &page.to_string());
        }
        let result: SeriesListDto = self.read(url).await?;
        Ok(MangasPage {
            mangas: result.data.iter().map(SeriesDto::to_manga).collect(),
            has_next_page: result.pagination.page < result.pagination.pages,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = Url::parse(&format!("{API_URL}/series/{}", manga.url))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let detail: SeriesDetailDto = self.read(url).await?;
        let mut chapters: Vec<SChapter> = detail
            .episodes
            .iter()
            .map(|episode| episode.to_chapter(detail.series.id))
            .collect();
        chapters.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
        let mut updated = detail.series.to_manga();
        updated.initialized = true;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/series/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                let mut parts = chapter.url.split('/');
                let series = parts.next().unwrap_or_default();
                let episode = parts.next().unwrap_or_default();
                Some(format!("{BASE_URL}/series/{series}/episode/{episode}"))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let mut parts = chapter.url.split('/');
        let series = parts.next().unwrap_or_default();
        let episode = parts.next().unwrap_or_default();
        let url = Url::parse(&format!("{API_URL}/series/{series}/episodes/{episode}"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let parsed: EpisodePagesDto = self.read(url).await?;
        let mut images = parsed.episode.images;
        images.sort_by_key(|image| image.order);
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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

    fn series() -> SeriesDto {
        serde_json::from_str(r#"{"_id":5,"title":{"romaji":"R"},"genres":["A","B"]}"#)
            .expect("series")
    }

    #[test]
    fn builds_chapter_urls_and_names() {
        let episode: EpisodeDto = serde_json::from_str(
            r#"{"episodeNumber":12,"episodeName":"Title","createdAt":"2026-12-06T12:44:42.019Z"}"#,
        )
        .expect("episode");
        let chapter = episode.to_chapter(13);
        assert_eq!(chapter.url, "13/12");
        assert_eq!(chapter.name, "Bölüm 12 - Title");
        assert_eq!(chapter.chapter_number, 12.0);
        assert_eq!(chapter.date_upload, 1_796_561_082_019);
    }

    #[test]
    fn omits_blank_episode_names_and_keeps_decimals() {
        let episode: EpisodeDto =
            serde_json::from_str(r#"{"episodeNumber":7.5,"episodeName":"  "}"#).expect("episode");
        let chapter = episode.to_chapter(3);
        assert_eq!(chapter.url, "3/7.5");
        assert_eq!(chapter.name, "Bölüm 7.5");
    }

    #[test]
    fn maps_series_statuses() {
        let mut value = series();
        assert_eq!(value.to_manga().status, 0);
        value.status = Some("RELEASING".to_owned());
        assert_eq!(value.to_manga().status, 1);
        value.status = Some("HIATUS".to_owned());
        assert_eq!(value.to_manga().status, 6);
        value.status = Some("CANCELLED".to_owned());
        assert_eq!(value.to_manga().status, 5);
        value.is_finished = true;
        assert_eq!(value.to_manga().status, 2);
    }

    #[test]
    fn flattens_descriptions_to_plain_text() {
        assert_eq!(whole_text("a<br>b &amp; c\n"), "a\nb & c");
        assert_eq!(whole_text("  plain  "), "plain");
    }
}
