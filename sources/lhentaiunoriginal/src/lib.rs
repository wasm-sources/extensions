#[cfg(target_arch = "wasm32")]
mod wasm;

mod html;
mod markdown;
mod nextjs;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, doc_base_url, jsoup_text, selector, strip_domain};
use crate::markdown::Builder as MarkdownBuilder;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://lhentai.com";
const SOURCE_ID: i64 = 6_809_619_983_940_497_141;
const UNKNOWN_AUTHOR: &str = "Artista desconocido";

const UNKNOWN: i32 = 0;
const COMPLETED: i32 = 2;

const CATEGORIES: [(&str, &str); 7] = [
    ("Todo", "browse"),
    ("Manga", "manga"),
    ("Doujinshi", "doujinshi"),
    ("Occidental", "western"),
    ("Set de imágenes", "image-set"),
    ("CG de juego", "game-cg"),
    ("CG de artista", "artist-cg"),
];

#[derive(Deserialize)]
struct Gallery {
    title: String,
    author: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    status: Option<String>,
    #[serde(rename = "coverUrl")]
    cover_url: Option<String>,
    pages: i32,
    #[serde(rename = "sourceId")]
    source_id: String,
}

impl Gallery {
    fn to_manga(&self, base: &Url, info: Option<&str>) -> SManga {
        let mut description = MarkdownBuilder::new();
        description
            .info(info)
            .field("Páginas", Some(&self.pages.to_string()));
        SManga {
            title: Some(self.title.clone()),
            author: self
                .author
                .clone()
                .filter(|author| author != UNKNOWN_AUTHOR),
            genre: (!self.genres.is_empty()).then(|| self.genres.join(", ")),
            status: if self.status.as_deref() == Some("Completed") {
                COMPLETED
            } else {
                UNKNOWN
            },
            thumbnail_url: self
                .cover_url
                .as_ref()
                .and_then(|cover| base.join(cover).ok())
                .map(Into::into),
            extra_info: vec![ext_common::api::ExtraInfo {
                label: "Páginas".to_owned(),
                value: self.pages.to_string(),
            }],
            description: description.build(),
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            ..SManga::default()
        }
    }
}

pub struct LHentaiUnoriginal {
    info: SourceInfo,
    net: Net,
}

fn query_value(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

fn slug(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_separator = false;
    for character in text.to_lowercase().chars() {
        if character.is_ascii_lowercase() || character.is_ascii_digit() {
            if pending_separator && !out.is_empty() {
                out.push('-');
            }
            pending_separator = false;
            out.push(character);
        } else {
            pending_separator = true;
        }
    }
    out
}

fn text_state(changes: &[FilterChange], position: i32) -> String {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.text_state.clone())
        .unwrap_or_default()
}

fn select_state(changes: &[FilterChange], position: i32) -> usize {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|state| *state < CATEGORIES.len())
        .unwrap_or(0)
}

fn json_text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => Some(text.clone()),
        other @ (Value::Null
        | Value::Bool(_)
        | Value::Number(_)
        | Value::Array(_)
        | Value::Object(_)) => Some(other.to_string()),
    }
}

impl LHentaiUnoriginal {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "lHentai (unoriginal)".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("lHentai (unoriginal) ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(scraper::Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = scraper::Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
    }

    async fn get_listing(&self, path: &str, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = format!("{BASE_URL}/{path}");
        if page > 1 {
            let _formatted = write!(url, "/page/{page}");
        }
        let (document, base) = self.get_doc(&url).await?;
        parse_listing(&document, &base)
    }

    pub async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let mut segments = url.path_segments().into_iter().flatten();
        if segments.next() != Some("g") {
            return Ok(None);
        }
        let Some(id) = segments.next().filter(|id| !id.is_empty()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/g/{id}"),
            ..SManga::default()
        };
        let update = self.manga_update(manga, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
    }
}

fn parse_listing(document: &scraper::Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cards = selector("a.grid-card")?;
    let titles = selector("strong")?;
    let covers = selector("img.cover__image")?;
    let mut mangas = Vec::new();
    for card in document.select(&cards) {
        let title = card
            .select(&titles)
            .next()
            .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, card, "href")),
            title: Some(jsoup_text(title)),
            thumbnail_url: card
                .select(&covers)
                .next()
                .map(|cover| abs_url(base, cover, "src")),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: document
            .select(&selector("nav.catalog-pagination > a:last-child")?)
            .next()
            .is_some(),
    })
}

#[async_trait]
impl Source for LHentaiUnoriginal {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Los filtros se ignoran al buscar por texto; la etiqueta va antes que el artista"
                    .to_owned(),
            },
            Filter::Select {
                name: "Categoría".to_owned(),
                values: CATEGORIES
                    .iter()
                    .map(|(name, _)| (*name).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Text {
                name: "Etiqueta".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "Artista".to_owned(),
                default: String::new(),
            },
        ])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_listing("popular", page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_listing("new", page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            let mut url = format!("{BASE_URL}/search");
            if page > 1 {
                let _formatted = write!(url, "/page/{page}");
            }
            let _formatted = write!(url, "?q={}&lang=es", query_value(query.trim()));
            let (document, base) = self.get_doc(&url).await?;
            return parse_listing(&document, &base);
        }
        let tag = slug(&text_state(filters, 2));
        let artist = slug(&text_state(filters, 3));
        let path = if !tag.is_empty() {
            format!("tag/{tag}")
        } else if !artist.is_empty() {
            format!("artist/{artist}")
        } else {
            CATEGORIES
                .get(select_state(filters, 1))
                .ok_or_else(|| SourceError::Other("invalid CATEGORIES index".to_owned()))?
                .1
                .to_owned()
        };
        self.get_listing(&path, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        let id = manga.url.rsplit('/').next().unwrap_or_default().to_owned();
        let found = nextjs::find(&document, &|value: &Value| {
            value.get("sourceId").is_some() && json_text(value.get("id")).as_deref() == Some(&id)
        })?
        .ok_or_else(|| SourceError::Other("Failed to extract gallery".to_owned()))?;
        let gallery: Gallery =
            serde_json::from_value(found).map_err(|error| SourceError::Other(error.to_string()))?;
        let info = document
            .select(&selector(".detail-alternate")?)
            .next()
            .map(jsoup_text);
        let mut details = gallery.to_manga(&base, info.as_deref());
        details.url.clone_from(&manga.url);
        let chapter = SChapter {
            url: manga.url,
            name: "Galería".to_owned(),
            memo: Map::from_iter([
                (
                    "source".to_owned(),
                    Value::String(gallery.source_id.clone()),
                ),
                ("pages".to_owned(), json!(gallery.pages)),
            ]),
            ..SChapter::default()
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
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
        let source = chapter
            .memo
            .get("source")
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Other("missing chapter memo.source".to_owned()))?;
        let pages = chapter
            .memo
            .get("pages")
            .and_then(Value::as_i64)
            .ok_or_else(|| SourceError::Other("missing chapter memo.pages".to_owned()))?;
        Ok((1..=pages)
            .map(|number| Page {
                index: i32::try_from(number - 1).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{BASE_URL}/api/media/{source}/{number}.jpg")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or(SourceError::Unsupported)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_lowercase_and_collapse_separators() {
        assert_eq!(slug("Big Breasts"), "big-breasts");
        assert_eq!(slug("  Full--Color  "), "full-color");
        assert_eq!(slug("ÁCCENT"), "ccent");
        assert_eq!(slug(""), "");
    }

    #[test]
    fn filters_default_to_a_browse_listing() {
        let changes: Vec<FilterChange> = Vec::new();
        assert_eq!(text_state(&changes, 2), "");
        assert_eq!(select_state(&changes, 1), 0);
        assert_eq!(CATEGORIES[0].1, "browse");
    }

    #[test]
    fn galleries_become_mangas_with_the_markdown_description() {
        let gallery = Gallery {
            title: "T".to_owned(),
            author: Some(UNKNOWN_AUTHOR.to_owned()),
            genres: vec!["a".to_owned(), "b".to_owned()],
            status: Some("Completed".to_owned()),
            cover_url: Some("/api/media/1/cover.jpg".to_owned()),
            pages: 21,
            source_id: "1".to_owned(),
        };
        let base = Url::parse(BASE_URL).unwrap();
        let manga = gallery.to_manga(&base, Some("Manga · Español"));
        assert_eq!(manga.author, None);
        assert_eq!(manga.genre.as_deref(), Some("a, b"));
        assert_eq!(manga.status, COMPLETED);
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://lhentai.com/api/media/1/cover.jpg")
        );
        assert_eq!(
            manga.description.as_deref(),
            Some("Manga · Español · **Páginas:** 21")
        );
    }
}
