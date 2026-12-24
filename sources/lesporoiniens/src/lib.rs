#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde_json::Map;
use tokio::sync::mpsc::Sender;

use crate::dto::{
    ConfigResponse, LocalReaderData, PageData, SeriesData, chapter_map, manga_url,
    to_detailed_smanga, to_smanga,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://lesporoiniens.org";
const SOURCE_ID: i64 = 7_783_284_177_278_678_538;
const SERIES_DATA_SELECTOR: &str = "#series-data-placeholder";
const READER_DATA_SELECTOR: &str = "#reader-data-placeholder";

pub struct LesPoroiniens {
    info: SourceInfo,
    net: Net,
}

impl LesPoroiniens {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Les Poroiniens".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Les Poroiniens ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_catalogue(&self) -> Result<Vec<SeriesData>, SourceError> {
        let config: ConfigResponse = self
            .get_json(format!("{BASE_URL}/data/config.json"))
            .await?;
        let mut series = Vec::with_capacity(config.local_series_files.len());
        for file_name in config.local_series_files {
            let url = format!("{BASE_URL}/data/series/{}", path_segment(&file_name));
            if let Ok(entry) = self.get_json::<SeriesData>(url).await {
                series.push(entry);
            }
        }
        Ok(series)
    }

    async fn catalogue_page(&self) -> Result<MangasPage, SourceError> {
        let catalogue = self.fetch_catalogue().await?;
        Ok(MangasPage {
            mangas: catalogue.iter().map(to_smanga).collect(),
            has_next_page: false,
        })
    }

    async fn catalogue_search(&self, query: &str) -> Result<MangasPage, SourceError> {
        let needle = query.to_lowercase();
        let catalogue = self.fetch_catalogue().await?;
        let mangas = catalogue
            .iter()
            .filter(|series| {
                contains(Some(&series.title), &needle)
                    || contains(series.author.as_deref(), &needle)
                    || contains(series.artist.as_deref(), &needle)
                    || series.alternative_titles.as_ref().is_some_and(|titles| {
                        titles.iter().any(|title| contains(Some(title), &needle))
                    })
            })
            .map(to_smanga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn get_document(&self, url: String) -> Result<scraper::Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(scraper::Html::parse_document(&response.text()))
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

fn contains(haystack: Option<&str>, needle_lowercase: &str) -> bool {
    haystack.is_some_and(|value| value.to_lowercase().contains(needle_lowercase))
}

fn placeholder_json(doc: &scraper::Html, selector: &str) -> Result<String, SourceError> {
    let selector = scraper::Selector::parse(selector)
        .map_err(|error| SourceError::Other(format!("invalid selector: {error:?}")))?;
    let element = doc
        .select(&selector)
        .next()
        .ok_or_else(|| SourceError::Other("placeholder missing".to_owned()))?;
    Ok(element.text().collect())
}

fn path_segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b' '
            | b'"'
            | b'<'
            | b'>'
            | b'^'
            | b'`'
            | b'{'
            | b'}'
            | b'|'
            | b'\\'
            | b'?'
            | b'#'
            | 0x00..=0x1f
            | 0x7f..=0xff => push_encoded(&mut out, byte),
            _ => out.push(char::from(byte)),
        }
    }
    out
}

fn push_encoded(out: &mut String, byte: u8) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    out.push('%');
    out.push(char::from(HEX[usize::from(byte >> 4)]));
    out.push(char::from(HEX[usize::from(byte & 0x0f)]));
}

fn build_chapters(series: &SeriesData) -> Result<Vec<SChapter>, SourceError> {
    let chapters = chapter_map(series.chapters.as_ref())
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let multiple = chapters.len() > 1;
    let base = manga_url(series);
    let mut list = Vec::with_capacity(chapters.len());
    for (number, data) in &chapters {
        if data.licencied {
            continue;
        }
        let title = data.title.clone().unwrap_or_default();
        let volume = data.volume.clone().unwrap_or_default();
        let name = if multiple {
            let mut name = String::new();
            if !volume.trim().is_empty() {
                name.push_str("Vol. ");
                name.push_str(&volume);
                name.push(' ');
            }
            name.push_str("Ch. ");
            name.push_str(number);
            if !title.trim().is_empty() {
                name.push_str(" – ");
                name.push_str(&title);
            }
            name
        } else if title.trim().is_empty() {
            "One Shot".to_owned()
        } else {
            format!("One Shot – {title}")
        };
        list.push(SChapter {
            url: format!("{base}/{number}"),
            name,
            chapter_number: number.parse::<f32>().unwrap_or(-1.0),
            scanlator: None,
            date_upload: data.last_updated.saturating_mul(1000),
            memo: Map::new(),
            ..Default::default()
        });
    }
    list.sort_by(|left, right| right.chapter_number.total_cmp(&left.chapter_number));
    Ok(list)
}

#[async_trait]
impl Source for LesPoroiniens {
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
        self.catalogue_page().await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return self.catalogue_page().await;
        }
        if page > 1 {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        self.catalogue_search(trimmed).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let json = {
            let doc = self
                .get_document(format!("{BASE_URL}{}", manga.url))
                .await?;
            placeholder_json(&doc, SERIES_DATA_SELECTOR)?
        };
        let series: SeriesData =
            serde_json::from_str(&json).map_err(|error| SourceError::Other(error.to_string()))?;
        let mut details = to_detailed_smanga(&series);
        details.initialized = true;
        Ok(MangaUpdate {
            chapters: build_chapters(&series)?,
            manga: details,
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
        let json = {
            let doc = self
                .get_document(format!("{BASE_URL}{}", chapter.url))
                .await?;
            placeholder_json(&doc, READER_DATA_SELECTOR)?
        };
        let reader: LocalReaderData =
            serde_json::from_str(&json).map_err(|error| SourceError::Other(error.to_string()))?;
        let chapter_number = chapter
            .url
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("");
        let chapters = chapter_map(reader.series.chapters.as_ref())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let data = chapters
            .iter()
            .find(|(key, _)| key == chapter_number)
            .map(|(_, data)| data)
            .ok_or_else(|| {
                SourceError::Other(format!(
                    "Chapter data not found for chapter {chapter_number}"
                ))
            })?;

        let chapter_url = data
            .groups
            .as_ref()
            .and_then(|groups| groups.values().next())
            .ok_or_else(|| {
                SourceError::Other(format!(
                    "Chapter URL not found for chapter {chapter_number}"
                ))
            })?;
        let image_urls = if chapter_url.contains("imgchest") {
            let chapter_id = chapter_url.rsplit('/').next().unwrap_or("");
            let pages: Vec<PageData> = self
                .get_json(format!(
                    "{BASE_URL}/api/imgchest-chapter-pages?id={chapter_id}"
                ))
                .await?;
            pages.into_iter().map(|page| page.link).collect()
        } else {
            self.get_json::<Vec<String>>(format!("{BASE_URL}{chapter_url}"))
                .await?
        };
        Ok(image_urls
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Page has no image url".to_owned()))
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
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(progress) = progress {
            let _ = progress.send(100).await;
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
    fn series_file_names_are_percent_encoded_like_okhttp() {
        assert_eq!(
            path_segment("Les sources thermales secrètes du Nouvel An.json"),
            "Les%20sources%20thermales%20secr%C3%A8tes%20du%20Nouvel%20An.json"
        );
        assert_eq!(
            path_segment("L'histoire d'une Nageuse, grande.json"),
            "L'histoire%20d'une%20Nageuse,%20grande.json"
        );
        assert_eq!(path_segment("Selfishness100.json"), "Selfishness100.json");
    }
}
