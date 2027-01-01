mod dates;
mod filters;
mod html;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dates::parse_arabic_date;
use crate::filters::FilterState;
use crate::html::{
    abs_url, decode_percent, doc_base_url, jsoup_text, next_element_sibling, parse_selector,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentailek.com";
const NAME: &str = "هنتاي ليك";
const SOURCE_ID: i64 = 1_258_840_903_039_841_012;

pub struct HentaiLek {
    info: SourceInfo,
    net: Net,
}

impl HentaiLek {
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

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_browse(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = if query.trim().is_empty() {
            let state = FilterState::from_changes(changes);
            let mut url = format!("{BASE_URL}/library");
            let mut separator = '?';
            for (name, value) in state.query_pairs() {
                url.push(separator);
                separator = '&';
                url.push_str(name);
                url.push('=');
                url.push_str(&encode_query_value(&value));
            }
            url
        } else {
            format!("{BASE_URL}/search?q={}", encode_query_value(query))
        };
        let _formatted = write!(url, "&page={page}");
        let (doc, base) = self.get_doc(&url).await?;
        let next = parse_selector("a[rel=next]")?;
        Ok(MangasPage {
            mangas: parse_manga_list(&doc, &base)?,
            has_next_page: doc.select(&next).next().is_some(),
        })
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some("hentailek.com") {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.len() != 2 || *segments.first().ok_or(SourceError::NotFound)? != "manga" {
            return Ok(None);
        }
        let (doc, base) = self.get_doc(url.as_str()).await?;
        let mut manga = parse_details(&doc, &base, &decode_percent(url.path()))?;
        manga.initialized = true;
        Ok(Some(manga))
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

fn encode_query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn parse_manga_list(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let links = parse_selector("a[href]")?;
    let headings = parse_selector("h3")?;
    let images = parse_selector("img")?;
    let mut mangas: Vec<SManga> = Vec::new();
    for element in doc.select(&links) {
        let href = abs_url(base, element, "href");
        let Ok(url) = Url::parse(&href) else {
            continue;
        };
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.len() != 2 || *segments.first().ok_or(SourceError::NotFound)? != "manga" {
            continue;
        }
        let title = element
            .select(&headings)
            .next()
            .map_or_else(String::new, |heading| jsoup_text(heading).trim().to_owned());
        let thumbnail = element
            .select(&images)
            .next()
            .map(|image| abs_url(base, image, "src"))
            .filter(|src| !src.is_empty());
        mangas.push(SManga {
            url: decode_percent(url.path()),
            title: Some(title),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            thumbnail_url: thumbnail,
            update_strategy: ext_common::api::UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: serde_json::Map::new(),
            ..Default::default()
        });
    }
    mangas.retain(|manga| {
        manga
            .title
            .as_deref()
            .is_some_and(|title| !title.is_empty())
    });
    let mut seen: Vec<String> = Vec::new();
    mangas.retain(|manga| {
        if seen.contains(&manga.url) {
            false
        } else {
            seen.push(manga.url.clone());
            true
        }
    });
    Ok(mangas)
}

fn section<'a>(doc: &'a Html, label: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    let subtitles = parse_selector("h3.h-sub")?;
    for subtitle in doc.select(&subtitles) {
        if !jsoup_text(subtitle).contains(label) {
            continue;
        }
        if let Some(sibling) = next_element_sibling(subtitle) {
            return Ok(Some(sibling));
        }
    }
    Ok(None)
}

fn info(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let Some(container) = section(doc, "معلومات")? else {
        return Ok(None);
    };
    let divs = parse_selector("div")?;
    let terms = parse_selector("dt")?;
    let definitions = parse_selector("dd")?;
    for div in container.select(&divs) {
        let term = div
            .select(&terms)
            .next()
            .map_or_else(String::new, |term| jsoup_text(term).trim().to_owned());
        if term != label {
            continue;
        }
        let value = div
            .select(&definitions)
            .next()
            .map_or_else(String::new, |definition| {
                jsoup_text(definition).trim().to_owned()
            });
        return Ok((!value.is_empty()).then_some(value));
    }
    Ok(None)
}

fn genres(doc: &Html) -> Result<Vec<String>, SourceError> {
    let Some(container) = section(doc, "معلومات")? else {
        return Ok(Vec::new());
    };
    let divs = parse_selector("div")?;
    let terms = parse_selector("dt")?;
    let definitions = parse_selector("dd")?;
    let genre_links = parse_selector("a[href*=genres]")?;
    for div in container.select(&divs) {
        let term = div
            .select(&terms)
            .next()
            .map_or_else(String::new, |term| jsoup_text(term).trim().to_owned());
        if term != "التصنيفات" {
            continue;
        }
        let Some(definition) = div.select(&definitions).next() else {
            return Ok(Vec::new());
        };
        return Ok(definition
            .select(&genre_links)
            .map(|link| jsoup_text(link).trim().to_owned())
            .filter(|name| !name.is_empty())
            .collect());
    }
    Ok(Vec::new())
}

fn parse_details(doc: &Html, base: &Url, manga_url: &str) -> Result<SManga, SourceError> {
    let title = doc
        .select(&parse_selector("h1.h-hero")?)
        .next()
        .map_or_else(String::new, |title| jsoup_text(title).trim().to_owned());
    let thumbnail = doc
        .select(&parse_selector("img[src*=cover]")?)
        .next()
        .map(|image| abs_url(base, image, "src"))
        .filter(|src| !src.is_empty());
    let description = section(doc, "الملخّص")?
        .map(|element| jsoup_text(element).trim().to_owned())
        .filter(|text| !text.is_empty());
    let author = info(doc, "المؤلّف")?;
    let artist = info(doc, "الرسّام")?;
    let status = match info(doc, "الحالة")?.as_deref() {
        Some("مستمرّة") => 1,
        Some("مكتملة") => 2,
        _ => 0,
    };
    let mut names = genres(doc)?;
    if let Some(kind) = info(doc, "النوع")? {
        names.push(kind);
    }
    Ok(SManga {
        url: manga_url.to_owned(),
        title: Some(title),
        artist,
        author,
        description,
        genres: names.clone(),
        original_language: info(doc, "النوع")?
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned),
        genre: Some(names.join(", ")),
        status,
        thumbnail_url: thumbnail,
        update_strategy: ext_common::api::UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: serde_json::Map::new(),
        ..Default::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let links = parse_selector("div.overflow-hidden a[href]")?;
    let names = parse_selector("span.min-w-0")?;
    let dates = parse_selector("span.text-xs.text-muted")?;
    let mut chapters: Vec<SChapter> = Vec::new();
    for element in doc.select(&links) {
        let href = abs_url(base, element, "href");
        let Ok(url) = Url::parse(&href) else {
            continue;
        };
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.len() != 3
            || *segments.first().ok_or(SourceError::NotFound)? != "manga"
            || !segments
                .get(2)
                .ok_or(SourceError::NotFound)?
                .starts_with("chapter-")
        {
            continue;
        }
        let name = element
            .select(&names)
            .next()
            .map_or_else(String::new, |name| jsoup_text(name).trim().to_owned())
            .trim()
            .to_owned();
        let name = if name.is_empty() {
            jsoup_text(element).trim().to_owned()
        } else {
            name
        };
        let date = element.select(&dates).next().map(|date| jsoup_text(date));
        chapters.push(SChapter {
            url: decode_percent(url.path()),
            name,
            chapter_number: -1.0,
            scanlator: None,
            date_upload: parse_arabic_date(date.as_deref()),
            memo: serde_json::Map::new(),
            ..Default::default()
        });
    }
    let mut seen: Vec<String> = Vec::new();
    chapters.retain(|chapter| {
        if seen.contains(&chapter.url) {
            false
        } else {
            seen.push(chapter.url.clone());
            true
        }
    });
    Ok(chapters)
}

#[async_trait]
impl Source for HentaiLek {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filter_list())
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
        self.fetch_browse(
            page,
            "",
            &[FilterChange {
                position: 3,
                select_state: Some(1),
                ..FilterChange::default()
            }],
        )
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_browse(page, "", &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query) {
            let manga = self.manga_by_url(&url).await?;
            return Ok(MangasPage {
                mangas: manga.into_iter().collect(),
                has_next_page: false,
            });
        }
        self.fetch_browse(page, query, changes).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        Ok(MangaUpdate {
            manga: parse_details(&doc, &base, &manga.url)?,
            chapters: parse_chapters(&doc, &base)?,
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
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let images = parse_selector("div.reader-page img")?;
        Ok(doc
            .select(&images)
            .enumerate()
            .filter_map(|(index, image)| {
                let src = abs_url(&base, image, "src");
                (!src.is_empty()).then(|| Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(src),
                    music_key: None,
                })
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
    fn query_values_are_percent_encoded_like_okhttp() {
        assert_eq!(encode_query_value("love"), "love");
        assert_eq!(encode_query_value("a b"), "a%20b");
    }
}
