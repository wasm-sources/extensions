#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod filters;
mod flight;
mod parse;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use scraper::Html;
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{LatestEntryDto, SeriesListDto, to_absolute_url};
use crate::filters::{
    MIN_CHAPTERS, MIN_CHAPTERS_POSITION, SORT_POSITION, SORTS, TYPE_POSITION, TYPES, filters,
    premium_only, selected, selected_status,
};
use crate::parse::{chapter_with_images, parse_chapters, parse_manga_details};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://rimu-scans.com";
const SOURCE_ID: i64 = 203_984_087_587_807_085;
const SHOW_PREMIUM_KEY: &str = "show_premium_chapters";
const SHOW_PREMIUM_DEFAULT: bool = false;

const QUERY_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'<')
    .add(b'>')
    .add(b'@')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

pub struct Rimuscans {
    info: SourceInfo,
    net: Net,
    show_premium: Mutex<bool>,
}

impl Rimuscans {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Rimu Scans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Rimu Scans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            show_premium: Mutex::new(SHOW_PREMIUM_DEFAULT),
        }
    }

    fn is_premium_shown(&self) -> bool {
        self.show_premium.lock().is_ok_and(|guard| *guard)
    }

    fn preference_list(&self) -> Vec<Preference> {
        vec![Preference::CheckBoxPreference {
            key: Some(SHOW_PREMIUM_KEY.to_owned()),
            title: Some("Afficher les chapitres premium".to_owned()),
            summary: Some(
                "Afficher les chapitres payants (identifiés par 🔒) dans la liste.".to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(self.is_premium_shown()),
            default: SHOW_PREMIUM_DEFAULT,
        }]
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))?;
        Ok((doc, base))
    }

    async fn read<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn series_parse(&self, url: &str) -> Result<MangasPage, SourceError> {
        let dto: SeriesListDto = self.read(url).await?;
        Ok(MangasPage {
            mangas: dto
                .series
                .iter()
                .map(|entry| entry.to_smanga(BASE_URL))
                .collect(),
            has_next_page: dto.has_more,
        })
    }
}

fn series_url(pairs: &[(&str, String)]) -> Result<String, SourceError> {
    let mut url = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    url.set_path("/api/series");
    let query = pairs
        .iter()
        .map(|(key, value)| format!("{key}={}", utf8_percent_encode(value, QUERY_ENCODE_SET)))
        .collect::<Vec<_>>()
        .join("&");
    url.set_query(Some(&query));
    Ok(url.to_string())
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}{}", manga.url)
}

fn chapter_url(chapter: &SChapter) -> String {
    format!("{BASE_URL}{}", chapter.url)
}

#[async_trait]
impl Source for Rimuscans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preference_list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(enabled) = value
            && let Ok(mut guard) = self.show_premium.lock()
        {
            *guard = enabled;
        }
        Ok(self.preference_list())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.series_parse(&series_url(&[
            ("sort", "popular".to_owned()),
            ("page", page.to_string()),
        ])?)
        .await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, _base) = self.get_doc(&format!("{BASE_URL}/")).await?;
        let flight = flight::Flight::from_document(&doc);
        let Some(rows) = flight.find_array_of(&["slug", "title", "cover", "chapters"]) else {
            return Err(SourceError::Other(
                "Dernières sorties introuvables".to_owned(),
            ));
        };
        let mut entries: Vec<LatestEntryDto> =
            serde_json::from_value(serde_json::Value::Array(rows.clone()))
                .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.last_release()));
        Ok(MangasPage {
            mangas: entries
                .iter()
                .map(|entry| entry.to_smanga(BASE_URL))
                .collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut pairs: Vec<(&str, String)> = Vec::new();
        let has_query = !query.trim().is_empty();
        if has_query {
            pairs.push(("search", query.to_owned()));
        } else {
            let sort = selected(changes, SORT_POSITION, &SORTS);
            if !sort.is_empty() && sort != "updated" {
                pairs.push(("sort", sort));
            }
            let manga_type = selected(changes, TYPE_POSITION, &TYPES);
            if !manga_type.is_empty() {
                pairs.push(("types", manga_type));
            }
            let status = selected_status(changes);
            if !status.is_empty() {
                pairs.push(("status", status));
            }
            let min_chapters = selected(changes, MIN_CHAPTERS_POSITION, &MIN_CHAPTERS);
            if !min_chapters.is_empty() {
                pairs.push(("min_chapters", min_chapters));
            }

            if premium_only(changes) {
                pairs.push(("premium", "1".to_owned()));
            }
        }
        pairs.push(("page", page.to_string()));
        self.series_parse(&series_url(&pairs)?).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&manga_url(&manga)).await?;
        let details = parse_manga_details(&doc, BASE_URL)?;
        let slug = base
            .path_segments()
            .and_then(|mut segments| segments.next_back())
            .unwrap_or_default()
            .to_owned();
        let chapters = parse_chapters(&doc, &slug, self.is_premium_shown());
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
        let manga_url = manga.map(manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&chapter_url(chapter)).await?;
        let Some(number) = base
            .path_segments()
            .and_then(|mut segments| segments.next_back())
            .and_then(|segment| segment.parse::<f64>().ok())
        else {
            return Err(SourceError::Other(
                "Numéro de chapitre absent de la requête".to_owned(),
            ));
        };
        let images = chapter_with_images(&doc, number).map_err(|_error| {
            if chapter.name.starts_with('🔒') {
                SourceError::Other("Ce chapitre est premium. Lisez-le sur le site.".to_owned())
            } else {
                SourceError::Other("Aucune image trouvée pour ce chapitre".to_owned())
            }
        })?;
        let mut images = images;
        images.sort_by_key(|image| image.order);
        Ok(images
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(to_absolute_url(BASE_URL, &image.url)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
    fn series_urls_keep_the_kotlin_parameter_order() {
        let url = series_url(&[
            ("sort", "new".to_owned()),
            ("types", "webtoon".to_owned()),
            ("page", "2".to_owned()),
        ])
        .unwrap();
        assert_eq!(
            url,
            "https://rimu-scans.com/api/series?sort=new&types=webtoon&page=2"
        );
        let searched =
            series_url(&[("search", "a b".to_owned()), ("page", "1".to_owned())]).unwrap();
        assert_eq!(
            searched,
            "https://rimu-scans.com/api/series?search=a%20b&page=1"
        );
    }

    #[tokio::test]
    async fn the_premium_preference_toggles_the_chapter_list_setting() {
        let source = Rimuscans::new("fr", Net::Tape("unused".into()), Arc::new(|| 0));
        assert!(!source.is_premium_shown());
        let preferences = source.preferences().await.unwrap();
        assert!(matches!(
            preferences.first(),
            Some(Preference::CheckBoxPreference { key: Some(key), current_value: Some(false), default: false, .. })
                if key == SHOW_PREMIUM_KEY
        ));
        let preferences = source
            .set_preference(0, PrefValue::Bool(true))
            .await
            .unwrap();
        assert!(source.is_premium_shown());
        assert!(matches!(
            preferences.first(),
            Some(Preference::CheckBoxPreference {
                current_value: Some(true),
                ..
            })
        ));
    }
}
