#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangaar.com";
const SOURCE_ID: i64 = 262_751_737_011_215_494;
const NAME: &str = "مانغا عربي";
const TYPE_POSITION: i32 = 0;
const STATUS_POSITION: i32 = 1;
const FILTER_HINT: &str = "اضغط على 'إعادة تعيين' لتحميل الفلاتر";

const TYPES: &[(&str, Option<&str>)] = &[
    ("الكل", None),
    ("مانغا", Some("manga")),
    ("مانهوا", Some("manhwa")),
    ("مانها", Some("manhua")),
];

const STATUSES: &[(&str, Option<&str>)] = &[
    ("الكل", None),
    ("مستمرة", Some("active")),
    ("منتهية", Some("finished")),
    ("متوقفة", Some("hiatus")),
    ("ملغية", Some("cancelled")),
];

const TYPE_LABELS: &[(&str, &str)] = &[
    ("manga", "مانغا"),
    ("manhwa", "مانهوا"),
    ("manhua", "مانها"),
];

#[derive(Deserialize)]
struct MangaListDto {
    manga: Vec<MangaDto>,
    has_more: bool,
}

#[derive(Deserialize)]
struct TrendingDto {
    popular: Vec<MangaDto>,
    trending: Vec<MangaDto>,
}

#[derive(Deserialize)]
struct MangaDto {
    id: i64,
    title: String,
    cover_url: Option<String>,
}

impl MangaDto {
    fn to_smanga(&self, base: Option<&Url>) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.title.clone()),
            thumbnail_url: cover_url(self.cover_url.as_deref(), base),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct RecentChaptersDto {
    chapters: Vec<RecentChapterDto>,
}

#[derive(Deserialize)]
struct RecentChapterDto {
    manga_id: i64,
    manga_title: String,
    cover_url: Option<String>,
}

impl RecentChapterDto {
    fn to_smanga(&self, base: Option<&Url>) -> SManga {
        SManga {
            url: self.manga_id.to_string(),
            title: Some(self.manga_title.clone()),
            thumbnail_url: cover_url(self.cover_url.as_deref(), base),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct MangaDetailsDto {
    id: i64,
    title: String,
    title_en: Option<String>,
    cover_url: Option<String>,
    #[serde(rename = "description_ar")]
    description: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    year: Option<i32>,
    #[serde(rename = "status_ar")]
    status: Option<String>,
}

impl MangaDetailsDto {
    fn to_smanga(&self, base: Option<&Url>) -> SManga {
        let genre = self
            .kind
            .as_deref()
            .and_then(|kind| TYPE_LABELS.iter().find(|(key, _)| *key == kind))
            .map(|(_, label)| (*label).to_owned());
        SManga {
            url: self.id.to_string(),
            title: Some(self.title.clone()),
            thumbnail_url: cover_url(self.cover_url.as_deref(), base),
            author: self
                .author
                .clone()
                .filter(|author| !author.trim().is_empty()),
            artist: self
                .artist
                .clone()
                .filter(|artist| !artist.trim().is_empty()),
            genre,
            status: match self.status.as_deref() {
                Some("مستمر") => 1,
                Some("مكتمل") => 2,
                Some("متوقف") => 3,
                Some("ملغي") => 5,
                _ => 0,
            },
            original_language: self
                .kind
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            alt_titles: self.title_en.clone().into_iter().collect(),
            description: markdown_description(
                self.year.map(|year| year.to_string()),
                self.description.as_deref(),
                self.title_en.as_deref(),
            ),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct ChapterListDto {
    chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
struct ChapterDto {
    id: i64,
    episode_number: f64,
    mangadex_chapter_id: Option<String>,
    title: Option<String>,
    publish_date: Option<String>,
    badge_type: Option<String>,
}

impl ChapterDto {
    fn to_schapter(&self, manga_id: &str) -> SChapter {
        let number = episode_number_text(self.episode_number);
        let subtitle = self
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
            .filter(|title| *title != format!("الفصل {number}"));
        let name = subtitle.map_or_else(
            || format!("الفصل {number}"),
            |subtitle| format!("الفصل {number} - {subtitle}"),
        );
        let mut memo = Map::new();
        memo.insert("manga".to_owned(), Value::from(manga_id));
        memo.insert("number".to_owned(), Value::from(number.clone()));
        if self.badge_type.as_deref() != Some("translated")
            && let Some(mangadex) = self.mangadex_chapter_id.as_deref()
        {
            memo.insert("mangadex".to_owned(), Value::from(mangadex));
        }
        SChapter {
            url: self.id.to_string(),
            name,
            number: Some(ext_common::metadata::chapter_number_string(
                self.episode_number,
            )),
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "Only the legacy chapter_number field requires f32"
            )]
            chapter_number: self.episode_number as f32,
            date_upload: parse_instant(self.publish_date.as_deref()),
            scanlator: Some(
                match self.badge_type.as_deref() {
                    Some("translated") => "مترجم",
                    Some("arabic") => "عربي",
                    _ => "إنجليزي",
                }
                .to_owned(),
            ),
            memo,
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct LocalPagesDto {
    pages: Vec<String>,
}

#[derive(Deserialize)]
struct ProxyPagesDto {
    pages: Vec<ProxyPageDto>,
}

#[derive(Deserialize)]
struct ProxyPageDto {
    url: String,
}

fn episode_number_text(number: f64) -> String {
    let text = format!("{number}");
    match text.strip_suffix(".0") {
        Some(trimmed) => trimmed.to_owned(),
        None => text,
    }
}

fn escape_markdown(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' | '*' | '_' | '[' | ']' | '<' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn markdown_description(
    year: Option<String>,
    description: Option<&str>,
    title_en: Option<&str>,
) -> Option<String> {
    let mut sections: Vec<String> = Vec::new();
    if let Some(year) = year.filter(|year| !year.trim().is_empty()) {
        sections.push(year.trim().to_owned());
    }
    if let Some(description) = description
        .map(str::trim)
        .filter(|description| !description.is_empty())
    {
        sections.push(escape_markdown(description));
    }
    if let Some(title) = title_en.map(str::trim).filter(|title| !title.is_empty()) {
        sections.push(format!(
            "**Alternative Names:**\n- {}",
            escape_markdown(title)
        ));
    }
    if sections.is_empty() {
        None
    } else {
        Some(sections.join("\n\n"))
    }
}

fn resolve_page(base: Option<&Url>, path: &str) -> Result<String, SourceError> {
    let base = base.ok_or_else(|| SourceError::Other("invalid base url".to_owned()))?;
    base.join(path)
        .map(|url| url.to_string())
        .map_err(|error| SourceError::Other(error.to_string()))
}

fn to_pages(urls: Vec<String>) -> Vec<Page> {
    urls.into_iter()
        .enumerate()
        .map(|(index, url)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(url),
            music_key: None,
        })
        .collect()
}

fn cover_url(cover: Option<&str>, base: Option<&Url>) -> Option<String> {
    let cover = cover?;
    let base = base?;
    base.join(cover).ok().map(Into::into)
}

fn parse_instant(text: Option<&str>) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    if let Ok(date) = DateTime::parse_from_rfc3339(text) {
        return date.timestamp_millis();
    }
    let Some(offset) = FixedOffset::east_opt(0) else {
        return 0;
    };
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|midnight| offset.from_local_datetime(&midnight).single())
        .map_or(0, |instant| instant.timestamp_millis())
}

pub struct MangaAR {
    info: SourceInfo,
    net: Net,
}

impl MangaAR {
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

    fn base_url() -> Option<Url> {
        Url::parse(BASE_URL).ok()
    }

    fn api(path: &str) -> String {
        format!("{BASE_URL}/api{path}")
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    fn list_dto(dto: &MangaListDto) -> MangasPage {
        let base = Self::base_url();
        MangasPage {
            mangas: dto
                .manga
                .iter()
                .map(|manga| manga.to_smanga(base.as_ref()))
                .collect(),
            has_next_page: dto.has_more,
        }
    }

    fn distinct(mangas: Vec<SManga>) -> Vec<SManga> {
        let mut seen = Vec::new();
        mangas
            .into_iter()
            .filter(|manga| {
                if seen.contains(&manga.url) {
                    false
                } else {
                    seen.push(manga.url.clone());
                    true
                }
            })
            .collect()
    }

    fn url_pairs(chapter: &SChapter) -> Result<(String, String), SourceError> {
        let manga = chapter
            .memo
            .get("manga")
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Other("missing manga memo".to_owned()))?;
        let number = chapter
            .memo
            .get("number")
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Other("missing number memo".to_owned()))?;
        Ok((manga.to_owned(), number.to_owned()))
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

fn select_value(
    changes: &[FilterChange],
    position: i32,
    options: &[(&str, Option<&str>)],
) -> Option<String> {
    let index = changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    options
        .get(index)
        .and_then(|(_, value)| *value)
        .map(str::to_owned)
}

#[async_trait]
impl Source for MangaAR {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            select_filter("النوع", TYPES),
            select_filter("الحالة", STATUSES),
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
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
        let data: TrendingDto = self.get_json(Self::api("/public/trending")).await?;
        let base = Self::base_url();
        let mangas = data
            .popular
            .iter()
            .chain(data.trending.iter())
            .map(|manga| manga.to_smanga(base.as_ref()))
            .collect();
        Ok(MangasPage {
            mangas: Self::distinct(mangas),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let data: RecentChaptersDto = self
            .get_json(Self::api("/public/recent-chapters?limit=30&mode=diverse"))
            .await?;
        let base = Self::base_url();
        let mangas = data
            .chapters
            .iter()
            .map(|chapter| chapter.to_smanga(base.as_ref()))
            .collect();
        Ok(MangasPage {
            mangas: Self::distinct(mangas),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&Self::api("/public/manga"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &page.to_string());
            pairs.append_pair("page_size", "36");
            if !query.trim().is_empty() {
                pairs.append_pair("q", query.trim());
            }
            if let Some(kind) = select_value(filters, TYPE_POSITION, TYPES) {
                pairs.append_pair("type", &kind);
            }
            if let Some(status) = select_value(filters, STATUS_POSITION, STATUSES) {
                pairs.append_pair("status", &status);
            }
        }
        let dto: MangaListDto = self.get_json(url.to_string()).await?;
        Ok(Self::list_dto(&dto))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let base = Self::base_url();
        let updated_manga = if fetch_details {
            let dto: MangaDetailsDto = self
                .get_json(Self::api(&format!("/public/manga/{}", manga.url)))
                .await?;
            dto.to_smanga(base.as_ref())
        } else {
            manga.clone()
        };
        let updated_chapters = if fetch_chapters {
            let dto: ChapterListDto = self
                .get_json(Self::api(&format!("/public/manga/{}/chapters", manga.url)))
                .await?;
            let mut list: Vec<&ChapterDto> = dto.chapters.iter().collect();
            list.sort_by(|left, right| right.episode_number.total_cmp(&left.episode_number));
            list.into_iter()
                .map(|chapter| chapter.to_schapter(&manga.url))
                .collect()
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: SManga {
                initialized: true,
                ..updated_manga
            },
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/manga/{}", manga.url));
        let mut chapter_urls = Vec::new();
        for chapter in chapters {
            let (manga_id, number) = Self::url_pairs(chapter)?;
            chapter_urls.push(Some(format!(
                "{BASE_URL}/manga/{manga_id}/chapter/{number}"
            )));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let base = Self::base_url();
        if let Some(mangadex) = chapter.memo.get("mangadex").and_then(Value::as_str) {
            let dto: ProxyPagesDto = self
                .get_json(Self::api(&format!(
                    "/public/chapter-by-id/{mangadex}/pages"
                )))
                .await?;
            let urls: Result<Vec<String>, SourceError> = dto
                .pages
                .iter()
                .map(|page| resolve_page(base.as_ref(), &page.url))
                .collect();
            return Ok(to_pages(urls?));
        }
        let (manga_id, number) = Self::url_pairs(chapter)?;
        let dto: LocalPagesDto = self
            .get_json(Self::api(&format!(
                "/chapters/by-manga/{manga_id}/{number}/pages"
            )))
            .await?;
        let urls: Result<Vec<String>, SourceError> = dto
            .pages
            .iter()
            .map(|path| resolve_page(base.as_ref(), path))
            .collect();
        Ok(to_pages(urls?))
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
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

fn select_filter(name: &str, options: &[(&str, Option<&str>)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptions_join_the_sections_with_blank_lines() {
        assert_eq!(
            markdown_description(
                Some("2018".to_owned()),
                Some(" story "),
                Some("Martial Peak")
            ),
            Some("2018\n\nstory\n\n**Alternative Names:**\n- Martial Peak".to_owned())
        );
        assert_eq!(markdown_description(None, None, None), None);
        assert_eq!(
            markdown_description(None, Some("a *b*"), None),
            Some("a \\*b\\*".to_owned())
        );
    }

    #[test]
    fn chapter_names_use_the_episode_number() {
        let chapter = ChapterDto {
            id: 1,
            episode_number: 7.0,
            mangadex_chapter_id: None,
            title: Some("الفصل 7".to_owned()),
            publish_date: None,
            badge_type: Some("translated".to_owned()),
        };
        let parsed = chapter.to_schapter("9");
        assert_eq!(parsed.name, "الفصل 7");
        assert_eq!(parsed.url, "1");
        assert_eq!(parsed.scanlator.as_deref(), Some("مترجم"));
        assert_eq!(parsed.memo.get("manga").and_then(Value::as_str), Some("9"));
        assert_eq!(parsed.memo.get("number").and_then(Value::as_str), Some("7"));
        assert!(parsed.memo.get("mangadex").is_none());
    }

    #[test]
    fn subtitles_append_to_the_name() {
        let chapter = ChapterDto {
            id: 2,
            episode_number: 12.5,
            mangadex_chapter_id: Some("abc".to_owned()),
            title: Some("Extra".to_owned()),
            publish_date: Some("2022-08-03T15:23:45+00:00".to_owned()),
            badge_type: Some("arabic".to_owned()),
        };
        let parsed = chapter.to_schapter("9");
        assert_eq!(parsed.name, "الفصل 12.5 - Extra");
        assert_eq!(parsed.date_upload, 1_659_540_225_000);
        assert_eq!(parsed.scanlator.as_deref(), Some("عربي"));
        assert_eq!(
            parsed.memo.get("mangadex").and_then(Value::as_str),
            Some("abc")
        );
    }
}
