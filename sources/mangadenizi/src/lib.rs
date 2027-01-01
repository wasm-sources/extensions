#[cfg(target_arch = "wasm32")]
mod wasm;

mod scramble;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangadenizi.net";
const GRID_PARAM: &str = "scramble_grid";
const SEED_PARAM: &str = "scramble_seed";

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Varsayılan", ""),
    ("En Popüler", "popular"),
    ("Son Güncellenen", "latest"),
    ("En Yüksek Puan", "rating"),
    ("Alfabetik (A-Z)", "name"),
    ("Yıl (Yeni-Eski)", "year"),
];

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Tümü", ""),
    ("Devam Ediyor", "ongoing"),
    ("Tamamlandı", "completed"),
    ("Ara Verildi", "hiatus"),
    ("İptal Edildi", "cancelled"),
];

const CATEGORY_OPTIONS: &[(&str, &str)] = &[
    ("Tümü", ""),
    ("Aksiyon", "aksiyon"),
    ("Bilim Kurgu", "bilim-kurgu"),
    ("Doğaüstü", "dogaustu"),
    ("Dövüş Sanatları", "dovus-sanatlari"),
    ("Dram", "dram"),
    ("Ecchi", "ecchi"),
    ("Fantastik", "fantastik"),
    ("Gerilim", "gerilim"),
    ("Gizem", "gizem"),
    ("Hayattan Bir Parça", "hayattan-bir-parca"),
    ("Hayattan Kesitler", "hayattan-kesitler"),
    ("Komedi", "komedi"),
    ("Korku", "korku"),
    ("Macera", "macera"),
    ("Psikolojik", "psikolojik"),
    ("Romantizm", "romantizm"),
    ("Spor", "spor"),
    ("Tarihi", "tarihi"),
    ("Trajedi", "trajedi"),
];

const DEMOGRAPHIC_OPTIONS: &[(&str, &str)] = &[
    ("Tümü", ""),
    ("Genç Erkek (Shounen)", "1"),
    ("Genç Kız (Shoujo)", "2"),
    ("Yetişkin Erkek (Seinen)", "3"),
    ("Yetişkin Kadın (Josei)", "4"),
    ("Çocuk (Kodomo)", "5"),
];

pub struct MangaDenizi {
    info: SourceInfo,
    net: Net,
}

impl MangaDenizi {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 5_186_628_758_186_958_017,
                name: "MangaDenizi".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MangaDenizi ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn fetch(&self, url: &str) -> Result<Response, SourceError> {
        let request = Request::get(url)
            .header("Accept", "application/json")
            .header("Referer", format!("{BASE_URL}/manga"));
        self.net.send(request).await?.success()
    }

    async fn fetch_json<T: for<'de> Deserialize<'de>>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.fetch(url).await?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn fetch_index(&self, url: &str) -> Result<MangasPage, SourceError> {
        let response: ApiResponse<IndexData> = self.fetch_json(url).await?;
        let index = response.data.manga;
        Ok(MangasPage {
            mangas: index.data.into_iter().map(MangaDto::into_smanga).collect(),
            has_next_page: index.current_page < index.last_page,
        })
    }

    async fn fetch_details(&self, slug: &str) -> Result<MangaDto, SourceError> {
        let response: ApiResponse<DetailsData> = self
            .fetch_json(&format!("{BASE_URL}/api/v1/web/manga/{slug}"))
            .await?;
        Ok(response.data.manga)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.fetch(url).await?.into_fetched())
    }
}

#[async_trait]
impl Source for MangaDenizi {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            select_filter("Sıralama", SORT_OPTIONS),
            select_filter("Durum", STATUS_OPTIONS),
            select_filter("Kategori", CATEGORY_OPTIONS),
            select_filter("Demografi", DEMOGRAPHIC_OPTIONS),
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
        self.fetch_index(&format!(
            "{BASE_URL}/api/v1/web/manga?sort=popular&page={page}"
        ))
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_index(&format!(
            "{BASE_URL}/api/v1/web/manga?sort=latest&page={page}"
        ))
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut state = SearchState::default();
        for change in filters {
            state.apply(change);
        }
        let mut url = Url::parse(&format!("{BASE_URL}/api/v1/web/manga"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &page.to_string());
            if !query.trim().is_empty() {
                pairs.append_pair("q", query.trim());
            }
            if let Some((_, value)) = SORT_OPTIONS.get(state.sort)
                && !value.is_empty()
            {
                pairs.append_pair("sort", value);
            }
            if let Some((_, value)) = STATUS_OPTIONS.get(state.status)
                && !value.is_empty()
            {
                pairs.append_pair("status[]", value);
            }
            if let Some((_, value)) = CATEGORY_OPTIONS.get(state.category)
                && !value.is_empty()
            {
                pairs.append_pair("categories[]", value);
            }
            if let Some((_, value)) = DEMOGRAPHIC_OPTIONS.get(state.demographic)
                && !value.is_empty()
            {
                pairs.append_pair("demographics[]", value);
            }
        }
        self.fetch_index(url.as_str()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = strip_prefixes(&manga.url, &["/", "manga/"]);
        let details = self.fetch_details(&slug).await?;
        let chapters = details
            .chapters
            .iter()
            .map(|chapter| chapter.to_schapter(&details.slug))
            .collect();
        let mut manga = details.into_smanga();
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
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
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let trimmed = strip_prefixes(&chapter.url, &["/", "read/", "manga/"]);
        let manga_slug = trimmed.split('/').next().unwrap_or("");
        let chapter_slug = trimmed.split_once('/').map_or("", |(_, slug)| slug);
        let reader: ReaderDto = self
            .fetch_json(&format!(
                "{BASE_URL}/api/v1/reader/{manga_slug}/{chapter_slug}"
            ))
            .await?;
        reader
            .pages
            .iter()
            .enumerate()
            .map(|(index, page)| page.to_page(index))
            .collect()
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Err(SourceError::Other("missing image url".to_owned())),
        }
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
        let parsed = Url::parse(&url).map_err(|error| SourceError::Other(error.to_string()))?;
        let mut grid = None;
        let mut seed = None;
        for (key, value) in parsed.query_pairs() {
            if key == GRID_PARAM {
                grid = value.parse::<u32>().ok();
            } else if key == SEED_PARAM {
                seed = value.parse::<i64>().ok();
            }
        }
        let fetched = match (grid, seed) {
            (Some(grid), Some(seed)) => {
                let clean = scramble::clean_url(&url)?;
                let response = self.fetch(&clean).await?;
                Fetched {
                    content_type: "image/jpeg".to_owned(),
                    body: scramble::descramble(&response.body, grid, seed),
                }
            }
            _ => self.fetch_to_file(&url).await?,
        };
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[derive(Deserialize)]
struct ApiResponse<T> {
    data: T,
}

#[derive(Deserialize)]
struct IndexData {
    manga: ListData,
}

#[derive(Deserialize)]
struct DetailsData {
    manga: MangaDto,
}

#[derive(Deserialize)]
struct ListData {
    data: Vec<MangaDto>,
    current_page: i32,
    last_page: i32,
}

#[derive(Deserialize)]
struct MangaDto {
    title: String,
    slug: String,
    cover_url: Option<String>,
    cover_thumb_url: Option<String>,
    description: Option<String>,
    status: Option<String>,
    #[serde(default)]
    categories: Vec<CategoryDto>,
    #[serde(default)]
    genres: Vec<CategoryDto>,
    #[serde(default)]
    authors: Vec<AuthorDto>,
    #[serde(default)]
    chapters: Vec<ChapterDto>,
}

impl MangaDto {
    fn into_smanga(self) -> SManga {
        let status = match self.status.as_deref() {
            Some("ongoing") => 1,
            Some("completed") => 2,
            _ => 0,
        };
        let mut names: Vec<String> = Vec::new();
        for category in self.categories.iter().chain(self.genres.iter()) {
            if !names.contains(&category.name) {
                names.push(category.name.clone());
            }
        }
        let author = self
            .authors
            .iter()
            .map(|author| author.name.clone())
            .collect::<Vec<_>>()
            .join(", ");
        SManga {
            url: format!("/manga/{}", self.slug),
            title: Some(self.title),
            artist: None,
            author: Some(author),
            description: self.description,
            genre: Some(names.join(", ")),
            status,
            thumbnail_url: self.cover_url.or(self.cover_thumb_url),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct CategoryDto {
    name: String,
}

#[derive(Deserialize)]
struct AuthorDto {
    name: String,
}

#[derive(Deserialize)]
struct ChapterDto {
    number: Value,
    title: Option<String>,
    slug: String,
    published_at: Option<String>,
}

impl ChapterDto {
    fn to_schapter(&self, manga_slug: &str) -> SChapter {
        let number = match &self.number {
            Value::String(value) => value.clone(),
            other @ (Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::Array(_)
            | Value::Object(_)) => other.to_string(),
        };
        let mut name = format!("Bölüm {number}");
        if let Some(title) = self
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
        {
            name.push_str(": ");
            name.push_str(title);
        }
        SChapter {
            url: format!("/read/{manga_slug}/{}", self.slug),
            name,
            chapter_number: number.parse::<f32>().unwrap_or(-1.0),
            scanlator: None,
            date_upload: parse_date(self.published_at.as_deref()),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct ReaderDto {
    #[serde(default)]
    pages: Vec<ReaderPageDto>,
}

#[derive(Deserialize)]
struct ReaderPageDto {
    image_url: String,
    scramble: Option<ScrambleDto>,
}

impl ReaderPageDto {
    fn to_page(&self, index: usize) -> Result<Page, SourceError> {
        let image_url = match &self.scramble {
            Some(scramble)
                if scramble.method.as_deref() == Some("tiled-v1")
                    && scramble.grid.is_some()
                    && scramble.seed.is_some() =>
            {
                let mut url = Url::parse(&self.image_url)
                    .map_err(|error| SourceError::Other(error.to_string()))?;
                {
                    let mut pairs = url.query_pairs_mut();
                    if let Some(grid) = scramble.grid {
                        pairs.append_pair(GRID_PARAM, &grid.to_string());
                    }
                    if let Some(seed) = scramble.seed {
                        pairs.append_pair(SEED_PARAM, &seed.to_string());
                    }
                }
                url.to_string()
            }
            _ => self.image_url.clone(),
        };
        Ok(Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(image_url),
            music_key: None,
        })
    }
}

#[derive(Deserialize)]
struct ScrambleDto {
    method: Option<String>,
    grid: Option<i32>,
    seed: Option<i64>,
}

fn parse_date(raw: Option<&str>) -> i64 {
    raw.and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map_or(0, |date| date.with_timezone(&Utc).timestamp_millis())
}

fn strip_prefixes(value: &str, prefixes: &[&str]) -> String {
    let mut current = value.trim();
    for prefix in prefixes {
        current = current.strip_prefix(prefix).unwrap_or(current);
    }
    current.to_owned()
}

fn select_filter(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

#[derive(Default)]
struct SearchState {
    sort: usize,
    status: usize,
    category: usize,
    demographic: usize,
}

impl SearchState {
    fn apply(&mut self, change: &FilterChange) {
        let Some(index) = change
            .select_state
            .and_then(|state| usize::try_from(state).ok())
        else {
            return;
        };
        match change.position {
            0 => self.sort = index,
            1 => self.status = index,
            2 => self.category = index,
            3 => self.demographic = index,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chapter(number: Value, title: Option<&str>) -> ChapterDto {
        ChapterDto {
            number,
            title: title.map(str::to_owned),
            slug: "392".to_owned(),
            published_at: Some("2026-08-08T14:56:00.000000Z".to_owned()),
        }
    }

    #[test]
    fn chapter_names_use_the_number_and_optional_title() {
        let chapter = chapter(Value::from(392), Some("Vazgeçmenin de Ötesinde [Son]"));
        let parsed = chapter.to_schapter("black-clover");
        assert_eq!(parsed.url, "/read/black-clover/392");
        assert_eq!(parsed.name, "Bölüm 392: Vazgeçmenin de Ötesinde [Son]");
        assert_eq!(parsed.chapter_number, 392.0);
        assert_eq!(parsed.date_upload, 1_786_200_960_000);
    }

    #[test]
    fn chapter_names_accept_string_numbers_and_skip_blank_titles() {
        let chapter = chapter(Value::from("12.5"), Some(" "));
        let parsed = chapter.to_schapter("x");
        assert_eq!(parsed.name, "Bölüm 12.5");
        assert_eq!(parsed.chapter_number, 12.5);
    }
}
