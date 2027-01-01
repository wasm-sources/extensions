#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod filters;
mod prefs;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDateTime, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;

use crate::dto::{ApiResponse, Chapter, Manga, PagesResponse};
use crate::prefs::Settings;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manhastro.net";
const API_URL: &str = "https://api2.manhastro.net";
const SOURCE_ID: i64 = 5_123_733_616_022_476_906;
const HOST_OFFSET_SECONDS: i32 = 7 * 3600;

const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

pub struct Manhastro {
    info: SourceInfo,
    net: Net,
    settings: Settings,
}

impl Manhastro {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Manhastro".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Manhastro ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            settings: Settings::new(),
        }
    }

    fn encode(value: &str) -> String {
        utf8_percent_encode(value, OKHTTP_QUERY_SET).to_string()
    }

    fn url(path: &str, params: &[(&str, String)]) -> String {
        if params.is_empty() {
            return format!("{API_URL}{path}");
        }
        let query = params
            .iter()
            .map(|(key, value)| format!("{}={}", Self::encode(key), Self::encode(value)))
            .collect::<Vec<_>>()
            .join("&");
        format!("{API_URL}{path}?{query}")
    }

    async fn get<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let body = self.net.send(Request::get(url)).await?.success()?.text();
        serde_json::from_str(clean_json(&body))
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn get_mangas(&self, url: &str) -> Result<ApiResponse<Vec<Manga>>, SourceError> {
        self.get(url).await
    }

    fn to_smanga(&self, manga: &Manga) -> SManga {
        SManga {
            url: format!("/manga/{}", manga.manga_id()),
            title: Some(manga.title(self.settings.english_title())),
            description: manga.description(),
            genre: Some(manga.genres()),
            thumbnail_url: manga.thumbnail(),
            status: manga.status_code(),
            ..SManga::default()
        }
    }

    fn to_smangas(&self, response: &ApiResponse<Vec<Manga>>) -> Vec<SManga> {
        response
            .data
            .iter()
            .map(|manga| self.to_smanga(manga))
            .collect()
    }

    async fn fetch_chapters(&self, manga_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let response: ApiResponse<Vec<Chapter>> = self
            .get(&Self::url(&format!("/dados/{manga_id}"), &[]))
            .await?;
        let mut chapters: Vec<SChapter> = response
            .data
            .iter()
            .map(|chapter| SChapter {
                url: format!("/capitulo/{}", chapter.id()),
                name: chapter.name().to_owned(),
                chapter_number: extract_chapter_number(chapter.name()),
                date_upload: parse_timestamp(chapter.date()),
                ..SChapter::default()
            })
            .collect();
        chapters.sort_by(|left, right| right.chapter_number.total_cmp(&left.chapter_number));
        Ok(chapters)
    }
}

fn clean_json(body: &str) -> &str {
    let mut text = body.strip_prefix('\u{feff}').unwrap_or(body);
    for prefix in [")]}'", ",", "_"] {
        text = text.strip_prefix(prefix).unwrap_or(text);
    }
    text.trim()
}

fn extract_chapter_number(name: &str) -> f32 {
    let mut digits = String::new();
    let mut seen = false;
    for character in name.chars() {
        if character.is_ascii_digit() {
            digits.push(character);
            seen = true;
        } else if seen && character == '.' && !digits.contains('.') {
            digits.push(character);
        } else if seen {
            break;
        }
    }
    digits.trim_end_matches('.').parse::<f32>().unwrap_or(-1.0)
}

fn parse_timestamp(raw: &str) -> i64 {
    let Ok(naive) = NaiveDateTime::parse_from_str(raw.trim(), "%Y-%m-%d %H:%M:%S") else {
        return 0;
    };
    let Some(zone) = FixedOffset::east_opt(HOST_OFFSET_SECONDS) else {
        return 0;
    };
    zone.from_local_datetime(&naive)
        .earliest()
        .map_or(0, |value| value.timestamp_millis())
}

fn last_segment(url: &str) -> &str {
    url.rsplit('/').next().unwrap_or_default()
}

#[async_trait]
impl Source for Manhastro {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filters())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.settings.preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.settings.set(position, &value);
        Ok(self.settings.preferences())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let response = self.get_mangas(&Self::url("/rank/diario", &[])).await?;
        Ok(MangasPage {
            mangas: self.to_smangas(&response),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let response = self.get_mangas(&Self::url("/lancamentos", &[])).await?;
        let mut seen = Vec::new();
        let mut mangas = Vec::new();
        for manga in &response.data {
            if seen.contains(&manga.manga_id()) {
                continue;
            }
            seen.push(manga.manga_id());
            mangas.push(self.to_smanga(manga));
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut params: Vec<(&str, String)> = vec![("page", page.to_string())];
        if !query.trim().is_empty() {
            params.push(("nome", query.to_owned()));
        }
        let sort_index = changes
            .iter()
            .find(|change| usize::try_from(change.position).ok() == Some(filters::SORT_POSITION))
            .and_then(|change| change.select_state)
            .and_then(|index| usize::try_from(index).ok())
            .unwrap_or(0);
        let (sort, order) = filters::sort_value(sort_index);
        params.push(("sort", sort.to_owned()));
        params.push(("order", order.to_owned()));
        let types = filters::type_values(changes);
        if !types.is_empty() {
            params.push(("categoria", types.join(",")));
        }
        let genres = filters::genre_values(changes);
        if !genres.is_empty() {
            params.push(("genero", genres.join(",")));
        }
        let response = self.get_mangas(&Self::url("/dados", &params)).await?;
        let has_next_page = response.has_more();
        Ok(MangasPage {
            mangas: self.to_smangas(&response),
            has_next_page,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_id = last_segment(&manga.url).to_owned();
        let details = if fetch_details {
            let params = [("manga_id", manga_id.clone())];
            let response = self.get_mangas(&Self::url("/dados", &params)).await?;
            let found = response
                .data
                .first()
                .ok_or_else(|| SourceError::Other("Manga not found".to_owned()))?;
            self.to_smanga(found)
        } else {
            manga
        };
        let updated_chapters = if fetch_chapters {
            self.fetch_chapters(&manga_id).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: SManga {
                initialized: true,
                ..details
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/manga/{}", last_segment(&manga.url)));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                Some(format!(
                    "{BASE_URL}/capitulo/{}",
                    last_segment(&chapter.url)
                ))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_id = last_segment(&chapter.url);
        let response: PagesResponse = self
            .get(&Self::url(&format!("/paginas/{chapter_id}"), &[]))
            .await?;
        let Some(data) = response.data.chapter else {
            return Ok(Vec::new());
        };
        Ok(data
            .data
            .iter()
            .enumerate()
            .map(|(index, filename)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{}/{}/{}", data.base_url, data.hash, filename)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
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
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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

    #[test]
    fn clean_json_strips_the_known_prefixes() {
        assert_eq!(clean_json("\u{feff})]}',_  {\"a\":1}  "), "{\"a\":1}");
        assert_eq!(clean_json("{\"a\":1}"), "{\"a\":1}");
        assert_eq!(clean_json(")]}'\n{\"a\":1}"), "{\"a\":1}");
    }

    #[test]
    fn chapter_numbers_come_from_the_first_number_in_the_name() {
        assert!((extract_chapter_number("Capitulo 103") - 103.0).abs() < f32::EPSILON);
        assert!((extract_chapter_number("Cap. 12.5 - fim") - 12.5).abs() < f32::EPSILON);
        assert!((extract_chapter_number("Sem numero") + 1.0).abs() < f32::EPSILON);
        assert!((extract_chapter_number("v2 capitulo 7") - 2.0).abs() < f32::EPSILON);
    }

    #[test]
    fn timestamps_use_the_host_offset() {
        assert_eq!(parse_timestamp("2026-12-05 15:46:57"), 1_796_460_417_000);
        assert_eq!(parse_timestamp("2026-1-2 3:04:05"), 1_767_297_845_000);
        assert_eq!(parse_timestamp("nope"), 0);
    }

    #[test]
    fn the_last_url_segment_is_the_id() {
        assert_eq!(last_segment("/manga/10684"), "10684");
        assert_eq!(last_segment("813008"), "813008");
        assert_eq!(last_segment("/capitulo/1/"), "");
    }

    #[test]
    fn search_urls_keep_the_parameter_order() {
        assert_eq!(
            Manhastro::url(
                "/dados",
                &[
                    ("page", "1".to_owned()),
                    ("nome", "love".to_owned()),
                    ("sort", "views".to_owned()),
                    ("order", "desc".to_owned())
                ]
            ),
            "https://api2.manhastro.net/dados?page=1&nome=love&sort=views&order=desc"
        );
        assert_eq!(
            Manhastro::url("/rank/diario", &[]),
            "https://api2.manhastro.net/rank/diario"
        );
    }
}
