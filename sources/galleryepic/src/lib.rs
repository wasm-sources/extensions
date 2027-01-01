#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod html;
mod markdown;
mod nextjs;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{Gallery, IMAGE_CDN};
use crate::html::{
    abs_url, after_last, before_last, doc_base_url, jsoup_text, own_text_or_null, parse_selector,
    strip_base,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://galleryepic.com";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const CONTENT_POSITION: i32 = 0;
const COSPLAYER_POSITION: i32 = 2;
const MODEL_POSITION: i32 = 3;

pub struct GalleryEpic {
    info: SourceInfo,
    net: Net,
}

impl GalleryEpic {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = match lang {
            "zh" => 4_370_512_651_306_488_776,
            _ => 5_621_791_889_139_364_299,
        };
        Self {
            info: SourceInfo {
                id,
                name: "Gallery Epic".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Gallery Epic ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn lang(&self) -> &str {
        &self.info.lang
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    fn href_selector(&self, prefix: &str) -> Result<scraper::Selector, SourceError> {
        parse_selector(&format!("a[href^=\"/{}/{prefix}/\"]", self.lang()))
    }

    async fn cosplay_page(&self, page: i32, path: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{path}")).await?;
        let anchors = self.href_selector("cosplay")?;
        let images = parse_selector("img")?;
        let mut mangas = Vec::new();
        for anchor in doc.select(&anchors) {
            let Some(cover) = anchor.select(&images).next() else {
                continue;
            };
            mangas.push(SManga {
                url: strip_base(&abs_url(&base, anchor, "href"), BASE_URL),
                title: Some(cover.attr("alt").unwrap_or_default().to_owned()),
                thumbnail_url: Some(abs_url(&base, cover, "src")),
                ..SManga::default()
            });
        }
        let has_next_page = Self::has_next_page(&doc, &base, page)?;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn card_path(
        &self,
        doc: &Html,
        base: &Url,
        kind: &str,
        query: &str,
    ) -> Result<Option<String>, SourceError> {
        let cards = self.href_selector(kind)?;
        let headings = parse_selector("h3")?;
        let cards: Vec<_> = doc.select(&cards).collect();
        let matched = cards
            .iter()
            .find(|card| {
                card.select(&headings)
                    .next()
                    .is_some_and(|heading| jsoup_text(heading) == query)
            })
            .or_else(|| cards.first());
        Ok(matched.map(|card| {
            let href = strip_base(&abs_url(base, *card, "href"), BASE_URL);
            before_last(&href, '/').to_owned()
        }))
    }

    fn has_next_page(doc: &Html, base: &Url, page: i32) -> Result<bool, SourceError> {
        let selector = parse_selector("a[data-slot=\"pagination-link\"]")?;
        Ok(doc.select(&selector).any(|link| {
            after_last(&abs_url(base, link, "href"), '/')
                .parse::<i32>()
                .is_ok_and(|number| number > page)
        }))
    }

    async fn coser_page(&self, query: &str, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{BASE_URL}/{}/cosers/1?coserName={}",
            self.lang(),
            encode_query(query)
        );
        let path = {
            let (doc, base) = self.get_doc(url).await?;
            self.card_path(&doc, &base, "coser", query)?
        };
        let Some(path) = path else {
            return Ok(empty_page());
        };
        self.cosplay_page(page, &format!("{path}/{page}")).await
    }

    async fn model_page(&self, query: &str, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{BASE_URL}/{}/models/1?modelName={}",
            self.lang(),
            encode_query(query)
        );
        let path = {
            let (doc, base) = self.get_doc(url).await?;
            self.card_path(&doc, &base, "model", query)?
        };
        let Some(path) = path else {
            return Ok(empty_page());
        };
        self.album_page(page, &format!("{path}/{page}")).await
    }

    async fn album_page(&self, page: i32, path: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{path}")).await?;
        let anchors = self.href_selector("album")?;
        let images = parse_selector("img")?;
        let headings = parse_selector("h3")?;
        let mut mangas = Vec::new();
        for anchor in doc.select(&anchors) {
            let Some(cover) = anchor.select(&images).next() else {
                continue;
            };
            let title = anchor
                .select(&headings)
                .next()
                .and_then(own_text_or_null)
                .unwrap_or_else(|| cover.attr("alt").unwrap_or_default().to_owned());
            mangas.push(SManga {
                url: strip_base(&abs_url(&base, anchor, "href"), BASE_URL),
                title: Some(title),
                thumbnail_url: Some(abs_url(&base, cover, "src")),
                ..SManga::default()
            });
        }
        let has_next_page = Self::has_next_page(&doc, &base, page)?;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn gallery_dto(&self, url: String) -> Result<Gallery, SourceError> {
        let response = self.net.send(Request::get(url.clone())).await?.success()?;
        let html = response.text();
        let predicate = |value: &Value| {
            value
                .as_object()
                .is_some_and(|object| object.contains_key("images"))
        };
        let found = nextjs::extract_nextjs_html(&html, &predicate)?
            .ok_or_else(|| SourceError::Other("Unable to parse gallery details".to_owned()))?;
        Gallery::from_json(found, url.contains("/cosplay/"))
    }
}

fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 8);
    for byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~*+".contains(byte) {
            out.push(char::from(*byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn empty_page() -> MangasPage {
    MangasPage {
        mangas: Vec::new(),
        has_next_page: false,
    }
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}{}", manga.url)
}

fn chapter_url(chapter: &SChapter) -> String {
    if chapter.url.starts_with("http") {
        chapter.url.clone()
    } else {
        format!("{BASE_URL}{}", chapter.url)
    }
}

fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Content".to_owned(),
            values: vec!["Cosplay".to_owned(), "Album".to_owned()],
            default: 0,
        },
        Filter::Select {
            name: "Series".to_owned(),
            values: vec!["All".to_owned()],
            default: 0,
        },
        Filter::Text {
            name: "Cosplayer (e.g. Atsuki)".to_owned(),
            default: String::new(),
        },
        Filter::Text {
            name: "Model (e.g. Budaimao)".to_owned(),
            default: String::new(),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: FILTER_HINT.to_owned(),
        },
    ]
}

fn text_at(filters: &[FilterChange], position: i32) -> Option<String> {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.text_state.as_deref())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn select_at(filters: &[FilterChange], position: i32) -> Option<i32> {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
}

#[async_trait]
impl Source for GalleryEpic {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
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
        self.cosplay_page(page, &format!("/{}/cosplays/{page}", self.lang()))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.cosplay_page(page, &format!("/{}/cosplays/{page}", self.lang()))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let keyword = Some(query.trim())
            .filter(|query| !query.is_empty())
            .map(str::to_owned);
        let model = text_at(filters, MODEL_POSITION);
        let cosplayer = text_at(filters, COSPLAYER_POSITION);

        if select_at(filters, CONTENT_POSITION) == Some(1) {
            if let Some(name) = keyword.or(model) {
                return self.model_page(&name, page).await;
            }
            return self
                .album_page(page, &format!("/{}/albums/{page}", self.lang()))
                .await;
        }

        if let Some(coser) = keyword.or(cosplayer) {
            return self.coser_page(&coser, page).await;
        }

        self.cosplay_page(page, &format!("/{}/cosplays/{page}", self.lang()))
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let gallery = self.gallery_dto(manga_url(&manga)).await?;
        let chapter = SChapter {
            url: manga.url.clone(),
            name: "Chapter".to_owned(),
            number: Some("1".to_owned()),
            chapter_number: 1.0,
            scanlator: None,
            date_upload: parse_instant(gallery.created_at()),
            memo: Map::new(),
            ..Default::default()
        };
        let mut manga = gallery.to_manga(manga, self.lang())?;
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters: vec![chapter],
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
        let gallery = self.gallery_dto(chapter_url(chapter)).await?;
        Ok(gallery
            .images()
            .iter()
            .enumerate()
            .map(|(index, uuid)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{IMAGE_CDN}/{uuid}")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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

fn parse_instant(text: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(text).map_or(0, |date_time| date_time.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_recorded_creation_time() {
        assert_eq!(parse_instant("2026-12-06T19:23:15.227Z"), 1_796_584_995_227);
        assert_eq!(parse_instant("2026-12-06T19:23:15Z"), 1_796_584_995_000);
        assert_eq!(parse_instant("not a date"), 0);
    }

    #[test]
    fn query_values_are_percent_encoded() {
        assert_eq!(encode_query("love"), "love");
        assert_eq!(encode_query("a b&c"), "a%20b%26c");
    }

    #[test]
    fn text_filters_ignore_blank_values() {
        let filters = vec![FilterChange {
            position: 3,
            text_state: Some("  Miura  ".to_owned()),
            ..FilterChange::default()
        }];
        assert_eq!(text_at(&filters, 3).as_deref(), Some("Miura"));
        assert_eq!(text_at(&filters, 4), None);
    }
}
