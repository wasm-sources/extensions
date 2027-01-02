#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    ContentRating, ExternalLink, ExtraInfo, Fetched, Filter, FilterChange, MangaUpdate, MangasPage,
    Page, PrefValue, Preference, ReadingMode, SChapter, SManga, Source, SourceError, SourceInfo,
    UpdateStrategy,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://ki-oon.com";
const API_URL: &str = "https://api.ki-oon.com";
const SOURCE_ID: i64 = 7_307_748_918_891_881_761;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const PUBLISHING_FINISHED: i32 = 4;

const LEFT_TO_RIGHT_SERIES: &[&str] = &[
    "histoires-sans-fin",
    "l-hotel-de-l-autre-monde",
    "les-temps-retrouves",
    "momo-et-le-messager-du-soleil",
];

#[derive(Deserialize)]
struct CatalogueDto {
    series: Vec<SeriesDto>,
}

#[derive(Deserialize)]
struct SeriesDto {
    title: String,
    slug: String,
    poster_url: String,
    author_list: String,
    date: String,
    year: i32,
}

impl SeriesDto {
    fn matches(&self, needle: &str) -> bool {
        self.title.to_lowercase().contains(needle)
            || self.author_list.to_lowercase().contains(needle)
    }

    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(self.poster_url.clone()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct SeriesPageDto {
    serie: SeriesDetailsDto,
}

#[derive(Deserialize)]
struct SeriesDetailsDto {
    title: String,
    slug: String,
    poster_url: String,
    author_list: String,
    synopsis: String,
    scenariste: String,
    dessinateur: String,
    traducteur: String,
    collection: String,
    format: String,
    status: i32,
    is_adult: bool,
    volumes_fr: i32,
    volumes_jp: i32,
    market_url: String,
    volumes: Vec<VolumeDto>,
    trailers: Vec<TrailerDto>,
    previews: Vec<PreviewDto>,
}

impl SeriesDetailsDto {
    fn to_smanga(&self) -> SManga {
        let mut desc = MarkdownDescription::default();
        desc.description_html(&self.synopsis, "", true);

        let status = if self.status == 0 {
            ONGOING
        } else if self.volumes_jp > self.volumes_fr {
            PUBLISHING_FINISHED
        } else {
            COMPLETED
        };

        let reading_mode = if LEFT_TO_RIGHT_SERIES.contains(&self.slug.as_str()) {
            ReadingMode::LeftToRight
        } else {
            ReadingMode::RightToLeft
        };

        let mut external_links = Vec::new();
        if !self.market_url.trim().is_empty() {
            external_links.push(ExternalLink {
                label: "Acheter".to_owned(),
                url: self.market_url.clone(),
                language: None,
            });
        }
        if let Some(trailer) = self.trailers.first()
            && !trailer.youtube_url.trim().is_empty()
        {
            external_links.push(ExternalLink {
                label: "Trailer".to_owned(),
                url: trailer.youtube_url.clone(),
                language: None,
            });
        }

        let first_year = self
            .volumes
            .iter()
            .map(|volume| volume.date.as_str())
            .min()
            .and_then(|date| date.split('-').next())
            .map(str::to_owned);

        let extra_entries = [
            ("Traduction", non_empty(&self.traducteur)),
            ("Parution en France", first_year),
            ("Format", non_empty(&self.format)),
            (
                "Volumes au Japon",
                (self.volumes_jp > 0).then(|| self.volumes_jp.to_string()),
            ),
            (
                "Volumes en France",
                (self.volumes_fr > 0).then(|| self.volumes_fr.to_string()),
            ),
        ];
        let extra_info = extra_entries
            .into_iter()
            .filter_map(|(label, value)| {
                value.map(|val| ExtraInfo {
                    label: label.to_owned(),
                    value: val,
                })
            })
            .collect();

        let author = if self.scenariste.is_empty() {
            self.author_list.clone()
        } else {
            self.scenariste.clone()
        };
        let artist = if self.dessinateur.is_empty() {
            self.author_list.clone()
        } else {
            self.dessinateur.clone()
        };

        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(self.poster_url.clone()),
            author: Some(author),
            artist: Some(artist),
            description: desc.build(),
            genres: non_empty(&self.collection).into_iter().collect(),
            status,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            content_rating: self.is_adult.then_some(ContentRating::Adults),
            reading_mode: Some(reading_mode),
            external_links,
            extra_info,
            ..SManga::default()
        }
    }

    fn to_chapters(&self) -> Vec<SChapter> {
        self.previews
            .iter()
            .rev()
            .map(|preview| preview.to_schapter(&self.slug))
            .collect()
    }
}

#[derive(Deserialize)]
struct VolumeDto {
    date: String,
}

#[derive(Deserialize)]
struct TrailerDto {
    youtube_url: String,
}

#[derive(Deserialize)]
struct PreviewDto {
    label: String,
    volume_id: Option<i32>,
}

impl PreviewDto {
    fn to_schapter(&self, slug: &str) -> SChapter {
        let mut memo = Map::new();
        memo.insert("slug".to_owned(), Value::String(slug.to_owned()));
        if let Some(volume_id) = self.volume_id {
            memo.insert("volume".to_owned(), Value::from(volume_id));
        }
        let (url, name) = match self.volume_id {
            Some(volume_id) => (volume_id.to_string(), format!("Extrait — {}", self.label)),
            None => (slug.to_owned(), "Extrait".to_owned()),
        };
        SChapter {
            url,
            name,
            chapter_number: -2.0,
            memo,
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
struct ReaderDto {
    images: Vec<ImageDto>,
}

impl ReaderDto {
    fn into_pages(self) -> Vec<Page> {
        self.images
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.url),
                music_key: None,
            })
            .collect()
    }
}

#[derive(Deserialize)]
struct ImageDto {
    #[serde(rename = "image")]
    url: String,
}

pub struct KiOon {
    net: Net,
    _clock: Clock,
    info: SourceInfo,
    years: Mutex<Option<Vec<i32>>>,
}

impl KiOon {
    #[must_use]
    pub fn new(net: Net, clock: Clock) -> Self {
        Self {
            net,
            _clock: clock,
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Ki-oon".to_owned(),
                lang: "fr".to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: "Ki-oon (FR)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            years: Mutex::new(None),
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/series/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
        let slug = memo_string(&chapter.memo, "slug")
            .ok_or_else(|| SourceError::Other("missing chapter slug".to_owned()))?;
        let reader_url = format!("{BASE_URL}/lecture-en-ligne/{slug}/chapitre/1");
        Ok(match memo_string(&chapter.memo, "volume") {
            Some(volume) => format!("{reader_url}?volume={volume}"),
            None => reader_url,
        })
    }

    async fn get_catalogue(&self) -> Result<Vec<SeriesDto>, SourceError> {
        let url = format!("{API_URL}/catalogue/");
        let response = self.net.send(Request::get(url)).await?.success()?;
        let catalogue: CatalogueDto = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(catalogue.series)
    }

    async fn get_series(&self, slug: &str) -> Result<Option<SeriesDetailsDto>, SourceError> {
        let url = format!("{BASE_URL}/series/{slug}");
        let response = self.net.send(Request::get(url)).await?.success()?;
        let content_type = response
            .header("content-type")
            .unwrap_or("text/html")
            .to_owned();
        let page: Option<SeriesPageDto> =
            ext_common::nextjs::extract_optional(&content_type, &response.body, |value| {
                value.get("serie").is_some()
            })?;
        Ok(page.map(|item| item.serie))
    }

    async fn image(&self, url: &str) -> Result<Fetched, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let content_type = response
            .header("content-type")
            .unwrap_or("image/jpeg")
            .to_owned();
        Ok(Fetched {
            body: response.body,
            content_type,
        })
    }

    fn cached_years(&self) -> Option<Vec<i32>> {
        self.years.lock().ok().and_then(|guard| guard.clone())
    }
}

fn non_empty(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn memo_string(memo: &Map<String, Value>, key: &str) -> Option<String> {
    match memo.get(key)? {
        Value::String(text) => Some(text.clone()),
        Value::Number(num) => Some(num.to_string()),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
    }
}

fn selected_state(filters: &[FilterChange], position: i32) -> Option<usize> {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

fn to_mangas_page(series: &[SeriesDto]) -> MangasPage {
    MangasPage {
        mangas: series.iter().map(SeriesDto::to_smanga).collect(),
        has_next_page: false,
    }
}

#[async_trait]
impl Source for KiOon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut list = vec![Filter::Select {
            name: "Trier par".to_owned(),
            values: vec![
                "A à Z".to_owned(),
                "Du plus récent".to_owned(),
                "Du plus ancien".to_owned(),
            ],
            default: 0,
        }];
        if let Some(years) = self.cached_years() {
            let mut values = Vec::with_capacity(years.len() + 1);
            values.push("Toutes".to_owned());
            values.extend(years.into_iter().map(|year| year.to_string()));
            list.push(Filter::Select {
                name: "Année".to_owned(),
                values,
                default: 0,
            });
        } else {
            list.push(Filter::Separator {
                name: String::new(),
            });
            list.push(Filter::Header {
                name: FILTER_HINT.to_owned(),
            });
        }
        Ok(list)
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
        let mut series = self.get_catalogue().await?;
        series.sort_by(|left, right| right.date.cmp(&left.date));
        Ok(to_mangas_page(&series))
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let year = selected_state(filters, 1).and_then(|state| {
            let years = self.cached_years()?;
            state.checked_sub(1).and_then(|idx| years.get(idx).copied())
        });
        let needle = query.trim().to_lowercase();
        let mut series: Vec<SeriesDto> = self
            .get_catalogue()
            .await?
            .into_iter()
            .filter(|item| year.is_none_or(|target| item.year == target))
            .filter(|item| item.matches(&needle))
            .collect();

        match selected_state(filters, 0) {
            Some(1) => series.sort_by(|left, right| right.date.cmp(&left.date)),
            Some(2) => series.sort_by(|left, right| left.date.cmp(&right.date)),
            _ => {}
        }
        Ok(to_mangas_page(&series))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let series = self
            .get_series(&manga.url)
            .await?
            .ok_or_else(|| SourceError::Other("Série introuvable".to_owned()))?;
        Ok(MangaUpdate {
            manga: series.to_smanga(),
            chapters: series.to_chapters(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            chapter_urls.push(Some(Self::chapter_url(chapter)?));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = Self::chapter_url(chapter)?;
        let response = self.net.send(Request::get(url)).await?.success()?;
        let content_type = response
            .header("content-type")
            .unwrap_or("text/html")
            .to_owned();
        let reader: Option<ReaderDto> =
            ext_common::nextjs::extract_optional(&content_type, &response.body, |value| {
                value.get("images").is_some()
            })?;
        Ok(reader.map_or_else(Vec::new, ReaderDto::into_pages))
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
        let url = self.image_url(page).await?;
        let fetched = self.image(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.image(url).await
    }
}
