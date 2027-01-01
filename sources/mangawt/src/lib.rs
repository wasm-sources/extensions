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
use serde_json::{Map, Number, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangawt.com";
const API_URL: &str = "https://mangawt.com/api";
const SOURCE_ID: i64 = 9_068_262_319_581_900_273;
const PAGE_SIZE: i32 = 20;

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("En Popüler", "popular"),
    ("Son Güncelleme", "updated"),
    ("Yeni Eklenen", "newest"),
    ("En Yüksek Puan", "rated"),
    ("En Çok Görüntülenen", "views"),
];

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Tümü", ""),
    ("Devam Ediyor", "ongoing"),
    ("Tamamlandı", "completed"),
    ("Ara Verildi", "hiatus"),
];

const TYPE_OPTIONS: &[(&str, &str)] = &[
    ("Tümü", ""),
    ("Manga", "Manga"),
    ("Manhwa", "Manhwa"),
    ("Manhua", "Manhua"),
    ("Webtoon", "Webtoon"),
];

const GENRE_OPTIONS: &[(&str, &str)] = &[
    ("Tümü", ""),
    ("Aksiyon", "Action"),
    ("Macera", "Adventure"),
    ("Komedi", "Comedy"),
    ("Şeytan", "Demon"),
    ("Drama", "Drama"),
    ("Ecchi", "Ecchi"),
    ("Fantastik", "Fantasy"),
    ("Harem", "Harem"),
    ("Tarihi", "Historical"),
    ("Korku", "Horror"),
    ("Isekai", "Isekai"),
    ("Dövüş Sanatları", "Martial Arts"),
    ("Yetişkin", "Mature"),
    ("Reenkarnasyon", "Reincarnation"),
    ("Romantik", "Romance"),
    ("Okul Hayatı", "School Life"),
    ("Bilim Kurgu", "Sci-Fi"),
    ("Seinen", "Seinen"),
    ("Shounen", "Shounen"),
    ("Doğaüstü", "Supernatural"),
    ("Trajedi", "Tragedy"),
];

#[derive(Deserialize)]
struct MangaListResponse {
    mangas: Vec<MangaDto>,
    page: i32,
    pages: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MangaDto {
    #[serde(rename = "_id")]
    id: String,
    slug: String,
    title: String,
    cover_url: String,
    #[serde(rename = "type")]
    manga_type: Option<String>,
    status: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    author: Option<String>,
    artist: Option<String>,
    description: Option<String>,
    #[serde(default)]
    alt_titles: Vec<String>,
    #[serde(default)]
    chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterDto {
    #[serde(rename = "_id")]
    id: String,
    number: f32,
    title: String,
    #[serde(default)]
    locked: bool,
    lock_expires_at: Option<String>,
    publish_at: Option<String>,
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct PageListResponse {
    pages: Vec<PageDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageDto {
    page_number: i32,
    signed_url: String,
}

pub struct MangaWT {
    info: SourceInfo,
    net: Net,
    clock: Clock,
}

fn non_blank(value: Option<&str>) -> Option<String> {
    value
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
}

fn parse_status(status: Option<&str>) -> i32 {
    match status {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("hiatus") => 6,
        _ => 0,
    }
}

fn parse_iso_ms(value: Option<&str>) -> i64 {
    value
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map_or(0, |dt| dt.timestamp_millis())
}

fn format_chapter_number(number: f32) -> String {
    let raw = number.to_string();
    raw.strip_suffix(".0").unwrap_or(&raw).to_owned()
}

fn to_smanga(dto: &MangaDto, initialized: bool) -> SManga {
    let mut genre_parts = Vec::new();
    if let Some(manga_type) = &dto.manga_type {
        genre_parts.push(manga_type.as_str());
    }
    for genre in &dto.genres {
        genre_parts.push(genre.as_str());
    }
    let genre = if genre_parts.is_empty() {
        None
    } else {
        Some(genre_parts.join(", "))
    };

    let mut desc = String::new();
    if let Some(raw) = &dto.description {
        desc.push_str(raw.trim());
    }
    if !dto.alt_titles.is_empty() {
        if !desc.is_empty() {
            desc.push_str("\n\n");
        }
        desc.push_str("Alternatif isimler: ");
        desc.push_str(&dto.alt_titles.join(", "));
    }
    let description = if desc.trim().is_empty() {
        None
    } else {
        Some(desc)
    };

    SManga {
        url: dto.slug.clone(),
        title: Some(dto.title.clone()),
        thumbnail_url: Some(dto.cover_url.clone()),
        artist: non_blank(dto.artist.as_deref()),
        author: non_blank(dto.author.as_deref()),
        original_language: dto
            .manga_type
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned),
        alt_titles: dto.alt_titles.clone(),
        description,
        genre,
        status: parse_status(dto.status.as_deref()),
        initialized,
        memo: Map::new(),
        ..SManga::default()
    }
}

fn to_schapter(dto: &ChapterDto, manga_id: &str, slug: &str) -> SChapter {
    let mut memo = Map::new();
    memo.insert("mangaId".to_owned(), Value::String(manga_id.to_owned()));
    memo.insert("slug".to_owned(), Value::String(slug.to_owned()));
    memo.insert(
        "number".to_owned(),
        Value::String(format_chapter_number(dto.number)),
    );
    if dto.locked {
        memo.insert(
            "lockedUntil".to_owned(),
            Value::Number(Number::from(parse_iso_ms(dto.lock_expires_at.as_deref()))),
        );
    }
    let name = if dto.locked {
        format!("{} 🔒", dto.title)
    } else {
        dto.title.clone()
    };
    let date_upload = parse_iso_ms(dto.publish_at.as_deref().or(dto.created_at.as_deref()));

    SChapter {
        url: dto.id.clone(),
        name,
        number: Some(dto.number.to_string()),
        content_access: if dto.locked {
            ext_common::api::ContentAccess::Locked
        } else {
            ext_common::api::ContentAccess::Open
        },
        chapter_number: dto.number,
        scanlator: None,
        date_upload,
        memo,
        ..Default::default()
    }
}

fn select_value<'a>(
    filters: &[FilterChange],
    position: i32,
    options: &'a [(&str, &str)],
    default: &'a str,
) -> &'a str {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|idx| usize::try_from(idx).ok())
        .and_then(|idx| options.get(idx))
        .map_or(default, |(_, value)| *value)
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

impl MangaWT {
    #[must_use]
    pub fn new(lang: &str, net: Net, clock: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangaWT".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MangaWT ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            clock,
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn manga_list(
        &self,
        page: i32,
        query: &str,
        sort: &str,
        status: &str,
        manga_type: &str,
        genre: &str,
    ) -> Result<MangasPage, SourceError> {
        let endpoint = if genre.trim().is_empty() {
            format!("{API_URL}/mangas")
        } else {
            format!("{API_URL}/mangas/genre/{genre}")
        };
        let mut url =
            Url::parse(&endpoint).map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            if !query.trim().is_empty() && genre.trim().is_empty() {
                pairs.append_pair("q", query);
            }
            pairs.append_pair("sort", sort);
            if !status.trim().is_empty() {
                pairs.append_pair("status", status);
            }
            if !manga_type.trim().is_empty() {
                pairs.append_pair("type", manga_type);
            }
            pairs.append_pair("page", &page.to_string());
            pairs.append_pair("limit", &PAGE_SIZE.to_string());
        }

        let response: MangaListResponse = self.get_json(url.as_str()).await?;
        let mangas = response
            .mangas
            .iter()
            .map(|dto| to_smanga(dto, false))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: response.page < response.pages,
        })
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/manga/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        let slug = chapter
            .memo
            .get("slug")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let number = chapter
            .memo
            .get("number")
            .and_then(Value::as_str)
            .unwrap_or_default();
        format!("{BASE_URL}/manga/{slug}/chapter/{number}")
    }
}

#[async_trait]
impl Source for MangaWT {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            select_filter("Sıralama", SORT_OPTIONS),
            select_filter("Durum", STATUS_OPTIONS),
            select_filter("Tür", TYPE_OPTIONS),
            select_filter("Kategori", GENRE_OPTIONS),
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
        self.manga_list(page, "", "popular", "", "", "").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(page, "", "updated", "", "", "").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = select_value(filters, 0, SORT_OPTIONS, "popular");
        let status = select_value(filters, 1, STATUS_OPTIONS, "");
        let manga_type = select_value(filters, 2, TYPE_OPTIONS, "");
        let genre = select_value(filters, 3, GENRE_OPTIONS, "");
        self.manga_list(page, query.trim(), sort, status, manga_type, genre)
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let trimmed = manga.url.trim_matches('/');
        let slug = trimmed.rsplit('/').next().unwrap_or(trimmed);
        let details: MangaDto = self
            .get_json(&format!("{API_URL}/mangas/slug/{slug}"))
            .await?;
        let mut sorted_chapters = details.chapters.iter().collect::<Vec<_>>();
        sorted_chapters.sort_by(|a, b| b.number.total_cmp(&a.number));
        let chapter_list = sorted_chapters
            .into_iter()
            .map(|ch| to_schapter(ch, &details.id, &details.slug))
            .collect();
        Ok(MangaUpdate {
            manga: to_smanga(&details, true),
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if let Some(locked_until) = chapter.memo.get("lockedUntil").and_then(Value::as_i64)
            && locked_until > (self.clock)()
        {
            return Err(SourceError::Other(
                "Bölüm kilitli, henüz yayınlanmadı".to_owned(),
            ));
        }
        let manga_id = chapter
            .memo
            .get("mangaId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let number = chapter
            .memo
            .get("number")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let url = format!("{API_URL}/mangas/{manga_id}/chapters/{number}/pages");
        let mut pages = self.get_json::<PageListResponse>(&url).await?.pages;
        pages.sort_by_key(|page| page.page_number);
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.signed_url),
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
        let url = self.image_url(page).await?;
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
