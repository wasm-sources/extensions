mod html;
mod parse;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

use crate::html::doc_base_url;
use crate::parse::{parse_chapters, parse_details, parse_mangas, parse_pages};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangabahcesi.com";
const SOURCE_ID: i64 = 7_110_025_728_969_951_060;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const TYPE_VALUES: &[&str] = &["", "1", "2", "3", "4", "5"];
const STATUS_VALUES: &[&str] = &["", "1", "0"];

pub struct MangaBahcesi {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl MangaBahcesi {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Manga Bahçesi".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Manga Bahçesi ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, String, Response), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base, response))
    }

    async fn resolve_image(&self, url: &str) -> Result<String, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Ok(url.to_owned());
        };
        let is_decrypt = parsed
            .path_segments()
            .and_then(|mut segments| segments.next())
            == Some("decrypt");
        if !is_decrypt {
            return Ok(url.to_owned());
        }
        let Some(id) = parsed
            .query_pairs()
            .find(|(key, _)| key == "id")
            .map(|(_, value)| value.into_owned())
        else {
            return Ok(url.to_owned());
        };

        let body: String = form_urlencoded::Serializer::new(String::new())
            .extend_pairs([("id", id.as_str()), ("token", "")])
            .finish();
        let request = Request::post(
            format!("{BASE_URL}/PartialView/SifreCoz"),
            body.into_bytes(),
        )
        .header("X-Requested-With", "XMLHttpRequest")
        .header("Accept", "*/*")
        .header("Origin", BASE_URL)
        .header("Referer", BASE_URL);
        let response = self.net.send(request).await?;
        let code = response.code;
        let response = response.success()?;
        let path = response.text().trim_matches('"').to_owned();
        if path.is_empty() {
            return Err(SourceError::Other(format!(
                "Resim adresi çözülemedi. HTTP {code}"
            )));
        }
        if path.starts_with("http") {
            Ok(path)
        } else {
            Ok(format!("{BASE_URL}{path}"))
        }
    }

    fn search_url(page: i32, query: &str, filters: &[FilterChange]) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/Tr/Search"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut params = url.query_pairs_mut();
            params.append_pair("tur", "Manga");
            let trimmed = query.trim();
            if !trimmed.is_empty() {
                params.append_pair("kelime", trimmed);
            }
            params.append_pair("mangaTuru", select_value(filters, 0, TYPE_VALUES));
            params.append_pair("durum", select_value(filters, 1, STATUS_VALUES));
            params.append_pair("page", &page.to_string());
        }
        Ok(url.into())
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
    position: usize,
    values: &'static [&'static str],
) -> &'static str {
    let state = changes
        .iter()
        .find(|change| usize::try_from(change.position).ok() == Some(position))
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok());
    state
        .and_then(|state| values.get(state).copied())
        .unwrap_or("")
}

#[async_trait]
impl Source for MangaBahcesi {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Seri Tipi".to_owned(),
                values: ["Hepsi", "Manga", "Webtoon", "Manhwa", "Manhua", "Amatör"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Durum".to_owned(),
                values: ["Hepsi", "Devam Edenler", "Tamamlananlar"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                default: 0,
            },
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base, _) = self
            .get_doc(format!("{BASE_URL}/Tr/PopulerMangalar?page={page}"))
            .await?;
        parse_mangas(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base, _) = self
            .get_doc(format!("{BASE_URL}/Tr/YeniMangalar?page={page}"))
            .await?;
        parse_mangas(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = Self::search_url(page, query, filters)?;
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());

        let is_manga_page = Url::parse(&response.url).is_ok_and(|parsed| {
            parsed.path_segments().and_then(|mut segments| {
                segments.next();
                segments.next()
            }) == Some("Manga")
        });
        if is_manga_page {
            return Ok(MangasPage {
                mangas: vec![parse_details(&doc, &response.url)?],
                has_next_page: false,
            });
        }

        let base = doc_base_url(&doc, &response.url)?;
        parse_mangas(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base, response) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
        let mut details = parse_details(&doc, &response.url)?;
        details.initialized = true;
        let title = details.title.clone().unwrap_or_default();
        let chapters = parse_chapters(&doc, &base, &title, (self.now)())?;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base, _) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        let pages = parse_pages(&doc, &base)?
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect();
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        let raw = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => page.url.clone(),
        };
        self.resolve_image(&raw).await
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let raw = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => page.url.clone(),
        };
        let url = self.resolve_image(&raw).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        let resolved = self.resolve_image(url).await?;
        self.fetch_to_file(&resolved).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn select(position: i32, state: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        }
    }

    #[test]
    fn missing_select_filters_default_to_the_first_value() {
        assert_eq!(select_value(&[], 0, TYPE_VALUES), "");
        assert_eq!(select_value(&[select(1, 2)], 0, TYPE_VALUES), "");
        assert_eq!(select_value(&[select(0, 5)], 0, TYPE_VALUES), "5");
        assert_eq!(select_value(&[select(1, 2)], 1, STATUS_VALUES), "0");
        assert_eq!(select_value(&[select(1, 9)], 1, STATUS_VALUES), "");
    }

    #[test]
    fn search_urls_follow_the_original_parameter_order() {
        let url = MangaBahcesi::search_url(2, " love ", &[select(0, 3)]).unwrap();
        assert_eq!(
            url,
            "https://mangabahcesi.com/Tr/Search?tur=Manga&kelime=love&mangaTuru=3&durum=&page=2"
        );
        let url = MangaBahcesi::search_url(1, "  ", &[]).unwrap();
        assert_eq!(
            url,
            "https://mangabahcesi.com/Tr/Search?tur=Manga&mangaTuru=&durum=&page=1"
        );
    }
}
