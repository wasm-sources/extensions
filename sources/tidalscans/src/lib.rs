#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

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

use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://tidalscans.com";
const API_URL: &str = "https://tidalscans.com/api/v1";
const SOURCE_ID: i64 = 1_348_821_725_771_467_890;

#[derive(Deserialize)]
struct SeriesListDto {
    series: Vec<SeriesDto>,
}

#[derive(Deserialize)]
struct SeriesDto {
    slug: String,
    title: String,
    cover: CoverDto,
    #[serde(rename = "altTitles")]
    alt_titles: Vec<AltTitleDto>,
    creators: Vec<CreatorDto>,
    updated: Option<String>,
}

impl SeriesDto {
    fn matches(&self, query: &str) -> bool {
        let query = query.to_lowercase();
        let mut values: Vec<&str> = vec![self.title.as_str()];
        values.extend(self.alt_titles.iter().map(|title| title.text.as_str()));
        for creator in &self.creators {
            values.push(creator.name.as_str());
            if let Some(native) = creator.native.as_deref() {
                values.push(native);
            }
        }
        values
            .into_iter()
            .any(|value| value.to_lowercase().contains(&query))
    }

    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(self.cover.webp.clone()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct LatestDto {
    chapters: Vec<LatestChapterDto>,
}

impl LatestDto {
    fn to_smanga_list(&self) -> Vec<SManga> {
        let mut seen = std::collections::HashSet::new();
        self.chapters
            .iter()
            .filter(|chapter| seen.insert(chapter.series.slug.clone()))
            .map(|chapter| chapter.series.to_smanga())
            .collect()
    }
}

#[derive(Deserialize)]
struct LatestChapterDto {
    series: LatestSeriesDto,
}

#[derive(Deserialize)]
struct LatestSeriesDto {
    slug: String,
    title: String,
    cover: CoverDto,
}

impl LatestSeriesDto {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(self.cover.webp.clone()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct SeriesDetailsDto {
    slug: String,
    title: String,
    cover: CoverDto,
    #[serde(rename = "altTitles")]
    alt_titles: Vec<AltTitleDto>,
    creators: Vec<CreatorDto>,
    status: String,
    genres: Vec<String>,
    synopsis: String,
    official: Vec<LinkDto>,
    #[serde(rename = "chapterList")]
    chapter_list: Vec<ChapterDto>,
}

impl SeriesDetailsDto {
    fn to_smanga(&self) -> SManga {
        let author = distinct_join(
            self.creators
                .iter()
                .filter(|creator| creator.role != "art")
                .map(|creator| creator.name.as_str()),
        );
        let artist = distinct_join(
            self.creators
                .iter()
                .filter(|creator| creator.role == "art")
                .map(|creator| creator.name.as_str()),
        );
        let mut description = MarkdownDescription::new();
        description.description(Some(&self.synopsis));
        description.alt_titles(
            &self
                .alt_titles
                .iter()
                .map(|title| title.text.clone())
                .collect::<Vec<_>>(),
            "Alternative Names",
        );
        description.links(
            &self
                .official
                .iter()
                .map(|link| (link.label.clone(), link.url.clone()))
                .collect::<Vec<_>>(),
            "Official",
        );
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(self.cover.webp.clone()),
            author: Some(author),
            artist: Some(artist),
            description: description.build(),
            alt_titles: self.alt_titles.iter().map(|t| t.text.clone()).collect(),
            genres: self
                .genres
                .iter()
                .map(|key| titlecase(&key.replace('-', " ")))
                .collect(),
            external_links: self
                .official
                .iter()
                .map(|l| ext_common::api::ExternalLink {
                    label: l.label.clone(),
                    url: l.url.clone(),
                    language: None,
                })
                .collect(),
            genre: Some(
                self.genres
                    .iter()
                    .map(|key| titlecase(&key.replace('-', " ")))
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            status: match self.status.as_str() {
                "ongoing" => 1,
                "completed" => 2,
                "hiatus" => 6,
                "dropped" => 7,
                "licensed" => 3,
                _ => 0,
            },
            initialized: true,
            ..SManga::default()
        }
    }

    fn to_schapter_list(&self) -> Vec<SChapter> {
        self.chapter_list
            .iter()
            .map(|chapter| chapter.to_schapter(&self.slug))
            .collect()
    }
}

fn distinct_join<'a>(values: impl Iterator<Item = &'a str>) -> String {
    let mut seen = std::collections::HashSet::new();
    values
        .filter(|value| seen.insert(*value))
        .collect::<Vec<_>>()
        .join(", ")
}

fn titlecase(value: &str) -> String {
    let mut chars = value.chars();
    chars.next().map_or_else(
        || value.to_owned(),
        |first| first.to_uppercase().collect::<String>() + chars.as_str(),
    )
}

#[derive(Deserialize)]
struct ChapterDto {
    number: String,
    title: Option<String>,
    published: String,
    groups: Vec<String>,
}

impl ChapterDto {
    fn to_schapter(&self, slug: &str) -> SChapter {
        let name = match &self.title {
            Some(title) => format!("Chapter {}: {title}", self.number),
            None => format!("Chapter {}", self.number),
        };
        let chapter_number = self.number.parse::<f32>().unwrap_or(-1.0);
        SChapter {
            url: format!("{slug}/{}", self.number),
            name,
            number: Some(ext_common::metadata::chapter_number_string(
                self.number.parse::<f64>().unwrap_or(f64::NAN),
            )),
            scanlators: self.groups.clone(),
            chapter_number,
            scanlator: Some(self.groups.join(", ")),
            date_upload: DateTime::parse_from_rfc3339(&self.published)
                .map_or(0, |date| date.timestamp_millis()),
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct PagesDto {
    images: Vec<ImageDto>,
}

impl PagesDto {
    fn to_page_list(&self) -> Result<Vec<Page>, SourceError> {
        self.images
            .iter()
            .enumerate()
            .map(|(index, image)| {
                let mut best: Option<(i64, &str)> = None;
                for (key, value) in &image.src.webp {
                    let width = key.parse::<i64>().map_err(|error| {
                        SourceError::Other(format!("invalid width {key}: {error}"))
                    })?;
                    if best.is_none_or(|(current, _)| width > current) {
                        best = Some((width, value.as_str()));
                    }
                }
                let (_, url) =
                    best.ok_or_else(|| SourceError::Other("missing image sources".to_owned()))?;
                Ok(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(url.to_owned()),
                    music_key: None,
                })
            })
            .collect()
    }
}

#[derive(Deserialize)]
struct ImageDto {
    src: ImageSourcesDto,
}

#[derive(Deserialize)]
struct ImageSourcesDto {
    webp: std::collections::BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct CoverDto {
    webp: String,
}

#[derive(Deserialize)]
struct AltTitleDto {
    text: String,
}

#[derive(Deserialize)]
struct CreatorDto {
    name: String,
    native: Option<String>,
    role: String,
}

#[derive(Deserialize)]
struct LinkDto {
    label: String,
    url: String,
}

pub struct TidalScans {
    info: SourceInfo,
    net: Net,
}

impl TidalScans {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Tidal Scans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Tidal Scans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_json<T: for<'de> Deserialize<'de>>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid json from {url}: {error}")))
    }

    async fn get_series_list(&self) -> Result<Vec<SeriesDto>, SourceError> {
        Ok(self
            .get_json::<SeriesListDto>(&format!("{API_URL}/series.json"))
            .await?
            .series)
    }

    async fn get_series(&self, slug: &str) -> Result<SeriesDetailsDto, SourceError> {
        self.get_json(&format!("{API_URL}/series/{slug}.json"))
            .await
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

#[async_trait]
impl Source for TidalScans {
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
        let mut series = self.get_series_list().await?;
        series.sort_by(|a, b| b.updated.cmp(&a.updated));
        Ok(MangasPage {
            mangas: series.iter().map(SeriesDto::to_smanga).collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let latest: LatestDto = self.get_json(&format!("{API_URL}/latest.json")).await?;
        Ok(MangasPage {
            mangas: latest.to_smanga_list(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let query = query.trim();
        let series = self.get_series_list().await?;
        Ok(MangasPage {
            mangas: series
                .iter()
                .filter(|series| series.matches(query))
                .map(SeriesDto::to_smanga)
                .collect(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let series = self.get_series(&manga.url).await?;
        Ok(MangaUpdate {
            manga: series.to_smanga(),
            chapters: series.to_schapter_list(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/series/{}/", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                let (slug, number) = split_chapter_url(&chapter.url);
                Some(format!(
                    "{BASE_URL}/series/{slug}/chapter-{}/",
                    number.replace('.', "-")
                ))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (slug, number) = split_chapter_url(&chapter.url);
        let pages: PagesDto = self
            .get_json(&format!("{API_URL}/series/{slug}/chapters/{number}.json"))
            .await?;
        pages.to_page_list()
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))?;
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

fn split_chapter_url(url: &str) -> (&str, &str) {
    url.split_once('/')
        .map_or((url, ""), |(slug, number)| (slug, number))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popular_orders_by_updated_with_unset_last() {
        let mut series = [
            SeriesDto {
                slug: "a".to_owned(),
                title: "A".to_owned(),
                cover: CoverDto {
                    webp: String::new(),
                },
                alt_titles: Vec::new(),
                creators: Vec::new(),
                updated: Some("2026-12-04T17:08:00Z".to_owned()),
            },
            SeriesDto {
                slug: "b".to_owned(),
                title: "B".to_owned(),
                cover: CoverDto {
                    webp: String::new(),
                },
                alt_titles: Vec::new(),
                creators: Vec::new(),
                updated: None,
            },
            SeriesDto {
                slug: "c".to_owned(),
                title: "C".to_owned(),
                cover: CoverDto {
                    webp: String::new(),
                },
                alt_titles: Vec::new(),
                creators: Vec::new(),
                updated: Some("2026-12-05T18:52:00Z".to_owned()),
            },
        ];
        series.sort_by(|a, b| b.updated.cmp(&a.updated));
        let order: Vec<&str> = series.iter().map(|series| series.slug.as_str()).collect();
        assert_eq!(order, ["c", "a", "b"]);
    }

    #[test]
    fn titles_and_genres_are_title_cased() {
        assert_eq!(titlecase("slice-of-life"), "Slice-of-life");
        assert_eq!(titlecase("comedy"), "Comedy");
        assert_eq!(titlecase(""), "");
    }

    #[test]
    fn search_matches_creators_and_alt_titles_case_insensitively() {
        let series = SeriesDto {
            slug: "s".to_owned(),
            title: "Screw It".to_owned(),
            cover: CoverDto {
                webp: String::new(),
            },
            alt_titles: vec![AltTitleDto {
                text: "Cola Pop".to_owned(),
            }],
            creators: vec![CreatorDto {
                name: "Eldo".to_owned(),
                native: None,
                role: "story".to_owned(),
            }],
            updated: None,
        };
        assert!(series.matches("cola"));
        assert!(series.matches("ELDO"));
        assert!(!series.matches("nothing"));
    }

    #[test]
    fn chapter_urls_split_slug_and_number() {
        assert_eq!(
            split_chapter_url("screw-it-im-selling-cola/20"),
            ("screw-it-im-selling-cola", "20")
        );
        assert_eq!(split_chapter_url("slug"), ("slug", ""));
    }
}
