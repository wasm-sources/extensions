mod date;
mod dto;
mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{Catalogue, ComicListDto, ReaderComicDto, SeriesListDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub(crate) const BASE_URL: &str = "https://d9comics.com";
const SITE_HOST: &str = "d9comics.com";
const SOURCE_NAME: &str = "D9 Comics";

const LANGS: &[(&str, i64); 3] = &[
    ("en", 8_402_307_151_004_919_938),
    ("es", 4_322_773_046_399_946_259),
    ("pt-BR", 4_395_279_892_960_513_096),
];

static READER_DATA: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"window\.DB=\{Comic:(.+)\};").ok());

pub struct D9Comics {
    info: SourceInfo,
    lang: String,
    net: Net,
}

impl D9Comics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = LANGS
            .iter()
            .find(|(code, _)| *code == lang)
            .map_or(LANGS[0].1, |(_, id)| *id);
        Self {
            info: SourceInfo {
                id,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            lang: lang.to_owned(),
            net,
        }
    }

    fn site_lang(&self) -> &str {
        self.lang.split('-').next().unwrap_or(&self.lang)
    }

    async fn get_doc(&self, url: &str) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn fetch_catalogue(&self) -> Result<Catalogue, SourceError> {
        let site_lang = self.site_lang();
        let series = self
            .get_json::<SeriesListDto>(&format!("{BASE_URL}/api/series"))
            .await?;
        let comics = self
            .get_json::<ComicListDto>(&format!("{BASE_URL}/api/comics"))
            .await?;
        let comics = comics
            .comics
            .into_iter()
            .filter(|comic| comic.lang == site_lang && !comic.hidden)
            .collect();
        Ok(Catalogue {
            series: series.series,
            comics,
        })
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid json: {error}")))
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url
            .host_str()
            .map(|host| host.strip_prefix("www.").unwrap_or(host))
            != Some(SITE_HOST)
        {
            return Ok(None);
        }
        let catalogue = self.fetch_catalogue().await?;
        let site_lang = self.site_lang();
        let segments: Vec<String> = url.path_segments().map_or_else(Vec::new, |segments| {
            segments
                .filter(|segment| !segment.is_empty())
                .skip_while(|segment| *segment == "private")
                .map(str::to_owned)
                .collect()
        });
        let series_id = match segments.first().map(String::as_str) {
            Some("series") => segments
                .get(1)
                .map(|id| id.strip_suffix(".html").unwrap_or(id).to_owned())
                .filter(|_| query_lang(url).as_deref().unwrap_or(site_lang) == site_lang),
            Some(first) if first == format!("comics-online-{site_lang}") => {
                let Some(slug) = segments.get(1) else {
                    return Ok(None);
                };
                let Some(comic) = catalogue
                    .comics
                    .iter()
                    .find(|comic| comic_segment(&comic.url) == slug)
                else {
                    return Ok(None);
                };
                let Some(id) = comic
                    .series_id
                    .as_deref()
                    .filter(|id| catalogue.series.iter().any(|series| series.id == *id))
                else {
                    let mut manga = comic.to_smanga(BASE_URL);
                    manga.initialized = true;
                    return Ok(Some(manga));
                };
                Some(id.to_owned())
            }
            _ => None,
        };
        let Some(series_id) = series_id else {
            return Ok(None);
        };
        if !catalogue
            .comics
            .iter()
            .any(|comic| comic.series_id.as_deref() == Some(series_id.as_str()))
        {
            return Ok(None);
        }
        Ok(catalogue
            .series
            .iter()
            .find(|series| series.id == series_id)
            .and_then(|series| series.to_smanga(BASE_URL, site_lang).ok())
            .map(|mut manga| {
                manga.initialized = true;
                manga
            }))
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

fn query_lang(url: &Url) -> Option<String> {
    url.query_pairs()
        .find(|(key, _)| key == "lang")
        .map(|(_, value)| value.into_owned())
}

fn comic_segment(url: &str) -> &str {
    url.rsplit('/').next().unwrap_or_default()
}

fn null() -> SourceError {
    SourceError::Other("java.lang.NullPointerException: null".to_owned())
}

fn no_such_element() -> SourceError {
    SourceError::Other(
        "java.util.NoSuchElementException: Collection contains no element matching the predicate."
            .to_owned(),
    )
}

#[async_trait]
impl Source for D9Comics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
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
        let catalogue = self.fetch_catalogue().await?;
        Ok(MangasPage {
            mangas: catalogue
                .entries(self.site_lang())?
                .into_iter()
                .map(|(manga, _)| manga)
                .collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let catalogue = self.fetch_catalogue().await?;
        let mut entries = catalogue.entries(self.site_lang())?;
        entries.sort_by(|left, right| right.1.cmp(&left.1));
        Ok(MangasPage {
            mangas: entries.into_iter().map(|(manga, _)| manga).collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = self.get_manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let needle = query.trim().to_lowercase();
        let catalogue = self.fetch_catalogue().await?;
        let mangas = catalogue
            .entries(self.site_lang())?
            .into_iter()
            .map(|(manga, _)| manga)
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .is_some_and(|title| title.to_lowercase().contains(&needle))
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let catalogue = self.fetch_catalogue().await?;
        if !manga.url.starts_with("/series/") {
            let comic = catalogue
                .comics
                .iter()
                .find(|comic| comic.url == manga.url)
                .ok_or_else(no_such_element)?;
            let mut details = comic.to_smanga(BASE_URL);
            details.initialized = true;
            return Ok(MangaUpdate {
                manga: details,
                chapters: vec![comic.to_schapter()],
                related: None,
            });
        }
        let id = manga
            .url
            .split_once("/series/")
            .map_or("", |(_, rest)| rest)
            .split_once(".html")
            .map_or("", |(before, _)| before);
        let series = catalogue
            .series
            .iter()
            .find(|series| series.id == id)
            .ok_or_else(no_such_element)?;
        let mut issues: Vec<&crate::dto::ComicDto> = catalogue
            .comics
            .iter()
            .filter(|comic| comic.series_id.as_deref() == Some(id))
            .collect();
        issues.sort_by_key(|comic| std::cmp::Reverse(comic.issue_number));
        let mut details = series.to_smanga(BASE_URL, self.site_lang())?;
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: issues
                .into_iter()
                .map(crate::dto::ComicDto::to_schapter)
                .collect(),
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
        if chapter.url.starts_with("/private/") {
            return Ok(Vec::new());
        }
        let doc = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let script = reader_script(&doc)?.ok_or_else(null)?;
        let captures = READER_DATA
            .as_ref()
            .and_then(|regex| regex.captures(&script))
            .ok_or_else(null)?;
        let json = captures.get(1).ok_or_else(null)?.as_str();
        let reader: ReaderComicDto = serde_json::from_str(json)
            .map_err(|error| SourceError::Other(format!("invalid reader json: {error}")))?;
        reader
            .pages
            .iter()
            .enumerate()
            .map(|(index, path)| {
                let image_url = dto::resolve(BASE_URL, path).ok_or_else(null)?;
                Ok(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                })
            })
            .collect()
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(null)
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

fn reader_script(doc: &Html) -> Result<Option<String>, SourceError> {
    let selector: Selector = Selector::parse("script")
        .map_err(|error| SourceError::Other(format!("invalid selector script: {error}")))?;
    for script in doc.select(&selector) {
        let data: String = script.text().collect();
        if data.to_lowercase().contains("window.db=") {
            return Ok(Some(data));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comic_paths_use_their_last_segment() {
        assert_eq!(
            comic_segment("/private/comics-online-es/humoradas-vol-1-la-familia"),
            "humoradas-vol-1-la-familia"
        );
        assert_eq!(
            comic_segment("/comics-online-en/black-sheep-issue-1"),
            "black-sheep-issue-1"
        );
    }

    #[test]
    fn reader_scripts_are_found_by_their_data() {
        let doc = Html::parse_document(
            "<script>var x = 1;</script>
             <script>window.DB={Comic:{\"pages\":[\"/a.jpg\"]}};</script>",
        );
        let script = reader_script(&doc).unwrap().unwrap();
        let captures = READER_DATA.as_ref().unwrap().captures(&script).unwrap();
        let json = captures.get(1).unwrap().as_str();
        assert_eq!(json, "{\"pages\":[\"/a.jpg\"]}");
    }

    #[test]
    fn missing_reader_scripts_are_none() {
        let doc = Html::parse_document("<script>var x = 1;</script>");
        assert!(reader_script(&doc).unwrap().is_none());
    }

    #[test]
    fn site_language_drops_the_region() {
        let source = D9Comics::new("pt-BR", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.site_lang(), "pt");
        let source = D9Comics::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.site_lang(), "en");
    }
}
