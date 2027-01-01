mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    ExtraInfo, Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    SChapter, SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::metadata::{chapter_number_string, comic_type_language};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::Sender;

use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://jabrascan.net";
const IMAGE_URL: &str = "https://img.jabrascan.net";
const BOOKS_HOST: &str = "https://books.jabrascan.net";
const SOURCE_ID: i64 = 7_834_765_587_341_972_487;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const ON_HIATUS: i32 = 6;
const DATE_FORMAT: &str = "%d-%m-%Y";

pub struct JabraScan {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

#[derive(Deserialize)]
struct Work {
    obra_id: String,
    #[serde(default)]
    visible: Option<String>,
    nombreobra: String,
    #[serde(default)]
    sinopsis: Option<Value>,
    #[serde(default)]
    tipoobra: Option<String>,
    #[serde(default)]
    estado: Option<String>,
    #[serde(default)]
    autor: Option<String>,
    #[serde(default)]
    categoria: Option<Vec<String>>,
    #[serde(default, rename = "nombresAlternativos")]
    alt_names: Vec<String>,
    #[serde(default)]
    imagen: Vec<String>,
    #[serde(default, rename = "UltimoCapFecha")]
    last_chapter_date: Option<String>,
}

#[derive(Deserialize)]
struct ChapterEntry {
    #[serde(rename = "Fecha")]
    date: String,
    #[serde(rename = "NombreArchivo")]
    file: String,
    #[serde(rename = "numCapitulo")]
    number: String,
    #[serde(rename = "nombreCapitulo")]
    name: String,
}

impl Work {
    fn is_visible(&self) -> bool {
        self.visible.as_deref() == Some("si")
    }

    fn matches(&self, query: &str) -> bool {
        self.alt_names
            .iter()
            .chain(std::iter::once(&self.nombreobra))
            .chain(self.autor.iter())
            .any(|text| text.to_lowercase().contains(&query.to_lowercase()))
    }

    fn synopsis_text(&self) -> Option<String> {
        let raw = match &self.sinopsis {
            Some(Value::Array(items)) => items.last().and_then(Value::as_str),
            Some(Value::String(text)) => Some(text.as_str()),
            _ => None,
        }?;
        let text = raw
            .strip_prefix("<![CDATA[")
            .unwrap_or(raw)
            .split("]]>")
            .next()
            .unwrap_or_default();
        let lines: Vec<&str> = text.lines().map(str::trim).collect();
        Some(lines.join("\n").trim().to_owned())
    }

    fn status(&self) -> i32 {
        match self.estado.as_deref().map(str::to_lowercase).as_deref() {
            Some("activo") => ONGOING,
            Some("finalizado") => COMPLETED,
            Some("pausado") => ON_HIATUS,
            _ => 0,
        }
    }

    fn to_smanga(&self) -> SManga {
        let genre = self
            .categoria
            .iter()
            .flatten()
            .flat_map(|entry| entry.split(','))
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        let mut builder = MarkdownDescription::default();
        builder.description(self.synopsis_text().as_deref());
        let extra_info = self
            .tipoobra
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map_or_default(|value| {
                vec![ExtraInfo {
                    label: "Tipo".to_owned(),
                    value: value.to_owned(),
                }]
            });
        SManga {
            url: self.obra_id.clone(),
            title: Some(self.nombreobra.clone()),
            alt_titles: self.alt_names.clone(),
            thumbnail_url: self.imagen.first().map(|image| {
                let stem = image
                    .rsplit_once('.')
                    .map_or(image.as_str(), |(stem, _)| stem);
                format!("{IMAGE_URL}/{stem}-900w.webp")
            }),
            author: self.autor.clone(),
            genre: Some(genre).filter(|genre| !genre.is_empty()),
            original_language: self
                .tipoobra
                .as_deref()
                .and_then(comic_type_language)
                .map(str::to_owned),
            extra_info,
            description: builder.build(),
            status: self.status(),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

impl ChapterEntry {
    fn is_pdf(&self) -> bool {
        self.file.to_lowercase().ends_with(".pdf")
    }

    fn upload_date(&self) -> i64 {
        NaiveDate::parse_from_str(self.date.trim(), DATE_FORMAT).map_or(0, |date| {
            date.and_hms_opt(0, 0, 0)
                .and_then(|naive| Local.from_local_datetime(&naive).earliest())
                .map_or(0, |datetime| datetime.timestamp_millis())
        })
    }

    fn to_schapter(&self, work_id: &str) -> SChapter {
        SChapter {
            url: format!("{work_id}/{}/{}", self.number, self.file),
            name: format!("{}: {}", self.number, self.name),
            chapter_number: self.number.parse::<f32>().unwrap_or(-1.0),
            number: self
                .number
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .map(chapter_number_string),
            date_upload: self.upload_date(),
            ..SChapter::default()
        }
    }
}

fn chapter_order(left: &ChapterEntry, right: &ChapterEntry) -> std::cmp::Ordering {
    right.upload_date().cmp(&left.upload_date()).then_with(|| {
        right
            .number
            .parse::<f32>()
            .unwrap_or(0.0)
            .total_cmp(&left.number.parse::<f32>().unwrap_or(0.0))
    })
}

impl JabraScan {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "JabraScan".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("JabraScan ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/#{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        let mut parts = chapter.url.splitn(3, '/');
        let work_id = parts.next().unwrap_or_default();
        let number = parts.next().unwrap_or_default();
        format!("{BASE_URL}/#{work_id}/Chapter{number}")
    }

    async fn get_json<T: for<'de> Deserialize<'de>>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn works(&self) -> Result<Vec<Work>, SourceError> {
        let mut works: Vec<Work> = self
            .get_json(&format!("{BASE_URL}/obras/carrousel"))
            .await?;
        works.retain(Work::is_visible);
        works.sort_by(|left, right| right.last_chapter_date.cmp(&left.last_chapter_date));
        Ok(works)
    }

    async fn chapters(&self, work_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let files: HashMap<String, String> =
            self.get_json(&format!("{BASE_URL}/capitulos.json")).await?;
        let Some(path) = files.get(work_id) else {
            return Ok(Vec::new());
        };
        let listing: HashMap<String, Vec<ChapterEntry>> =
            self.get_json(&format!("{BASE_URL}/{path}")).await?;
        let now = (self.now)();
        let mut entries: Vec<ChapterEntry> = listing
            .into_values()
            .flatten()
            .filter(|entry| entry.is_pdf() && entry.upload_date() <= now)
            .collect();
        entries.sort_by(chapter_order);
        Ok(entries
            .iter()
            .map(|entry| entry.to_schapter(work_id))
            .collect())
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
impl Source for JabraScan {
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
        Ok(MangasPage {
            mangas: self.works().await?.iter().map(Work::to_smanga).collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let trimmed = query.trim();
        Ok(MangasPage {
            mangas: self
                .works()
                .await?
                .iter()
                .filter(|work| work.matches(trimmed))
                .map(Work::to_smanga)
                .collect(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut details = if fetch_details {
            self.works()
                .await?
                .iter()
                .find(|work| work.obra_id == manga.url)
                .map(Work::to_smanga)
                .ok_or_else(|| SourceError::Other("No work matches the manga url".to_owned()))?
        } else {
            manga.clone()
        };
        details.initialized = true;
        let chapter_list = if fetch_chapters {
            self.chapters(&manga.url).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let mut parts = chapter.url.splitn(3, '/');
        let work_id = parts.next().unwrap_or_default();
        let number = parts.next().unwrap_or_default();
        let file = parts.next().unwrap_or_default();
        let folder = if number.parse::<f64>().unwrap_or(0.0) > 999.0 {
            let keep = number.len().saturating_sub(3);
            format!("{work_id}{}", &number[..keep])
        } else {
            work_id.to_owned()
        };
        let file_url = format!("{BOOKS_HOST}/{folder}/{file}");
        self.net.send(Request::get(file_url)).await?.success()?;
        Err(SourceError::Other(
            "PDF rendering is not available on this platform".to_owned(),
        ))
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        _page: &Page,
        _progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        Err(SourceError::Other(
            "PDF rendering is not available on this platform".to_owned(),
        ))
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work(last: Option<&str>) -> Work {
        Work {
            obra_id: "id".to_owned(),
            visible: Some("si".to_owned()),
            nombreobra: "Nombre".to_owned(),
            sinopsis: None,
            tipoobra: None,
            estado: Some("Activo".to_owned()),
            autor: Some("Autor".to_owned()),
            categoria: None,
            alt_names: vec!["Alias".to_owned()],
            imagen: Vec::new(),
            last_chapter_date: last.map(str::to_owned),
        }
    }

    #[test]
    fn chapter_names_pair_number_and_title() {
        let entry = ChapterEntry {
            date: "04-09-2024".to_owned(),
            file: "Work-0001_JabraScan.pdf".to_owned(),
            number: "1".to_owned(),
            name: "El Comienzo".to_owned(),
        };
        let chapter = entry.to_schapter("CultivationOnline");
        assert_eq!(chapter.url, "CultivationOnline/1/Work-0001_JabraScan.pdf");
        assert_eq!(chapter.name, "1: El Comienzo");
        assert_eq!(chapter.chapter_number, 1.0);
    }

    #[test]
    fn chapter_urls_follow_the_site_fragment() {
        let chapter = SChapter {
            url: "CultivationOnline/2752/file.pdf".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            JabraScan::chapter_url(&chapter),
            "https://jabrascan.net/#CultivationOnline/Chapter2752"
        );
    }

    #[test]
    fn search_matches_titles_authors_and_alt_names() {
        let work = work(None);
        assert!(work.matches("nombre"));
        assert!(work.matches("AUTOR"));
        assert!(work.matches("alias"));
        assert!(!work.matches("otro"));
    }

    #[test]
    fn statuses_map_to_the_site_labels() {
        assert_eq!(work(None).status(), ONGOING);
    }
}
