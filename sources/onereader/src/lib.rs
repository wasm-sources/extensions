mod dto;
mod filters;
mod parse;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;

use crate::dto::{Catalog, Chapter, Manifest, Updates, WorkDetails};
use crate::filters::{FORMATS, SORTS, STATUSES};
use crate::parse::{to_schapter, to_smanga};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://onereader.net";
const SOURCE_ID: i64 = 5_026_351_287_650_198_434;
const PAGE_SIZE: i32 = 24;
const UPDATES_PAGE_SIZE: i32 = 20;
const PAGE_HOST: &str = "onereader.invalid";
const PREF_SHOW_LOCKED: &str = "show_locked_chapters";

pub struct Onereader {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    show_locked: Mutex<bool>,
}

impl Onereader {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "OneReader".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("OneReader ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            show_locked: Mutex::new(false),
        }
    }

    fn api_url() -> String {
        format!("{BASE_URL}/api/reader")
    }

    fn shows_locked(&self) -> bool {
        self.show_locked.lock().is_ok_and(|locked| *locked)
    }

    fn preferences_list(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(PREF_SHOW_LOCKED.to_owned()),
            title: Some("Mostrar capítulos bloqueados".to_owned()),
            summary: Some(
                "Lista os capítulos de acesso antecipado ou premium, marcados como bloqueados, que não abrem sem acesso no site"
                    .to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(self.shows_locked()),
            default: false,
        }]
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid response: {error}")))
    }

    fn catalog_url(page: i32, extra: &[(&str, String)]) -> String {
        let mut params = vec![("page", page.to_string()), ("limit", PAGE_SIZE.to_string())];
        params.extend(extra.iter().cloned());
        format!(
            "{}/catalog/page?{}",
            Self::api_url(),
            encode_params(&params)
        )
    }

    fn search_url(page: i32, query: &str, changes: &[FilterChange]) -> String {
        let mut extra: Vec<(&str, String)> = vec![("sort", filters::selected(changes, 0, &SORTS))];
        if !query.trim().is_empty() {
            extra.push(("q", query.trim().to_owned()));
        }
        let format = filters::selected(changes, 1, &FORMATS);
        if format != "ALL" {
            extra.push(("format", format));
        }
        let status = filters::selected(changes, 2, &STATUSES);
        if status != "ALL" {
            extra.push(("status", status));
        }
        Self::catalog_url(page, &extra)
    }

    fn updates_url(page: i32) -> String {
        let params = [
            ("page", page.to_string()),
            ("limit", UPDATES_PAGE_SIZE.to_string()),
            ("filter", "all".to_owned()),
        ];
        format!(
            "{}/home/updates?{}",
            Self::api_url(),
            encode_params(&params)
        )
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/obra?id={}", encode_component(&manga.url))
    }

    fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
        let id = memo_text(chapter, "id")
            .ok_or_else(|| SourceError::Other("missing chapter id in memo".to_owned()))?;
        let number = memo_text(chapter, "number")
            .ok_or_else(|| SourceError::Other("missing chapter number in memo".to_owned()))?;
        Ok(format!(
            "{BASE_URL}/leitor?id={}&cap={}",
            encode_component(&id),
            encode_component(&number)
        ))
    }

    async fn details(&self, manga: &SManga) -> Result<WorkDetails, SourceError> {
        self.get_json(format!(
            "{}/works/{}",
            Self::api_url(),
            encode_path_segment(&manga.url)
        ))
        .await
    }

    async fn manifest(&self, manga_key: &str, number: &str) -> Result<Manifest, SourceError> {
        self.get_json(format!(
            "{}/works/{}/chapters/{}",
            Self::api_url(),
            encode_path_segment(manga_key),
            encode_path_segment(number)
        ))
        .await
    }
}

fn memo_text(chapter: &SChapter, key: &str) -> Option<String> {
    match chapter.memo.get(key)? {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Number(number) => Some(number.to_string()),
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Array(_)
        | serde_json::Value::Object(_) => None,
    }
}

fn memo_bool(chapter: &SChapter, key: &str) -> Option<bool> {
    chapter.memo.get(key)?.as_bool()
}

fn encode_params(params: &[(&str, String)]) -> String {
    params
        .iter()
        .map(|(key, value)| format!("{}={}", encode_component(key), encode_component(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn encode_component(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

fn encode_path_segment(value: &str) -> String {
    const KEEP: &[u8] = b"-._~!$&'()*+,;=:@";
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || KEEP.contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _formatted = std::fmt::Write::write_fmt(&mut out, format_args!("%{byte:02X}"));
        }
    }
    out
}

#[async_trait]
impl Source for Onereader {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filters())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences_list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(enabled) = value
            && let Ok(mut guard) = self.show_locked.lock()
        {
            *guard = enabled;
        }
        Ok(self.preferences_list())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let catalog: Catalog = self
            .get_json(Self::catalog_url(page, &[("sort", "VIEWS".to_owned())]))
            .await?;
        Ok(MangasPage {
            mangas: catalog.works.iter().map(to_smanga).collect(),
            has_next_page: catalog.pagination.has_next_page(),
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let updates: Updates = self.get_json(Self::updates_url(page)).await?;
        Ok(MangasPage {
            mangas: updates.items.iter().map(to_smanga).collect(),
            has_next_page: updates.pagination.has_next_page(),
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let catalog: Catalog = self
            .get_json(Self::search_url(page, query, changes))
            .await?;
        Ok(MangasPage {
            mangas: catalog.works.iter().map(to_smanga).collect(),
            has_next_page: catalog.pagination.has_next_page(),
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = self.details(&manga).await?;
        let show_locked = self.shows_locked();
        let chapters: Vec<SChapter> = details
            .chapters
            .iter()
            .filter(|chapter: &&Chapter| show_locked || !chapter.access_locked)
            .map(|chapter| to_schapter(chapter, &manga.url))
            .collect();
        let mut manga = to_smanga(&details.work);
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
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Self::chapter_url(chapter).map(Some))
                .collect::<Result<Vec<_>, _>>()?,
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if memo_bool(chapter, "locked") == Some(true) {
            return Ok(Vec::new());
        }
        let manga_key = memo_text(chapter, "id")
            .ok_or_else(|| SourceError::Other("Refresh the chapter list".to_owned()))?;
        let number = memo_text(chapter, "number")
            .ok_or_else(|| SourceError::Other("missing chapter number in memo".to_owned()))?;
        let manifest = self.manifest(&manga_key, &number).await?;
        Ok(manifest
            .chapter
            .pages
            .iter()
            .enumerate()
            .map(|(index, _)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!(
                    "https://{PAGE_HOST}/{}/{}/{}",
                    encode_path_segment(&manga_key),
                    encode_path_segment(&number),
                    index + 1
                )),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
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

    #[test]
    fn builds_the_recorded_urls() {
        assert_eq!(
            Onereader::catalog_url(1, &[("sort", "VIEWS".to_owned())]),
            "https://onereader.net/api/reader/catalog/page?page=1&limit=24&sort=VIEWS"
        );
        assert_eq!(
            Onereader::updates_url(1),
            "https://onereader.net/api/reader/home/updates?page=1&limit=20&filter=all"
        );
    }

    #[test]
    fn builds_search_urls_with_all_the_chosen_options() {
        let changes = [
            FilterChange {
                position: 1,
                select_state: Some(1),
                ..FilterChange::default()
            },
            FilterChange {
                position: 2,
                select_state: Some(2),
                ..FilterChange::default()
            },
        ];
        assert_eq!(
            Onereader::search_url(1, " love ", &changes),
            "https://onereader.net/api/reader/catalog/page?page=1&limit=24&sort=VIEWS&q=love&format=WEBTOON&status=COMPLETO"
        );
    }

    #[test]
    fn encodes_the_manga_key_as_a_single_path_segment() {
        let manga = SManga {
            url: "/zzzz-missing".to_owned(),
            ..SManga::default()
        };
        assert_eq!(
            format!(
                "{}/works/{}",
                Onereader::api_url(),
                encode_path_segment(&manga.url)
            ),
            "https://onereader.net/api/reader/works/%2Fzzzz-missing"
        );
    }
}
