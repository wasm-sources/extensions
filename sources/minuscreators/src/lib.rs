#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod genres;
mod markdown;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ReaderDto, RecentDto, SearchDto, WorkDetailsDto};
use crate::genres::filter_genres;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://minuscreators.com";
const SOURCE_ID: i64 = 7_733_585_535_206_507_786;
const LIMIT: i32 = 50;
const LANGUAGE: &str = "ES";

const SORTS: &[(&str, &str)] = &[
    ("Más populares", "populares"),
    ("Más recientes", "recientes"),
];
const TYPES: &[(&str, Option<&str>)] = &[
    ("Cómics y mangas", None),
    ("Cómic", Some("comic")),
    ("Manga", Some("manga")),
];
const NSFW: &[(&str, &str)] = &[
    ("Mostrar todo", "todos"),
    ("Ocultar NSFW", "sin-nsfw"),
    ("Solo NSFW", "solo-nsfw"),
];

pub struct MinusCreators {
    info: SourceInfo,
    net: Net,
}

impl MinusCreators {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Minus Creators".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Minus Creators ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn api_url(script: &str, params: &[(&str, String)]) -> String {
        let mut url = format!("{BASE_URL}/api/{script}");
        for (index, (key, value)) in params.iter().enumerate() {
            url.push(if index == 0 { '?' } else { '&' });
            url.push_str(&encode_query_component(key));
            url.push('=');
            url.push_str(&encode_query_component(value));
        }
        url
    }

    fn xhr(request: Request) -> Request {
        request.header("X-Requested-With", "XMLHttpRequest")
    }

    async fn get_json<T: DeserializeOwned>(
        &self,
        url: String,
        from: Option<String>,
    ) -> Result<T, SourceError> {
        let mut request = Self::xhr(Request::get(url));
        if let Some(from) = from {
            request = request.header("Referer", from);
        }
        let response = self.net.send(request).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn search_works(
        &self,
        page: i32,
        params: &[(&str, String)],
    ) -> Result<MangasPage, SourceError> {
        let mut pairs: Vec<(&str, String)> = vec![
            ("limite", LIMIT.to_string()),
            ("pagina", page.to_string()),
            ("idiomaInterfaz", LANGUAGE.to_owned()),
        ];
        pairs.extend(params.iter().cloned());
        let result: SearchDto = self
            .get_json(Self::api_url("buscar.php", &pairs), None)
            .await?;
        let base = Self::site_url()?;
        Ok(MangasPage {
            mangas: result
                .obras
                .iter()
                .filter(|work| work.is_comic())
                .map(|work| work.to_s_manga(&base))
                .collect(),
            has_next_page: page * LIMIT < result.total_obras,
        })
    }

    async fn get_work(&self, id: &str) -> Result<crate::dto::WorkDetailDto, SourceError> {
        let url = Self::api_url(
            "obra_preview.php",
            &[("id", id.to_owned()), ("idioma", LANGUAGE.to_owned())],
        );
        let details: WorkDetailsDto = self.get_json(url, None).await?;
        Ok(details.obra)
    }

    fn site_url() -> Result<Url, SourceError> {
        Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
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

fn encode_query_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for &byte in raw.as_bytes() {
        let keep = matches!(
            byte,
            b'A'..=b'Z'
                | b'a'..=b'z'
                | b'0'..=b'9'
                | b'-'
                | b'.'
                | b'_'
                | b'~'
                | b'!'
                | b'$'
                | b'('
                | b')'
                | b'*'
                | b'+'
                | b','
                | b';'
                | b':'
                | b'@'
                | b'/'
                | b'?'
                | b'['
                | b']'
                | b'{'
                | b'}'
                | b'|'
                | b'\\'
                | b'^'
                | b'`'
        );
        if keep {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn option_at(table: &[(&str, Option<&str>)], state: usize) -> Option<String> {
    table
        .get(state)
        .and_then(|(_, value)| *value)
        .map(str::to_owned)
}

fn value_at(table: &[(&str, &str)], state: usize) -> String {
    table
        .get(state.min(table.len().saturating_sub(1)))
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

struct SearchState {
    sort: usize,
    kind: usize,
    genre: usize,
    nsfw: usize,
}

impl SearchState {
    fn from_changes(filters: &[FilterChange]) -> Self {
        let mut state = Self {
            sort: 0,
            kind: 0,
            genre: 0,
            nsfw: 0,
        };
        for change in filters {
            let Some(selected) = change
                .select_state
                .and_then(|value| usize::try_from(value).ok())
            else {
                continue;
            };
            match change.position {
                0 => state.sort = selected,
                1 => state.kind = selected,
                2 => state.genre = selected,
                3 => state.nsfw = selected,
                _ => {}
            }
        }
        state
    }
}

#[async_trait]
impl Source for MinusCreators {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut genre_values = vec!["Todas".to_owned()];
        genre_values.extend(filter_genres().map(|(_, label)| label.to_owned()));
        Ok(vec![
            Filter::Select {
                name: "Ordenar por".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Tipo".to_owned(),
                values: TYPES.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Categoría".to_owned(),
                values: genre_values,
                default: 0,
            },
            Filter::Select {
                name: "NSFW".to_owned(),
                values: NSFW.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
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
        self.search_works(page, &[("orden", "populares".to_owned())])
            .await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::api_url(
            "capitulos_recientes.php",
            &[
                ("contexto", "home".to_owned()),
                ("idiomaInterfaz", LANGUAGE.to_owned()),
            ],
        );
        let result: RecentDto = self.get_json(url, None).await?;
        let base = Self::site_url()?;
        Ok(MangasPage {
            mangas: result
                .items
                .iter()
                .filter(|item| item.is_comic())
                .map(|item| item.to_s_manga(&base))
                .collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let state = SearchState::from_changes(filters);
        let mut params: Vec<(&str, String)> = Vec::new();
        params.push(("orden", value_at(SORTS, state.sort)));
        if !query.trim().is_empty() {
            params.push(("buscar", query.trim().to_owned()));
        }
        if let Some(kind) = option_at(TYPES, state.kind) {
            params.push(("tipo", kind));
        }
        if state.genre > 0 {
            let genres: Vec<(&str, &str)> = filter_genres().collect();
            if let Some((_, genre)) = genres.get(state.genre - 1) {
                params.push(("genero", (*genre).to_owned()));
            }
        }
        params.push(("nsfw", value_at(NSFW, state.nsfw)));
        self.search_works(page, &params).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = manga.url.rsplit('/').next().unwrap_or_default().to_owned();
        let work = self.get_work(&id).await?;
        let base = Self::site_url()?;
        let details = work.to_s_manga(&base);
        let chapters = work.to_s_chapters();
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let trimmed = chapter.url.strip_prefix("/obra/").unwrap_or(&chapter.url);
        let (work_id, number) = trimmed
            .split_once("/capitulo/")
            .ok_or_else(|| SourceError::Other("invalid chapter url".to_owned()))?;
        let url = Self::api_url(
            "obra_detalle.php",
            &[
                ("id", work_id.to_owned()),
                ("capitulo", number.to_owned()),
                ("idioma", LANGUAGE.to_owned()),
            ],
        );
        let reader: ReaderDto = self.get_json(url, Some(Self::chapter_url(chapter))).await?;
        let base = Self::site_url()?;
        Ok(reader.to_pages(&base))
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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
    fn search_urls_keep_the_parameter_order() {
        let params = vec![
            ("limite", "50".to_owned()),
            ("pagina", "1".to_owned()),
            ("idiomaInterfaz", "ES".to_owned()),
            ("orden", "populares".to_owned()),
        ];
        assert_eq!(
            MinusCreators::api_url("buscar.php", &params),
            "https://minuscreators.com/api/buscar.php?limite=50&pagina=1&idiomaInterfaz=ES&orden=populares"
        );
        assert_eq!(
            MinusCreators::api_url("obra_preview.php", &[("id", "zzzz-missing".to_owned())]),
            "https://minuscreators.com/api/obra_preview.php?id=zzzz-missing"
        );
    }

    #[test]
    fn query_components_are_encoded() {
        assert_eq!(encode_query_component("love"), "love");
        assert_eq!(encode_query_component("a b"), "a%20b");
    }

    #[test]
    fn states_pick_filter_values() {
        assert_eq!(option_at(TYPES, 1).as_deref(), Some("comic"));
        assert_eq!(option_at(TYPES, 0), None);
        assert_eq!(value_at(SORTS, 1), "recientes");
        assert_eq!(value_at(SORTS, 9), "recientes");
        assert_eq!(crate::genres::GENRES.len(), 46);
    }
}
