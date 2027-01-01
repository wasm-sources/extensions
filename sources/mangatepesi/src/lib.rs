#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{NaiveDateTime, TimeZone};
use chrono_tz::Europe::Istanbul;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangatepesi.com";
const API_URL: &str = "https://api.mangatepesi.com";
const SOURCE_ID: i64 = 4_148_262_432_517_288_785;

const SORTS: &[(&str, &str)] = &[
    ("Varsayılan", "normal-siralama"),
    ("Okunma ↓", "azalan-siralama"),
    ("Okunma ↑", "artan-siralama"),
];

const TYPES: &[(&str, &str)] = &[
    ("Hepsi", "tum-turler"),
    ("Webtoon", "webtoon"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Manga", "manga"),
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MangaDto {
    manga_id: i64,
    title: String,
    title_url: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    img_url: Option<String>,
    #[serde(default)]
    manga_type: Option<String>,
    #[serde(default)]
    manga_status: Option<String>,
    #[serde(default)]
    manga_categories: Option<String>,
    #[serde(default)]
    manga_start_date: Option<String>,
}

impl MangaDto {
    fn url(&self) -> String {
        format!("/manga/{}/{}", self.title_url, self.manga_id)
    }

    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.url(),
            title: Some(self.title.trim().to_owned()),
            thumbnail_url: self.img_url.clone(),
            ..SManga::default()
        }
    }

    fn to_smanga_details(&self) -> SManga {
        let mut details = self.to_smanga();
        details.genre = genre_text(self.manga_type.as_deref(), self.manga_categories.as_deref());
        details.status = self.manga_status.as_deref().map_or(0, status_code);
        details.original_language = self
            .manga_type
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned);
        details.extra_info = self
            .manga_start_date
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| ext_common::api::ExtraInfo {
                label: "Yıl".to_owned(),
                value: value.to_owned(),
            })
            .into_iter()
            .collect();
        details.description = markdown_description(
            self.description.as_deref(),
            self.manga_start_date.as_deref(),
        );
        details
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MangaDetailsDto {
    manga: MangaDto,
    chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterDto {
    id: i64,
    chapter_name: String,
    chapter_name_url: String,
    #[serde(default)]
    created_at: Option<String>,
}

impl ChapterDto {
    fn to_schapter(&self, manga: &MangaDto) -> SChapter {
        let series = manga
            .url()
            .rsplit_once('/')
            .map_or_else(String::new, |(series, _)| series.to_owned());
        SChapter {
            url: format!("{series}/{}/{}", self.chapter_name_url, self.id),
            name: self.chapter_name.trim().to_owned(),
            date_upload: parse_date(self.created_at.as_deref()),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterPagesDto {
    images: Vec<ImageDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImageDto {
    img_url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HomeDto {
    last_fifteen_chapters: Vec<HomeChapterDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HomeChapterDto {
    manga: MangaDto,
}

pub struct MangaTepesi {
    info: SourceInfo,
    net: Net,
}

impl MangaTepesi {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Manga Tepesi".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Manga Tepesi ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn xhr(url: String, referer: Option<String>) -> Request {
        let request = Request::get(url).header("X-Requested-With", "XMLHttpRequest");
        if let Some(referer) = referer {
            request.header("Referer", referer)
        } else {
            request
        }
    }

    async fn json<T: serde::de::DeserializeOwned>(
        &self,
        request: Request,
    ) -> Result<T, SourceError> {
        let response = self.net.send(request).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse json: {error}")))
    }

    async fn manga_list(
        &self,
        sort: &str,
        manga_type: &str,
        query: &str,
    ) -> Result<MangasPage, SourceError> {
        let url = format!("{API_URL}/api/mangaList?siralama={sort}&tur={manga_type}");
        let mangas: Vec<MangaDto> = self.json(Self::xhr(url, None)).await?;
        let needle = query.trim().to_lowercase();
        let mangas = mangas
            .iter()
            .map(MangaDto::to_smanga)
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .unwrap_or_default()
                    .to_lowercase()
                    .contains(&needle)
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn chapter_pages(&self, path: &str) -> Result<ChapterPagesDto, SourceError> {
        let rest = path.strip_prefix("/manga/").unwrap_or(path);
        let parts: Vec<&str> = rest.split('/').collect();
        let (Some(series), Some(chapter), Some(id)) = (parts.first(), parts.get(1), parts.get(2))
        else {
            return Err(SourceError::Other(format!("invalid chapter path {path}")));
        };
        let url = format!("{API_URL}/api/manga/{series}/chapter/{chapter}/{id}");
        self.json(Self::xhr(url, Some(format!("{BASE_URL}{path}"))))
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

fn genre_text(manga_type: Option<&str>, categories: Option<&str>) -> Option<String> {
    let mut values: Vec<String> = manga_type.map_or_else(Vec::new, |value| vec![value.to_owned()]);
    values.extend(categories.unwrap_or_default().split(',').map(str::to_owned));
    let mut seen = HashSet::new();
    let values: Vec<String> = values
        .into_iter()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .filter(|value| seen.insert(value.clone()))
        .collect();
    (!values.is_empty()).then(|| values.join(", "))
}

fn status_code(status: &str) -> i32 {
    match status.trim() {
        "Devam Ediyor" | "Güncel" => 1,
        "Tamamlandı" => 2,
        "Bırakıldı" => 7,
        "Sezon Finali" => 6,
        _ => 0,
    }
}

fn markdown_description(description: Option<&str>, year: Option<&str>) -> Option<String> {
    let mut sections = Vec::new();
    if let Some(text) = description.map(str::trim).filter(|text| !text.is_empty()) {
        sections.push(escape_markdown(text));
    }
    if let Some(year) = year.map(str::trim).filter(|text| !text.is_empty()) {
        sections.push(format!("**Yıl:** {}", escape_markdown(year)));
    }
    (!sections.is_empty()).then(|| sections.join("\n\n"))
}

fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let line = line.trim_start_matches([' ', '\t']);
        let escaped = line
            .chars()
            .fold(String::with_capacity(line.len()), |mut acc, c| {
                if matches!(c, '\\' | '*' | '_' | '[' | ']' | '<') {
                    acc.push('\\');
                }
                acc.push(c);
                acc
            });
        if starts_markdown_block(&escaped) {
            out.push('\\');
        }
        out.push_str(&escaped);
    }
    out
}

fn starts_markdown_block(line: &str) -> bool {
    let mut chars = line.chars();
    match chars.next() {
        Some('>' | '#') => true,
        Some('-' | '+') => chars.next().is_none_or(|next| next == ' '),
        _ => false,
    }
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return 0;
    };
    NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S"))
        .ok()
        .and_then(|naive| Istanbul.from_local_datetime(&naive).single())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn selection(filters: &[FilterChange], position: i32) -> Option<usize> {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

#[async_trait]
impl Source for MangaTepesi {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sırala".to_owned(),
                values: SORTS.iter().map(|(name, _)| (*name).to_owned()).collect(),
                default: 1,
            },
            Filter::Select {
                name: "Tür".to_owned(),
                values: TYPES.iter().map(|(name, _)| (*name).to_owned()).collect(),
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list("azalan-siralama", "tum-turler", "").await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let home: HomeDto = self
            .json(Self::xhr(format!("{API_URL}/api/home"), None))
            .await?;
        let mut seen = HashSet::new();
        let mangas = home
            .last_fifteen_chapters
            .iter()
            .map(|chapter| chapter.manga.to_smanga())
            .filter(|manga| seen.insert(manga.url.clone()))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = selection(filters, 0)
            .and_then(|index| SORTS.get(index))
            .map_or("azalan-siralama", |(_, value)| *value);
        let manga_type = selection(filters, 1)
            .and_then(|index| TYPES.get(index))
            .map_or("tum-turler", |(_, value)| *value);
        self.manga_list(sort, manga_type, query).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{API_URL}/api{}", manga.url);
        let details: MangaDetailsDto = self
            .json(Self::xhr(url, Some(format!("{BASE_URL}{}", manga.url))))
            .await?;
        let chapters = details
            .chapters
            .iter()
            .map(|chapter| chapter.to_schapter(&details.manga))
            .rev()
            .collect();
        let mut details = details.manga.to_smanga_details();
        details.initialized = true;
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
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let pages = self.chapter_pages(&chapter.url).await?;
        Ok(pages
            .images
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.img_url.clone()),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_read_in_istanbul_time() {
        assert_eq!(parse_date(Some("2022-01-28T21:04:48")), 1_643_393_088_000);
        assert_eq!(parse_date(Some("2022-02-11T21:21:36")), 1_644_603_696_000);
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("2022-01-28")), 0);
    }

    #[test]
    fn genres_keep_the_order_and_drop_blanks() {
        assert_eq!(
            genre_text(Some("Manhua"), Some("")),
            Some("Manhua".to_owned())
        );
        assert_eq!(
            genre_text(Some("Manga"), Some("Action, Action, Drama")),
            Some("Manga, Action, Drama".to_owned())
        );
        assert_eq!(genre_text(None, None), None);
    }

    #[test]
    fn descriptions_end_with_the_start_year() {
        assert_eq!(
            markdown_description(Some("Plot"), Some("2017")).as_deref(),
            Some("Plot\n\n**Yıl:** 2017")
        );
        assert_eq!(
            markdown_description(None, Some("2017")).as_deref(),
            Some("**Yıl:** 2017")
        );
        assert_eq!(markdown_description(Some(" "), None), None);
    }

    #[test]
    fn chapter_urls_extend_the_series_path() {
        let manga = MangaDto {
            manga_id: 4,
            title: "Strongest Anti META".to_owned(),
            title_url: "strongest-anti-meta".to_owned(),
            description: None,
            img_url: None,
            manga_type: None,
            manga_status: None,
            manga_categories: None,
            manga_start_date: None,
        };
        let chapter = ChapterDto {
            id: 1924,
            chapter_name: "329.Bölüm".to_owned(),
            chapter_name_url: "329-bolum".to_owned(),
            created_at: None,
        };
        let chapter = chapter.to_schapter(&manga);
        assert_eq!(chapter.url, "/manga/strongest-anti-meta/329-bolum/1924");
    }

    #[test]
    fn statuses_map_to_the_smanga_codes() {
        assert_eq!(status_code("Devam Ediyor"), 1);
        assert_eq!(status_code("Güncel"), 1);
        assert_eq!(status_code("Tamamlandı"), 2);
        assert_eq!(status_code("Bırakıldı"), 7);
        assert_eq!(status_code("Sezon Finali"), 6);
        assert_eq!(status_code("Other"), 0);
    }
}
