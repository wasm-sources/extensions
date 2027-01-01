#[cfg(target_arch = "wasm32")]
mod wasm;

mod nextjs;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://sleptmanga.com.tr";
const SOURCE_ID: i64 = 2_901_533_594_719_087_473;
const API_KEY: &str = "slept-flutter-xK9mP2wQ7vL4nJ8hB3cF6dR1";
const APP_VERSION: &str = "1.0.5";
const PAGE_SIZE: usize = 24;

const SORTS: [(&str, &str); 6] = [
    ("Son Güncellenen", "latest"),
    ("Popülerlik", "popular"),
    ("Yüksek Puan", "rating"),
    ("Görüntülenme", "views"),
    ("İsim (A-Z)", "name"),
    ("İsim (Z-A)", "name_desc"),
];

const STATUSES: [(&str, &str); 4] = [
    ("Tümü", "all"),
    ("Devam Ediyor", "ongoing"),
    ("Tamamlandı", "completed"),
    ("Ara Verildi", "hiatus"),
];

const TYPES: [(&str, &str); 4] = [
    ("Tümü", "all"),
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
];

const GENRES: [(&str, &str); 25] = [
    ("Fantastik", "fantastik"),
    ("Romantizm", "romantizm"),
    ("Drama", "drama"),
    ("Komedi", "komedi"),
    ("Aksiyon", "aksiyon"),
    ("Romantik", "romantik"),
    ("One-Shot", "one-shot"),
    ("Okul", "okul"),
    ("Korku", "korku"),
    ("Macera", "macera"),
    ("Doğaüstü", "dogaustu"),
    ("Shoujo", "shoujo"),
    ("Isekai", "isekai"),
    ("Shounen", "shounen"),
    ("Fantezi", "fantezi"),
    ("Dram", "dram"),
    ("Tragedy", "tragedy"),
    ("Suç", "suc"),
    ("Trajedi", "trajedi"),
    ("Romance", "romance"),
    ("Gizem", "gizem"),
    ("İntikam", "i-ntikam"),
    ("Politika", "politika"),
    ("Bilim Kurgu", "bilim-kurgu"),
    ("Okul Hayatı", "okul-hayati"),
];

const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SeriesDto {
    name: String,
    chapters: Vec<SeriesChapterDto>,
    description: Option<String>,
    cover: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    status: Option<String>,
    owner: Option<OwnerDto>,
}

impl SeriesDto {
    fn to_smanga(&self, manga: &SManga) -> SManga {
        let thumbnail_url = self
            .cover
            .as_deref()
            .filter(|cover| !cover.is_empty())
            .map(|cover| {
                if cover.starts_with("http") {
                    cover.to_owned()
                } else {
                    format!("{BASE_URL}{cover}")
                }
            });
        SManga {
            url: manga.url.clone(),
            title: Some(self.name.clone()),
            thumbnail_url,
            author: self.owner.as_ref().and_then(|owner| owner.username.clone()),
            description: self.description.clone(),
            genres: self.genres.clone(),
            original_language: manga
                .url
                .split('/')
                .nth(1)
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            genre: Some(self.genres.join(", ")),
            status: parse_status(self.status.as_deref()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            ..SManga::default()
        }
    }

    fn to_schapter_list(&self, encoded_path: &str) -> Vec<SChapter> {
        let mut chapters: Vec<SChapter> = self
            .chapters
            .iter()
            .map(|chapter| chapter.to_schapter(encoded_path))
            .collect();
        chapters.sort_by(|left, right| {
            right
                .chapter_number
                .partial_cmp(&left.chapter_number)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        chapters
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OwnerDto {
    username: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SeriesChapterDto {
    number: f64,
    chapter_title: Option<String>,
    created_at: Option<String>,
}

impl SeriesChapterDto {
    fn to_schapter(&self, encoded_path: &str) -> SChapter {
        let number = number_text(self.number);
        let name = self
            .chapter_title
            .as_deref()
            .filter(|title| !title.trim().is_empty() && *title != "$undefined")
            .map_or_else(|| format!("Bölüm {number}"), str::to_owned);
        SChapter {
            url: format!("{encoded_path}/{number}"),
            name,
            number: Some(ext_common::metadata::chapter_number_string(self.number)),
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "The legacy chapter number is f32"
            )]
            chapter_number: self.number as f32,
            scanlator: None,
            date_upload: parse_instant(
                self.created_at
                    .as_deref()
                    .map(|date| date.strip_prefix("$D").unwrap_or(date)),
            ),
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct ChapterDataDto {
    images: Vec<ImageDto>,
}

#[derive(Deserialize)]
struct ImageDto {
    url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PaginationDto {
    current_page: i32,
    total_pages: i32,
}

pub struct SleptManga {
    info: SourceInfo,
    net: Net,
}

impl SleptManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Slept Manga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Slept Manga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get(&self, url: &str) -> Result<Response, SourceError> {
        self.net.send(Request::get(url)).await?.success()
    }

    async fn fetch_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let response = self.get(url).await?;
        let html = response.text();
        let mangas = parse_mangas(&html)?;
        let has_next_page = pagination_has_next(&html).unwrap_or(mangas.len() >= PAGE_SIZE);
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn search_url(page: i32, query: &str, filters: &[FilterChange]) -> Result<Url, SourceError> {
        let mut url =
            Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("cannot push path".to_owned()))?
            .push("browse");
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("page", &page.to_string());
        if !query.is_empty() {
            pairs.append_pair("q", query);
        }
        let sort = selected(filters, 0, SORTS.len()).unwrap_or(0);
        pairs.append_pair("sort", SORTS.get(sort).map_or("", |(_, value)| *value));
        let status = selected(filters, 1, STATUSES.len()).unwrap_or(0);
        if let Some((_, value)) = STATUSES.get(status).filter(|(_, value)| *value != "all") {
            pairs.append_pair("status", value);
        }
        let kind = selected(filters, 2, TYPES.len()).unwrap_or(0);
        if let Some((_, value)) = TYPES.get(kind).filter(|(_, value)| *value != "all") {
            pairs.append_pair("type", value);
        }
        for (index, (_, value)) in GENRES.iter().enumerate() {
            if group_checked(filters, 4, index) {
                pairs.append_pair("genres", value);
            }
        }
        drop(pairs);
        Ok(url)
    }

    async fn fetch_details(&self, manga: &SManga) -> Result<SeriesDto, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", manga.url)).header("rsc", "1"))
            .await?
            .success()?;
        let body = response.text();
        let value = nextjs::extract_rsc(&body, &|value: &Value| {
            value.get("name").is_some() && value.get("chapters").is_some_and(Value::is_array)
        })
        .ok_or_else(|| SourceError::Other("Manga detayları bulunamadı".to_owned()))?;
        serde_json::from_value(value).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_pages(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = chapter_parts(&chapter.url)?;
        let response = self
            .net
            .send(
                Request::get(url)
                    .header("X-API-Key", API_KEY)
                    .header("X-App-Version", APP_VERSION),
            )
            .await?
            .success()?;
        let data: ChapterDataDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(data
            .images
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(if image.url.starts_with("http") {
                    image.url.clone()
                } else {
                    format!("{BASE_URL}{}", image.url)
                }),
                music_key: None,
            })
            .collect())
    }

    fn build_filters() -> Vec<Filter> {
        let mut filters = vec![
            Filter::Select {
                name: "Sıralama".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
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
                name: "Tür".to_owned(),
                values: TYPES.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
        ];
        filters.push(Filter::Group {
            name: "Kategoriler".to_owned(),
            filters: GENRES
                .iter()
                .map(|(label, _)| Filter::CheckBox {
                    name: (*label).to_owned(),
                    default: false,
                })
                .collect(),
        });
        filters
    }
}

fn selected(filters: &[FilterChange], position: i32, length: usize) -> Option<usize> {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|state| *state < length)
}

fn group_checked(filters: &[FilterChange], position: i32, index: usize) -> bool {
    filters
        .iter()
        .filter(|change| change.position == position)
        .filter_map(|change| change.group_change.as_deref())
        .any(|inner| {
            usize::try_from(inner.position).ok() == Some(index)
                && inner.check_box_state == Some(true)
        })
}

fn parse_mangas(html: &str) -> Result<Vec<SManga>, SourceError> {
    let doc = Html::parse_document(html);
    let group_selector = scraper::Selector::parse("div.group")
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let link_selector =
        scraper::Selector::parse("h3 a").map_err(|error| SourceError::Other(error.to_string()))?;
    let img_selector =
        scraper::Selector::parse("img").map_err(|error| SourceError::Other(error.to_string()))?;
    let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    let mut mangas = Vec::new();
    for element in doc.select(&group_selector) {
        let Some(link) = element.select(&link_selector).next() else {
            continue;
        };
        let Some(href) = absolute(base.as_str(), link.attr("href").unwrap_or("")) else {
            continue;
        };
        let parsed = Url::parse(&href).ok();
        if parsed
            .as_ref()
            .and_then(Url::path_segments)
            .and_then(|mut segments| segments.next())
            == Some("novel")
        {
            continue;
        }
        let link_text = el_text(link);
        let img = element.select(&img_selector).next();
        let title = if link_text.trim().is_empty() {
            img.and_then(|img| img.attr("alt"))
                .filter(|alt| !alt.trim().is_empty())
                .map(str::to_owned)
        } else {
            Some(link_text)
        };
        let Some(title) = title else {
            continue;
        };
        let url = parsed.map_or_else(|| href.clone(), |url| url.path().to_owned());
        let thumbnail_url =
            img.and_then(|img| absolute(base.as_str(), img.attr("src").unwrap_or("")));
        mangas.push(SManga {
            url,
            title: Some(title),
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn pagination_has_next(html: &str) -> Option<bool> {
    let value = nextjs::extract(html, &|value: &Value| {
        value.get("currentPage").is_some() && value.get("totalPages").is_some()
    })?;
    let pagination: PaginationDto = serde_json::from_value(value).ok()?;
    Some(pagination.current_page < pagination.total_pages)
}

fn chapter_parts(chapter_url: &str) -> Result<String, SourceError> {
    let url = if chapter_url.starts_with("http") {
        Url::parse(chapter_url).map_err(|error| SourceError::Other(error.to_string()))?
    } else {
        Url::parse(&format!("{BASE_URL}{chapter_url}"))
            .map_err(|error| SourceError::Other(error.to_string()))?
    };
    let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
    let slug = segments
        .len()
        .checked_sub(2)
        .and_then(|index| segments.get(index))
        .ok_or_else(|| SourceError::Other("invalid chapter url".to_owned()))?;
    let number = segments
        .last()
        .ok_or_else(|| SourceError::Other("invalid chapter url".to_owned()))?;
    Ok(format!("{BASE_URL}/api/chapters/{slug}/{number}/images"))
}

fn absolute(base: &str, href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() {
        return None;
    }
    Url::parse(base).ok()?.join(href).ok().map(Into::into)
}

fn el_text(element: scraper::ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_status(status: Option<&str>) -> i32 {
    match status {
        Some("Devam Ediyor") => ONGOING,
        Some("Tamamlandı") => COMPLETED,
        Some("Ara Verildi") => ON_HIATUS,
        _ => 0,
    }
}

fn number_text(number: f64) -> String {
    let text = number.to_string();
    text.strip_suffix(".0").unwrap_or(&text).to_owned()
}

fn parse_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
        .map_or(0, |date| date.timestamp_millis())
}

#[async_trait]
impl Source for SleptManga {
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
        self.fetch_list(&format!("{BASE_URL}/browse?sort=popular&page={page}"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list(&format!("{BASE_URL}/browse?sort=latest&page={page}"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = Self::search_url(page, query, filters)?;
        self.fetch_list(url.as_str()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let series = self.fetch_details(&manga).await?;
        let encoded_path = manga.url.trim_end_matches('/').to_owned();
        Ok(MangaUpdate {
            manga: series.to_smanga(&manga),
            chapters: series.to_schapter_list(&encoded_path),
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
        self.fetch_pages(chapter).await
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
        let fetched = self.get(&url).await?.into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url).await?.into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_urls_keep_the_builder_order() {
        let filters = vec![FilterChange {
            position: 0,
            select_state: Some(1),
            ..FilterChange::default()
        }];
        let url = SleptManga::search_url(2, "love", &filters).unwrap();
        assert_eq!(
            url.as_str(),
            "https://sleptmanga.com.tr/browse?page=2&q=love&sort=popular"
        );
        let url = SleptManga::search_url(1, "", &[]).unwrap();
        assert_eq!(
            url.as_str(),
            "https://sleptmanga.com.tr/browse?page=1&sort=latest"
        );
    }

    #[test]
    fn chapter_numbers_drop_the_trailing_zero() {
        assert_eq!(number_text(51.0), "51");
        assert_eq!(number_text(10.5), "10.5");
    }

    #[test]
    fn chapter_parts_split_the_slug_and_number() {
        assert_eq!(
            chapter_parts("/manhwa/olu-kosk/51").unwrap(),
            "https://sleptmanga.com.tr/api/chapters/olu-kosk/51/images"
        );
        assert_eq!(
            chapter_parts("https://sleptmanga.com.tr/manga/x/1").unwrap(),
            "https://sleptmanga.com.tr/api/chapters/x/1/images"
        );
    }

    #[test]
    fn series_map_their_statuses() {
        assert_eq!(parse_status(Some("Devam Ediyor")), 1);
        assert_eq!(parse_status(Some("Tamamlandı")), 2);
        assert_eq!(parse_status(Some("Ara Verildi")), 6);
        assert_eq!(parse_status(None), 0);
    }
}
