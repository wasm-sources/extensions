mod dto;
mod html;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDateTime, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo, TriState,
};
use ext_common::{Net, Request};
use serde_json::Map;
use tokio::sync::mpsc::Sender;

use crate::dto::{TaoSectChapterDto, TaoSectProjectDto};
use crate::html::{html_text, query_encode, strip_domain, unescape_entities};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://taosect.com";
const API_BASE_PATH: &str = "wp-json/wp/v2";
const SOURCE_ID: i64 = 784_276_282_691_018_699;
const SOURCE_NAME: &str = "Tao Sect";
const ACCEPT_JSON: &str = "application/json";
const PROJECTS_PER_PAGE: i32 = 18;
const LATEST_CHAPTERS_PER_PAGE: i32 = 100;
const DEFAULT_ORDERBY: usize = 3;
const DEFAULT_FIELDS: &str = "title,thumbnail,link";
const PROJECT_NOT_FOUND: &str = "Projeto não encontrado.";
const CHAPTERS_NOT_FOUND: &str = "Capítulos não encontrados.";
const EXCEEDED_VIEW_LIMIT: &str =
    "Limite de visualizações atingido no Google Drive. Tente novamente mais tarde.";
const DRIVE_UNAVAILABLE: &str =
    "O Google Drive está indisponível no momento. Tente novamente mais tarde.";
const GD_SHARING_RATE_LIMIT_EXCEEDED: i32 = 403;
const GD_BACKEND_ERROR: i32 = 500;
const LOCAL_OFFSET_SECONDS: i32 = 7 * 3_600;

const UNKNOWN_STATUS: i32 = 0;
const ONGOING_STATUS: i32 = 1;
const COMPLETED_STATUS: i32 = 2;
const CANCELLED_STATUS: i32 = 5;

const COUNTRIES: [(&str, &str); 3] = [("59", "China"), ("60", "Coréia do Sul"), ("13", "Japão")];
const STATUSES: [(&str, &str); 4] = [
    ("3", "Ativo"),
    ("5", "Cancelado"),
    ("4", "Finalizado"),
    ("6", "One-shot"),
];
const GENRES: [(&str, &str); 29] = [
    ("31", "4Koma"),
    ("24", "Ação"),
    ("84", "Adulto"),
    ("21", "Artes Marciais"),
    ("25", "Aventura"),
    ("26", "Comédia"),
    ("66", "Culinária"),
    ("78", "Doujinshi"),
    ("22", "Drama"),
    ("12", "Ecchi"),
    ("30", "Escolar"),
    ("76", "Esporte"),
    ("23", "Fantasia"),
    ("29", "Harém"),
    ("75", "Histórico"),
    ("83", "Horror"),
    ("18", "Isekai"),
    ("20", "Light Novel"),
    ("61", "Manhua"),
    ("56", "Psicológico"),
    ("7", "Romance"),
    ("27", "Sci-fi"),
    ("28", "Seinen"),
    ("55", "Shoujo"),
    ("54", "Shounen"),
    ("19", "Slice of life"),
    ("17", "Sobrenatural"),
    ("57", "Tragédia"),
    ("62", "Webtoon"),
];
const SORTINGS: [(&str, &str); 4] = [
    ("date", "Data de criação"),
    ("modified", "Data de modificação"),
    ("title", "Título"),
    ("views", "Visualizações"),
];

pub struct TaoSect {
    info: SourceInfo,
    net: Net,
    latest_ids: Mutex<Vec<String>>,
    latest_chapter_page: Mutex<i32>,
}

struct SearchState {
    countries: Vec<TriState>,
    statuses: Vec<TriState>,
    genres: Vec<TriState>,
    sort: usize,
    ascending: bool,
    featured: TriState,
    nsfw: TriState,
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            countries: vec![TriState::Ignore; COUNTRIES.len()],
            statuses: vec![TriState::Ignore; STATUSES.len()],
            genres: vec![TriState::Ignore; GENRES.len()],
            sort: DEFAULT_ORDERBY,
            ascending: false,
            featured: TriState::Ignore,
            nsfw: TriState::Ignore,
        }
    }
}

impl SearchState {
    fn from_changes(changes: &[FilterChange]) -> Self {
        let mut state = Self::default();
        for change in changes {
            match change.position {
                0 => apply_group(&mut state.countries, change),
                1 => apply_group(&mut state.statuses, change),
                2 => apply_group(&mut state.genres, change),
                3 => {
                    if let Some(sort) = change.sort_state {
                        if let Ok(index) = usize::try_from(sort.index)
                            && index < SORTINGS.len()
                        {
                            state.sort = index;
                        }
                        state.ascending = sort.ascending;
                    }
                }
                4 => state.featured = nested_tri(change, state.featured),
                5 => state.nsfw = nested_tri(change, state.nsfw),
                _ => {}
            }
        }
        state
    }

    fn filter_pairs(&self, query: &str) -> Vec<(String, String)> {
        let mut pairs = Vec::new();
        push_group(
            &mut pairs,
            &self.countries,
            &COUNTRIES,
            "paises",
            "paises_exclude",
        );
        push_group(
            &mut pairs,
            &self.statuses,
            &STATUSES,
            "situacao",
            "situacao_exclude",
        );
        push_group(
            &mut pairs,
            &self.genres,
            &GENRES,
            "generos",
            "generos_exclude",
        );
        pairs.push((
            "order".to_owned(),
            if self.ascending { "asc" } else { "desc" }.to_owned(),
        ));
        pairs.push((
            "orderby".to_owned(),
            SORTINGS
                .get(self.sort.min(SORTINGS.len() - 1))
                .unwrap_or(&SORTINGS[0])
                .0
                .to_owned(),
        ));
        if query.is_empty() {
            match self.featured {
                TriState::Include => pairs.push(("destaque".to_owned(), "1".to_owned())),
                TriState::Exclude => pairs.push(("destaque".to_owned(), "0".to_owned())),
                TriState::Ignore => {}
            }
        }
        match self.nsfw {
            TriState::Include => pairs.push(("mais_18".to_owned(), "1".to_owned())),
            TriState::Exclude => pairs.push(("mais_18".to_owned(), "0".to_owned())),
            TriState::Ignore => {}
        }
        pairs
    }
}

fn nested_tri(change: &FilterChange, current: TriState) -> TriState {
    change
        .group_change
        .as_deref()
        .and_then(|inner| inner.tri_state)
        .unwrap_or(current)
}

fn apply_group(states: &mut [TriState], change: &FilterChange) {
    let Some(inner) = change.group_change.as_deref() else {
        return;
    };
    if let Ok(position) = usize::try_from(inner.position)
        && let Some(slot) = states.get_mut(position)
        && let Some(tri) = inner.tri_state
    {
        *slot = tri;
    }
}

fn push_group(
    pairs: &mut Vec<(String, String)>,
    states: &[TriState],
    values: &[(&str, &str)],
    include: &str,
    exclude: &str,
) {
    let mut included = Vec::new();
    let mut excluded = Vec::new();
    let mut first_include = usize::MAX;
    let mut first_exclude = usize::MAX;
    for (index, (state, (id, _))) in states.iter().zip(values).enumerate() {
        match state {
            TriState::Include => {
                first_include = first_include.min(index);
                included.push(*id);
            }
            TriState::Exclude => {
                first_exclude = first_exclude.min(index);
                excluded.push(*id);
            }
            TriState::Ignore => {}
        }
    }
    let excluded_pair = (!excluded.is_empty()).then(|| (exclude.to_owned(), excluded.join(",")));
    let included_pair = (!included.is_empty()).then(|| (include.to_owned(), included.join(",")));
    if first_exclude < first_include {
        pairs.extend(excluded_pair);
        pairs.extend(included_pair);
    } else {
        pairs.extend(included_pair);
        pairs.extend(excluded_pair);
    }
}

fn build_url(path: &str, pairs: &[(String, String)]) -> String {
    let query = pairs
        .iter()
        .map(|(name, value)| format!("{name}={}", query_encode(value)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{BASE_URL}/{path}?{query}")
}

fn parse_status(name: &str) -> i32 {
    match name {
        "Ativos" => ONGOING_STATUS,
        "Finalizados" | "Oneshots" => COMPLETED_STATUS,
        "Cancelados" => CANCELLED_STATUS,
        _ => UNKNOWN_STATUS,
    }
}

fn parse_date(raw: &str) -> i64 {
    let Ok(naive) = NaiveDateTime::parse_from_str(raw.trim(), "%Y-%m-%d %H:%M:%S") else {
        return 0;
    };
    FixedOffset::east_opt(LOCAL_OFFSET_SECONDS)
        .and_then(|zone| zone.from_local_datetime(&naive).single())
        .map_or(0, |when| when.timestamp_millis())
}

fn project_to_manga(project: &TaoSectProjectDto) -> SManga {
    SManga {
        url: strip_domain(project.link.as_deref().unwrap_or_default()),
        title: Some(unescape_entities(
            project
                .title
                .as_ref()
                .map_or("", |title| title.rendered.as_str()),
        )),
        thumbnail_url: project.thumbnail.clone(),
        ..SManga::default()
    }
}

fn chapter_to_schapter(item: &TaoSectChapterDto, project_slug: &str) -> SChapter {
    SChapter {
        url: format!("/leitor-online/projeto/{project_slug}/{}/", item.slug),
        name: item.name.clone(),
        chapter_number: -1.0,
        scanlator: Some(SOURCE_NAME.to_owned()),
        date_upload: parse_date(&item.date),
        memo: Map::new(),
        ..Default::default()
    }
}

fn tri_group(name: &str, values: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: values
            .iter()
            .map(|(_, label)| Filter::TriState {
                name: (*label).to_owned(),
                default: TriState::Ignore,
            })
            .collect(),
    }
}

#[must_use]
pub fn build_filters() -> Vec<Filter> {
    vec![
        tri_group("País", &COUNTRIES),
        tri_group("Status", &STATUSES),
        tri_group("Gêneros", &GENRES),
        Filter::Sort {
            name: "Ordem".to_owned(),
            values: SORTINGS
                .iter()
                .map(|(_, label)| (*label).to_owned())
                .collect(),
            default: Some(SortSelection {
                index: i32::try_from(DEFAULT_ORDERBY).unwrap_or(3),
                ascending: false,
            }),
        },
        Filter::TriState {
            name: "Mostrar destaques".to_owned(),
            default: TriState::Ignore,
        },
        Filter::TriState {
            name: "Mostrar conteúdo +18".to_owned(),
            default: TriState::Ignore,
        },
    ]
}

impl TaoSect {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: "Tao Sect (PT-BR)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            latest_ids: Mutex::new(Vec::new()),
            latest_chapter_page: Mutex::new(1),
        }
    }

    async fn get(&self, url: String) -> Result<ext_common::Response, SourceError> {
        let request = Request::get(url).header("Accept", ACCEPT_JSON);
        self.net.send(request).await?.success()
    }

    fn last_page(response: &ext_common::Response) -> Result<i32, SourceError> {
        response
            .header("x-wp-totalpages")
            .and_then(|value| value.trim().parse::<i32>().ok())
            .ok_or_else(|| SourceError::Other("missing X-WP-TotalPages".to_owned()))
    }

    async fn project_list(&self, url: String, page: i32) -> Result<MangasPage, SourceError> {
        let response = self.get(url).await?;
        let last_page = Self::last_page(&response)?;
        let projects: Vec<TaoSectProjectDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: projects.iter().map(project_to_manga).collect(),
            has_next_page: page < last_page,
        })
    }

    fn project_api_url(slug: &str, fields: &str) -> String {
        build_url(
            &format!("{API_BASE_PATH}/projetos"),
            &[
                ("per_page".to_owned(), "1".to_owned()),
                ("slug".to_owned(), slug.to_owned()),
                ("_fields".to_owned(), fields.to_owned()),
            ],
        )
    }

    async fn fetch_details(&self, manga: &SManga, slug: &str) -> Result<SManga, SourceError> {
        let url = Self::project_api_url(slug, "title,informacoes,content,thumbnail,link");
        let response = self.get(url).await?;
        let projects: Vec<TaoSectProjectDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let project = projects
            .first()
            .ok_or_else(|| SourceError::Other(PROJECT_NOT_FOUND.to_owned()))?;
        let info = project
            .informacoes
            .as_ref()
            .ok_or_else(|| SourceError::Other(PROJECT_NOT_FOUND.to_owned()))?;
        let status = info
            .status
            .as_ref()
            .ok_or_else(|| SourceError::Other(PROJECT_NOT_FOUND.to_owned()))?;
        let content = project
            .content
            .as_ref()
            .ok_or_else(|| SourceError::Other(PROJECT_NOT_FOUND.to_owned()))?;
        let mut details = manga.clone();
        details.title = Some(unescape_entities(
            project
                .title
                .as_ref()
                .map_or("", |title| title.rendered.as_str()),
        ));
        details.author = Some(info.script.clone());
        details.artist = Some(info.art.clone());
        details.genre = Some(
            info.genres
                .iter()
                .map(|genre| genre.name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        );
        details.status = parse_status(&status.name);
        let mut description = html_text(&content.rendered);
        description.push_str("\n\nTítulo original: ");
        description.push_str(&info.original_title);
        description.push_str("\nSerialização: ");
        description.push_str(&info.serialization);
        details.alt_titles = vec![info.original_title.clone()];
        details.extra_info = vec![ext_common::api::ExtraInfo {
            label: "Serialização".to_owned(),
            value: info.serialization.clone(),
        }];
        details.description = Some(description);
        details.thumbnail_url.clone_from(&project.thumbnail);
        details.initialized = true;
        Ok(details)
    }

    async fn fetch_chapters(&self, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let url = build_url(
            &format!("{API_BASE_PATH}/capitulos"),
            &[
                ("projeto".to_owned(), slug.to_owned()),
                ("per_page".to_owned(), "1000".to_owned()),
                ("order".to_owned(), "desc".to_owned()),
                ("orderby".to_owned(), "sequencia".to_owned()),
                (
                    "_fields".to_owned(),
                    "nome_capitulo,post_id,slug,data_insercao".to_owned(),
                ),
            ],
        );
        let response = self.get(url).await?;
        let items: Vec<TaoSectChapterDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let Some(first) = items.first() else {
            return Err(SourceError::Other(CHAPTERS_NOT_FOUND.to_owned()));
        };
        if let Some(project_id) = first.project_id.as_deref() {
            self.count_project_view(project_id, None).await;
        }
        Ok(items
            .iter()
            .map(|item| chapter_to_schapter(item, slug))
            .collect())
    }

    async fn count_project_view(&self, project_id: &str, chapter_id: Option<&str>) {
        let mut body = format!(
            "action=update_views_v2&projeto={}",
            query_encode(project_id)
        );
        if let Some(chapter_id) = chapter_id {
            body.push_str("&capitulo=");
            body.push_str(&query_encode(chapter_id));
        }
        let request = Request::post(
            format!("{BASE_URL}/wp-admin/admin-ajax.php"),
            body.into_bytes(),
        )
        .header("X-Requested-With", "XMLHttpRequest");
        let _response = self.net.send(request).await;
    }
}

#[async_trait]
impl Source for TaoSect {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters())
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
        let url = build_url(
            &format!("{API_BASE_PATH}/projetos"),
            &[
                ("order".to_owned(), "desc".to_owned()),
                ("orderby".to_owned(), "views".to_owned()),
                ("page".to_owned(), page.to_string()),
                ("per_page".to_owned(), PROJECTS_PER_PAGE.to_string()),
                ("_fields".to_owned(), DEFAULT_FIELDS.to_owned()),
            ],
        );
        self.project_list(url, page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        if page == 1 {
            self.reset_latest();
        }
        let (project_ids, has_next_page) = self.latest_project_ids().await?;
        if project_ids.is_empty() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        if let Ok(mut ids) = self.latest_ids.lock() {
            ids.extend(project_ids.iter().cloned());
        }
        let url = build_url(
            &format!("{API_BASE_PATH}/projetos"),
            &[
                ("include".to_owned(), project_ids.join(",")),
                ("per_page".to_owned(), project_ids.len().to_string()),
                ("orderby".to_owned(), "include".to_owned()),
                ("_fields".to_owned(), DEFAULT_FIELDS.to_owned()),
            ],
        );
        let response = self.get(url).await?;
        let projects: Vec<TaoSectProjectDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: projects.iter().map(project_to_manga).collect(),
            has_next_page,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let state = SearchState::from_changes(filters);
        let mut pairs = vec![
            ("page".to_owned(), page.to_string()),
            ("per_page".to_owned(), PROJECTS_PER_PAGE.to_string()),
            ("_fields".to_owned(), DEFAULT_FIELDS.to_owned()),
        ];
        if !query.is_empty() {
            pairs.push(("search".to_owned(), query.to_owned()));
        }
        pairs.extend(state.filter_pairs(query));
        let url = build_url(&format!("{API_BASE_PATH}/projetos"), &pairs);
        self.project_list(url, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga
            .url
            .rsplit("/projeto/")
            .next()
            .map_or(manga.url.as_str(), |rest| rest)
            .split('/')
            .next()
            .unwrap_or_default()
            .to_owned();
        let updated = if fetch_details {
            self.fetch_details(&manga, &slug).await?
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            self.fetch_chapters(&slug).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters,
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
        let project_slug = chapter
            .url
            .rsplit("/projeto/")
            .next()
            .map_or(chapter.url.as_str(), |rest| rest)
            .split('/')
            .next()
            .unwrap_or_default();
        let chapter_slug = chapter
            .url
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or_default();
        let url = build_url(
            &format!("{API_BASE_PATH}/capitulos/{project_slug}/{chapter_slug}"),
            &[(
                "_fields".to_owned(),
                "id_capitulo,paginas,post_id".to_owned(),
            )],
        );
        let response = self.get(url).await?;
        let result: TaoSectChapterDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        if result.pages.is_empty() {
            return Ok(Vec::new());
        }
        let chapter_url = format!("{BASE_URL}/leitor-online/projeto/{project_slug}/{chapter_slug}");
        let pages: Vec<Page> = result
            .pages
            .iter()
            .enumerate()
            .map(|(index, page_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: chapter_url.clone(),
                image_url: Some(page_url.clone()),
                music_key: None,
            })
            .collect();
        self.count_project_view(
            result.project_id.as_deref().unwrap_or_default(),
            Some(&result.id),
        )
        .await;
        let first = pages
            .first()
            .ok_or_else(|| SourceError::Other("missing first page".to_owned()))?;
        self.check_drive_limit(first).await?;
        Ok(pages)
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
        let request = Request::get(&url).header("Referer", page.url.clone());
        let fetched = self.net.send(request).await?.success()?.into_fetched();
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

impl TaoSect {
    fn reset_latest(&self) {
        if let Ok(mut ids) = self.latest_ids.lock() {
            ids.clear();
        }
        if let Ok(mut page) = self.latest_chapter_page.lock() {
            *page = 1;
        }
    }

    async fn latest_project_ids(&self) -> Result<(Vec<String>, bool), SourceError> {
        loop {
            let page = self.latest_chapter_page.lock().map_or(1, |page| *page);
            let url = build_url(
                &format!("{API_BASE_PATH}/capitulos"),
                &[
                    ("order".to_owned(), "desc".to_owned()),
                    ("orderby".to_owned(), "date".to_owned()),
                    ("page".to_owned(), page.to_string()),
                    ("per_page".to_owned(), LATEST_CHAPTERS_PER_PAGE.to_string()),
                    ("_fields".to_owned(), "post_id".to_owned()),
                ],
            );
            let response = self.get(url).await?;
            let last_page = Self::last_page(&response)?;
            let items: Vec<TaoSectChapterDto> = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            if let Ok(mut next) = self.latest_chapter_page.lock() {
                *next = page + 1;
            }
            let has_next_page = page < last_page;
            let known = self
                .latest_ids
                .lock()
                .map_or_else(|_| Vec::new(), |ids| ids.clone());
            let mut ids: Vec<String> = Vec::new();
            for item in &items {
                if let Some(project_id) = item.project_id.as_deref()
                    && !known.iter().any(|known| known == project_id)
                    && !ids.iter().any(|existing| existing == project_id)
                {
                    ids.push(project_id.to_owned());
                }
            }
            if !ids.is_empty() || !has_next_page {
                return Ok((ids, has_next_page));
            }
        }
    }

    async fn check_drive_limit(&self, first: &Page) -> Result<(), SourceError> {
        let Some(url) = first.image_url.as_deref().filter(|url| !url.is_empty()) else {
            return Ok(());
        };
        let request = Request::get(url).header("Referer", first.url.clone());
        let (is_valid, code) = match self.net.send(request).await {
            Ok(response) => {
                let is_html = response
                    .header("content-type")
                    .is_some_and(|value| value.contains("text/html"));
                (
                    !is_html && (200..300).contains(&response.code),
                    i32::from(response.code),
                )
            }
            Err(_) => (false, GD_BACKEND_ERROR),
        };
        let (is_valid, code): (bool, i32) = (is_valid, code);
        if is_valid {
            return Ok(());
        }
        let message = if code == GD_SHARING_RATE_LIMIT_EXCEEDED {
            EXCEEDED_VIEW_LIMIT
        } else {
            DRIVE_UNAVAILABLE
        };
        Err(SourceError::Other(message.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_use_the_local_offset() {
        assert_eq!(parse_date("2026-01-01 00:00:00"), 1_767_200_400_000);
        assert_eq!(parse_date("not a date"), 0);
    }

    #[test]
    fn status_names_map_to_the_shared_codes() {
        assert_eq!(parse_status("Ativos"), ONGOING_STATUS);
        assert_eq!(parse_status("Finalizados"), COMPLETED_STATUS);
        assert_eq!(parse_status("Oneshots"), COMPLETED_STATUS);
        assert_eq!(parse_status("Cancelados"), CANCELLED_STATUS);
        assert_eq!(parse_status("Outro"), UNKNOWN_STATUS);
    }

    #[test]
    fn default_search_pairs_are_order_then_orderby() {
        let state = SearchState::default();
        assert_eq!(
            state.filter_pairs(""),
            vec![
                ("order".to_owned(), "desc".to_owned()),
                ("orderby".to_owned(), "views".to_owned())
            ]
        );
    }

    #[test]
    fn included_groups_join_their_ids() {
        let state = SearchState {
            countries: vec![TriState::Include, TriState::Ignore, TriState::Include],
            ..SearchState::default()
        };
        let pairs = state.filter_pairs("");
        assert_eq!(
            *pairs.first().unwrap(),
            ("paises".to_owned(), "59,13".to_owned())
        );
    }

    #[test]
    fn excluded_groups_come_first_when_they_appear_first() {
        let state = SearchState {
            statuses: vec![
                TriState::Ignore,
                TriState::Exclude,
                TriState::Include,
                TriState::Ignore,
            ],
            ..SearchState::default()
        };
        let pairs = state.filter_pairs("");
        assert_eq!(
            *pairs.first().unwrap(),
            ("situacao_exclude".to_owned(), "5".to_owned())
        );
        assert_eq!(
            *pairs.get(1).unwrap(),
            ("situacao".to_owned(), "4".to_owned())
        );
    }

    #[test]
    fn featured_only_applies_without_a_query() {
        let state = SearchState {
            featured: TriState::Include,
            ..SearchState::default()
        };
        assert!(
            state
                .filter_pairs("")
                .iter()
                .any(|(name, _)| name == "destaque")
        );
        assert!(
            !state
                .filter_pairs("love")
                .iter()
                .any(|(name, _)| name == "destaque")
        );
    }

    #[test]
    fn urls_keep_the_parameter_order() {
        let url = build_url(
            &format!("{API_BASE_PATH}/projetos"),
            &[
                ("page".to_owned(), "1".to_owned()),
                ("per_page".to_owned(), "18".to_owned()),
                ("_fields".to_owned(), DEFAULT_FIELDS.to_owned()),
            ],
        );
        assert_eq!(
            url,
            "https://taosect.com/wp-json/wp/v2/projetos?page=1&per_page=18&_fields=title%2Cthumbnail%2Clink"
        );
    }
}
