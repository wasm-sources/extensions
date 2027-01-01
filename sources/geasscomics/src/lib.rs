#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;

use crate::dto::{ApiResponse, ChapterPagesDto, WorkDto, WorkListDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://geasscomics.xyz";
const API_URL: &str = "https://api.geasscomics.xyz";
const SOURCE_ID: i64 = 7_839_519_253_265_657_488;
const PAGE_LIMIT: i32 = 24;
const PREF_ADULT_KEY: &str = "pref_adult_content";

const SORTS: &[(&str, &str)] = &[
    ("Lançamentos recentes", "recent"),
    ("Melhor avaliados", "rating"),
    ("Ordem alfabética", "title"),
];

const TYPES: &[(&str, Option<&str>)] = &[
    ("Todos", None),
    ("Manhwa", Some("manhwa")),
    ("Mangá", Some("manga")),
    ("Manhua", Some("manhua")),
];

const STATUSES: &[(&str, Option<&str>)] = &[
    ("Todos", None),
    ("Em lançamento", Some("ongoing")),
    ("Concluído", Some("completed")),
    ("Em hiato", Some("hiatus")),
];

pub struct Geasscomics {
    info: SourceInfo,
    net: Net,
    show_nsfw: Mutex<bool>,
}

impl Geasscomics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Geass Comics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Geass Comics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            show_nsfw: Mutex::new(false),
        }
    }

    fn show_nsfw(&self) -> bool {
        self.show_nsfw.lock().is_ok_and(|show| *show)
    }

    fn works_url(&self, page: i32, extra: &[(&str, String)]) -> String {
        let mut pairs: Vec<(&str, String)> = vec![
            ("page", page.to_string()),
            ("limit", PAGE_LIMIT.to_string()),
        ];
        if !self.show_nsfw() {
            pairs.push(("safe", "true".to_owned()));
        }
        pairs.extend(extra.iter().cloned());
        api_url("works", &pairs)
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_works(
        &self,
        page: i32,
        extra: &[(&str, String)],
    ) -> Result<MangasPage, SourceError> {
        let result: ApiResponse<WorkListDto> = self.get_json(self.works_url(page, extra)).await?;
        Ok(MangasPage {
            mangas: result.data.items.iter().map(WorkDto::to_s_manga).collect(),
            has_next_page: result.data.has_next_page(),
        })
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

fn api_url(script: &str, pairs: &[(&str, String)]) -> String {
    let mut url = format!("{API_URL}/api/{script}");
    for (index, (key, value)) in pairs.iter().enumerate() {
        url.push(if index == 0 { '?' } else { '&' });
        url.push_str(&encode_query_component(key));
        url.push('=');
        url.push_str(&encode_query_component(value));
    }
    url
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

fn sort_value(index: usize) -> (&'static str, bool) {
    SORTS
        .get(index.min(SORTS.len().saturating_sub(1)))
        .map_or(("recent", false), |(_, value)| (*value, false))
}

fn option_at(table: &[(&str, Option<&str>)], state: usize) -> Option<String> {
    table
        .get(state)
        .and_then(|(_, value)| *value)
        .map(str::to_owned)
}

fn chapter_slug_and_number(chapter: &SChapter) -> Result<(String, String), SourceError> {
    let segments: Vec<&str> = chapter.url.split('/').collect();
    let manga_slug = segments
        .get(3)
        .ok_or_else(|| SourceError::Other("invalid chapter url".to_owned()))?;
    let number = segments
        .get(4)
        .ok_or_else(|| SourceError::Other("invalid chapter url".to_owned()))?;
    Ok(((*manga_slug).to_owned(), (*number).to_owned()))
}

#[async_trait]
impl Source for Geasscomics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Sort {
                name: "Ordenar por".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: Some(SortSelection {
                    index: 0,
                    ascending: false,
                }),
            },
            Filter::Select {
                name: "Tipo".to_owned(),
                values: TYPES.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Toque em 'Redefinir' para carregar os filtros".to_owned(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::SwitchPreference {
            key: Some(PREF_ADULT_KEY.to_owned()),
            title: Some("Exibir conteúdo adulto".to_owned()),
            summary: Some("Habilita a visualização de mangás Hentai nas listas.".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.show_nsfw()),
            default: false,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(show) = value
            && let Ok(mut current) = self.show_nsfw.lock()
        {
            *current = show;
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_works(page, &[("sortBy", "rating".to_owned())])
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_works(page, &[("sortBy", "recent".to_owned())])
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut sort = SortSelection {
            index: 0,
            ascending: false,
        };
        let mut kind = 0usize;
        let mut status = 0usize;
        for change in filters {
            match change.position {
                0 => {
                    if let Some(selection) = change.sort_state {
                        sort = selection;
                    }
                }
                1 => {
                    if let Some(state) = change
                        .select_state
                        .and_then(|value| usize::try_from(value).ok())
                    {
                        kind = state;
                    }
                }
                2 => {
                    if let Some(state) = change
                        .select_state
                        .and_then(|value| usize::try_from(value).ok())
                    {
                        status = state;
                    }
                }
                _ => {}
            }
        }
        let index = usize::try_from(sort.index).unwrap_or(0);
        let (sort_by, _) = sort_value(index);
        let mut params: Vec<(&str, String)> = Vec::new();
        if !query.trim().is_empty() {
            params.push(("q", query.to_owned()));
        }
        params.push(("sortBy", sort_by.to_owned()));
        params.push((
            "sortDir",
            if sort.ascending { "asc" } else { "desc" }.to_owned(),
        ));
        if let Some(kind) = option_at(TYPES, kind) {
            params.push(("types", kind));
        }
        if let Some(status) = option_at(STATUSES, status) {
            params.push(("status", status));
        }
        self.fetch_works(page, &params).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga.url.strip_prefix("/manga/").unwrap_or(&manga.url);
        let response: ApiResponse<WorkDto> =
            self.get_json(format!("{API_URL}/api/works/{slug}")).await?;
        let work = response.data;
        let chapters = work
            .chapters
            .iter()
            .map(|chapter| chapter.to_s_chapter(slug))
            .collect();
        let mut details = work.to_s_manga();
        details.initialized = true;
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
        let manga_url = manga.map(|manga| {
            format!(
                "{BASE_URL}/work/{}",
                manga.url.strip_prefix("/manga/").unwrap_or(&manga.url)
            )
        });
        let mut chapter_urls = Vec::new();
        for chapter in chapters {
            let (manga_slug, number) = chapter_slug_and_number(chapter)?;
            chapter_urls.push(Some(format!("{BASE_URL}/read/{manga_slug}/{number}")));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (manga_slug, number) = chapter_slug_and_number(chapter)?;
        let response: ApiResponse<ChapterPagesDto> = self
            .get_json(format!(
                "{API_URL}/api/works/{manga_slug}/chapters/{number}"
            ))
            .await?;
        Ok(response
            .data
            .pages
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
    fn work_urls_keep_the_parameter_order() {
        assert_eq!(
            api_url(
                "works",
                &[
                    ("page", "1".to_owned()),
                    ("limit", "24".to_owned()),
                    ("safe", "true".to_owned()),
                    ("sortBy", "rating".to_owned()),
                ]
            ),
            "https://api.geasscomics.xyz/api/works?page=1&limit=24&safe=true&sortBy=rating"
        );
    }

    #[test]
    fn search_parameters_follow_the_base_query() {
        let extra = [
            ("q", "love".to_owned()),
            ("sortBy", "recent".to_owned()),
            ("sortDir", "desc".to_owned()),
        ];
        assert_eq!(
            api_url(
                "works",
                &[
                    ("page", "1".to_owned()),
                    ("limit", "24".to_owned()),
                    ("safe", "true".to_owned()),
                    ("q", "love".to_owned()),
                    ("sortBy", "recent".to_owned()),
                    ("sortDir", "desc".to_owned()),
                ]
            ),
            "https://api.geasscomics.xyz/api/works?page=1&limit=24&safe=true&q=love&sortBy=recent&sortDir=desc"
        );
        assert_eq!(extra.len(), 3);
    }

    #[test]
    fn chapter_urls_split_into_slug_and_number() {
        let chapter = SChapter {
            url: "/chapter/b8fd3be7/academia-da-transcendencia/199".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            chapter_slug_and_number(&chapter).unwrap(),
            ("academia-da-transcendencia".to_owned(), "199".to_owned())
        );
    }

    #[test]
    fn sort_states_map_to_the_site_values() {
        assert_eq!(sort_value(0).0, "recent");
        assert_eq!(sort_value(1).0, "rating");
        assert_eq!(sort_value(2).0, "title");
        assert_eq!(sort_value(9).0, "title");
    }
}
