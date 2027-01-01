#[cfg(target_arch = "wasm32")]
mod wasm;

mod parse;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::parse::{
    ChapterListDto, manga_id, parse_chapters, parse_details, parse_latest, parse_pages,
    parse_popular, parse_search,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://submanhwa.com";
const SOURCE_ID: i64 = 1_136_717_301_008_230_074;
const ACCEPT_LANGUAGE: &str = "es-PE,es;q=0.9,en-US;q=0.8,en;q=0.7";
const CHAPTERS_PER_PAGE: usize = 50;
const SORT_POSITION: i32 = 0;
const TYPE_POSITION: i32 = 1;
const STATUS_POSITION: i32 = 2;
const SORT_DEFAULT: usize = 2;
const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Actualizados", ""),
    ("Nuevos", "new"),
    ("Populares", "popular"),
    ("A - Z", "az"),
];
const TYPE_OPTIONS: &[(&str, &str)] = &[
    ("Todos", ""),
    ("+15", "2"),
    ("+18", "1"),
    ("BL", "6"),
    ("Shoujo", "11"),
    ("Manga", "mangas"),
    ("Comic", "8"),
];
const STATUS_OPTIONS: &[(&str, &str)] = &[("Todos", ""), ("En Curso", "1"), ("Completa", "2")];

pub struct Submanhwa {
    info: SourceInfo,
    net: Net,
}

impl Submanhwa {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Submanhwa".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Submanhwa ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn send(&self, url: &str) -> Result<Response, SourceError> {
        self.net
            .send(Request::get(url).header("Accept-Language", ACCEPT_LANGUAGE))
            .await?
            .success()
    }

    async fn document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.send(url).await?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.send(url).await?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_details(&self, path: &str) -> Result<(Html, Url), SourceError> {
        self.document(&format!("{BASE_URL}{path}")).await
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let segments = url.path_segments().map_or(0, |segments| {
            segments
                .filter(|segment| !segment.trim().is_empty())
                .count()
        });
        if segments < 2 {
            return Ok(None);
        }
        let (doc, base) = self.fetch_details(url.path()).await?;
        Ok(Some(parse_details(&doc, &base, url.path())?))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.send(url).await?.into_fetched())
    }
}

fn site_url(path: &[&str], query: &[(&str, String)]) -> Result<Url, SourceError> {
    let mut url = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    url.path_segments_mut()
        .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?
        .extend(path);
    if !query.is_empty() {
        url.query_pairs_mut()
            .extend_pairs(query.iter().map(|(key, value)| (*key, value.as_str())));
        if let Some(encoded) = url.query().map(|query| query.replace('+', "%20")) {
            url.set_query(Some(&encoded));
        }
    }
    Ok(url)
}

fn absolute_url(query: &str) -> Option<Url> {
    Url::parse(query.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

fn selected(
    filters: &[FilterChange],
    position: i32,
    options: &[(&'static str, &'static str)],
    default: usize,
) -> &'static str {
    let index = filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(default);
    options.get(index).map_or("", |(_, value)| *value)
}

fn select_filter(name: &str, options: &[(&str, &str)], default: i32) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default,
    }
}

fn filter_list() -> Vec<Filter> {
    vec![
        select_filter("Ordenar", SORT_OPTIONS, 2),
        select_filter("Tipo", TYPE_OPTIONS, 0),
        select_filter("Estado", STATUS_OPTIONS, 0),
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Pulse 'Restablecer' para cargar los filtros".to_owned(),
        },
    ]
}

#[async_trait]
impl Source for Submanhwa {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = site_url(
            &["filterList"],
            &[
                ("page", page.to_string()),
                ("sortBy", "views".to_owned()),
                ("asc", "false".to_owned()),
            ],
        )?;
        let (doc, base) = self.document(url.as_str()).await?;
        parse_popular(&doc, &base)
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.document(&format!("{BASE_URL}/")).await?;
        parse_latest(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            let mangas = self.manga_by_url(&url).await?;
            return Ok(MangasPage {
                mangas: mangas.into_iter().collect(),
                has_next_page: false,
            });
        }
        let mut pairs = Vec::new();
        if !query.is_empty() {
            pairs.push(("search", query.to_owned()));
        }
        for (key, value) in [
            (
                "sort",
                selected(filters, SORT_POSITION, SORT_OPTIONS, SORT_DEFAULT),
            ),
            ("type", selected(filters, TYPE_POSITION, TYPE_OPTIONS, 0)),
            (
                "status",
                selected(filters, STATUS_POSITION, STATUS_OPTIONS, 0),
            ),
        ] {
            if !value.is_empty() {
                pairs.push((key, value.to_owned()));
            }
        }
        pairs.push(("page", page.to_string()));
        let url = site_url(&["biblioteca"], &pairs)?;
        let (doc, base) = self.document(url.as_str()).await?;
        parse_search(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (details, id) = {
            let (doc, base) = self.fetch_details(&manga.url).await?;
            (parse_details(&doc, &base, &manga.url)?, manga_id(&doc))
        };
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: details,
                chapters,
                related: None,
            });
        }
        let id = id
            .ok_or_else(|| SourceError::Other("No se pudo encontrar el ID del manga".to_owned()))?;
        let chapter_base =
            Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        let mut all = Vec::new();
        let mut page: usize = 1;
        loop {
            let url = format!(
                "{BASE_URL}/lista-capitulos/serie/{id}?orden=desc&offset={}&limit={CHAPTERS_PER_PAGE}",
                (page - 1) * CHAPTERS_PER_PAGE
            );
            let list: ChapterListDto = self.get_json(&url).await?;
            let parsed = parse_chapters(&list.html, &chapter_base)?;
            if parsed.is_empty() {
                break;
            }
            all.extend(parsed);
            page += 1;
            if !list.has_next {
                break;
            }
        }
        Ok(MangaUpdate {
            manga: details,
            chapters: all,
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
        let (doc, base) = self.document(&format!("{BASE_URL}{}", chapter.url)).await?;
        parse_pages(&doc, &base)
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
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}
