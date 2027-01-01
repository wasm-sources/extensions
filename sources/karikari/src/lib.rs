#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;
mod nextjs;

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://karikari.app";
const API_URL: &str = "https://mlkrbaaowgpamvpxiqrw.supabase.co/rest/v1";
const API_KEY: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJpc3MiOiJzdXBhYmFzZSIsInJlZiI6Im1sa3JiYWFvd2dwYW12cHhpcXJ3Iiwicm9sZSI6ImFub24iLCJpYXQiOjE3NzY3MzAzMDgsImV4cCI6MjA5MjMwNjMwOH0.AY77uVkjUYCh51o9T3DyXz1v-02sN2Kp3bRcur_JVjY";
const SOURCE_ID: i64 = 7_314_811_139_529_752_687;
const PAGE_SIZE: i32 = 24;
const POPULAR_ORDER: &str = "visualizacoes.desc";
const LATEST_ORDER: &str = "atualizado_em.desc.nullslast";
const LOGIN_REQUIRED: &str = "Log in to the site in WebView to read this chapter: +18 works need an account that confirmed its age, and paid chapters must be unlocked";

const SORTS: [(&str, &str); 3] = [
    ("Mais vistas", "visualizacoes.desc"),
    ("Atualizadas recentemente", "atualizado_em.desc.nullslast"),
    ("Mais recentes", "created_at.desc"),
];

const GENRES: [(&str, Option<&str>); 25] = [
    ("Todos", None),
    ("Ação", Some("27d39dba-cbd1-4a0b-a9f5-ad66464aa688")),
    ("Animais", Some("6c73752a-65ce-404d-b72a-0b6734f854ea")),
    ("Aventura", Some("dd486673-dfaa-458e-8f6e-05f79e58b4f0")),
    ("BL", Some("923fc739-a4da-4d12-b6c4-fa94b88b9336")),
    ("Comédia", Some("5f28faaa-8f1e-4950-ae6f-f66bed07b94c")),
    ("Drama", Some("d700ef6d-b39d-4a5c-b070-8e512bc663a3")),
    ("Esportes", Some("6f6d7546-6f67-4879-aa8e-6d8a100f73c9")),
    ("Fantasia", Some("7b2724bb-f9dc-4b32-ae65-44bef994166f")),
    (
        "Fantasia Sombria",
        Some("06c81deb-02c8-4962-9f8c-94e8a9cf77fd"),
    ),
    (
        "Ficção científica",
        Some("6067793d-ffe2-45d2-909c-04143005daee"),
    ),
    ("GL", Some("9d2bbc16-4508-4761-bbc4-f976c743a141")),
    ("Histórico", Some("b4f6aec9-c768-4823-8693-b3881c25b334")),
    ("Jogos", Some("834cdc1a-f908-44c3-b78a-ffcf8912c081")),
    ("LGBTQIA+", Some("ca0c96e3-ff11-46c9-adfb-2d9c8aea4f36")),
    ("Mistério", Some("40dd4f88-7636-4a16-b6ad-a3f716c05fa2")),
    ("Romance", Some("f5a6c6e2-e0a4-4134-b147-39e3a27ef91b")),
    (
        "Slice of Life",
        Some("a64d0065-435b-423e-bec3-c423153d6e2a"),
    ),
    ("Sobrenatural", Some("9c5fa1c3-97fa-471d-86cd-b70cb5d493a2")),
    ("Super-herói", Some("809efb81-cead-42f9-9d9b-78431198ab86")),
    ("Suspense", Some("14ba772c-dcca-48ec-81da-2663172bbde8")),
    ("Terror", Some("745ea922-bb49-424a-b3d1-d51568d81f7e")),
    (
        "Vida cotidiana",
        Some("2c4f3544-ed2f-4063-9803-b60f803ee567"),
    ),
    ("Vingança", Some("3788f1d8-3509-4565-be3f-a531e5d95480")),
    ("Zumbis", Some("75d4fe7a-ce88-4c65-a588-c1d7a087b49d")),
];

const STATUSES: [(&str, &[&str]); 4] = [
    ("Em produção", &["Em produção"]),
    ("Finalizado", &["Finalizado"]),
    ("Hiato", &["Hiato"]),
    ("Cancelado", &["Cancelado"]),
];

const AGE_RATINGS: [(&str, &[&str]); 5] = [
    ("Livre", &["L", "6"]),
    ("10+", &["10"]),
    ("12+", &["12", "14"]),
    ("16+", &["16"]),
    ("+18", &["18+"]),
];

const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const CANCELLED: i32 = 5;
const ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkDto {
    slug: String,
    titulo: String,
    #[serde(rename = "capa_vertical_path")]
    capa_vertical_path: Option<String>,
}

impl WorkDto {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/obra/{}", self.slug),
            title: Some(self.titulo.clone()),
            thumbnail_url: self.capa_vertical_path.clone(),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkPageDto {
    obra: WorkDetailsDto,
    capitulos: Vec<ChapterDto>,
    capitulos_precos: HashMap<String, i32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkDetailsDto {
    slug: String,
    titulo: String,
    #[serde(rename = "titulo_en")]
    titulo_en: Option<String>,
    descricao: Option<String>,
    status: Option<String>,
    #[serde(rename = "capa_vertical_path")]
    capa_vertical_path: Option<String>,
    idioma: Option<String>,
    #[serde(rename = "genero_principal")]
    genero_principal: Option<GenreDto>,
    #[serde(rename = "genero_secundario")]
    genero_secundario: Option<GenreDto>,
    usuarios: Option<AuthorDto>,
}

#[derive(Deserialize)]
struct GenreDto {
    nome: String,
}

#[derive(Deserialize)]
struct AuthorDto {
    nome: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterDto {
    id: String,
    slug: String,
    titulo: Option<String>,
    idioma: Option<String>,
    #[serde(rename = "apenas_membros")]
    apenas_membros: Option<bool>,
    #[serde(rename = "exclusivo_apoia_campanha_id")]
    exclusivo_apoia_campanha_id: Option<String>,
    #[serde(rename = "publicacao_agendada")]
    publicacao_agendada: Option<bool>,
    #[serde(rename = "data_de_lancamento")]
    data_de_lancamento: Option<String>,
    #[serde(rename = "created_at")]
    created_at: Option<String>,
}

impl ChapterDto {
    fn language(&self) -> &str {
        self.idioma.as_deref().unwrap_or("pt")
    }

    fn is_for_supporters(&self) -> bool {
        self.apenas_membros == Some(true) || self.exclusivo_apoia_campanha_id.is_some()
    }

    fn is_scheduled_after(&self, time: i64) -> bool {
        self.publicacao_agendada == Some(true)
            && parse_instant(self.data_de_lancamento.as_deref()) > time
    }

    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "SChapter.chapter_number is f32 (ADR-010)"
    )]
    fn to_schapter(&self, number: i32, locked: bool) -> SChapter {
        let mut parts = vec![format!("Capítulo {number}")];
        if let Some(title) = self
            .titulo
            .as_deref()
            .filter(|title| !title.trim().is_empty())
        {
            parts.push(title.to_owned());
        }
        let name = format!("{}{}", if locked { "🔒 " } else { "" }, parts.join(": "));
        SChapter {
            url: format!("/ler/{}", self.slug),
            name,
            content_access: if locked {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            chapter_number: number as f32,
            scanlator: None,
            date_upload: parse_instant(
                self.data_de_lancamento
                    .as_deref()
                    .or(self.created_at.as_deref()),
            ),
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }
}

impl WorkPageDto {
    fn to_schapter_list(&self, now: i64) -> Vec<SChapter> {
        let bilingual = self.obra.idioma.as_deref() == Some("pt_en")
            && self
                .capitulos
                .iter()
                .any(|chapter| chapter.language() == "pt")
            && self
                .capitulos
                .iter()
                .any(|chapter| chapter.language() == "en");
        let mut chapters: Vec<SChapter> = self
            .capitulos
            .iter()
            .enumerate()
            .filter(|(_, chapter)| {
                (!bilingual || chapter.language() == "pt") && !chapter.is_scheduled_after(now)
            })
            .map(|(index, chapter)| {
                let number = i32::try_from(index).unwrap_or(i32::MAX) + 1;
                let locked = chapter.is_for_supporters()
                    || self.capitulos_precos.get(&chapter.id).copied().unwrap_or(0) > 0;
                chapter.to_schapter(number, locked)
            })
            .collect();
        chapters.reverse();
        chapters
    }
}

impl WorkDetailsDto {
    fn to_smanga(&self) -> SManga {
        let alt_titles: Vec<String> = self.titulo_en.iter().cloned().collect();
        let mut genre: Vec<String> = Vec::new();
        if let Some(genre_dto) = &self.genero_principal {
            genre.push(genre_dto.nome.clone());
        }
        if let Some(genre_dto) = &self.genero_secundario {
            genre.push(genre_dto.nome.clone());
        }
        SManga {
            url: format!("/obra/{}", self.slug),
            title: Some(self.titulo.clone()),
            thumbnail_url: self.capa_vertical_path.clone(),
            author: self.usuarios.as_ref().map(|author| author.nome.clone()),
            description: markdown::description(self.descricao.as_deref(), &alt_titles),
            alt_titles,
            genre: (!genre.is_empty()).then(|| genre.join(", ")),
            status: parse_status(self.status.as_deref()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct ReaderDto {
    capitulo: ReaderChapterDto,
}

#[derive(Deserialize)]
struct ReaderChapterDto {
    #[serde(rename = "capitulos_paginas")]
    capitulos_paginas: Vec<PageDto>,
}

#[derive(Deserialize)]
struct PageDto {
    ordem: i32,
    #[serde(rename = "imagem_path")]
    imagem_path: String,
}

pub struct KariKari {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl KariKari {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "KariKari".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("KariKari ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn get(&self, url: &str, api: bool) -> Result<Response, SourceError> {
        let mut request = Request::get(url);
        if api {
            request = request
                .header("apikey", API_KEY)
                .header("Authorization", format!("Bearer {API_KEY}"))
                .header("Accept", "application/json");
        }
        self.net.send(request).await?.success()
    }

    async fn get_html(&self, url: &str) -> Result<String, SourceError> {
        Ok(self.get(url, false).await?.text())
    }

    fn works_url(
        page: i32,
        order: &str,
        query: &str,
        pairs: &[(&'static str, String)],
    ) -> Result<Url, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/obras"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut query_pairs = url.query_pairs_mut();
            query_pairs.append_pair("select", "slug,titulo,capa_vertical_path");
            query_pairs.append_pair("publico", "eq.true");
            query_pairs.append_pair("nao_listado", "eq.false");
            query_pairs.append_pair("tipo", "eq.webcomic");
            if !query.trim().is_empty() {
                query_pairs.append_pair("titulo", &format!("ilike.*{}*", query.trim()));
            }
            for (key, value) in pairs {
                query_pairs.append_pair(key, value);
            }
            query_pairs.append_pair("order", &format!("{order},id"));
            query_pairs.append_pair("offset", &((page - 1) * PAGE_SIZE).to_string());
            query_pairs.append_pair("limit", &PAGE_SIZE.to_string());
        }
        Ok(url)
    }

    async fn fetch_works(
        &self,
        page: i32,
        order: &str,
        query: &str,
        pairs: &[(&'static str, String)],
    ) -> Result<MangasPage, SourceError> {
        let url = Self::works_url(page, order, query, pairs)?;
        let response = self.get(url.as_str(), true).await?;
        let works: Vec<WorkDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let has_next_page = works.len() == usize::try_from(PAGE_SIZE).unwrap_or(0);
        Ok(MangasPage {
            mangas: works.iter().map(WorkDto::to_smanga).collect(),
            has_next_page,
        })
    }

    async fn fetch_work_page(&self, path: &str) -> Result<WorkPageDto, SourceError> {
        let html = self.get_html(&format!("{BASE_URL}{path}")).await?;
        let value = nextjs::extract(&html, &|value: &Value| {
            value.get("obra").is_some()
                && value.get("capitulos").is_some_and(Value::is_array)
                && value.get("capitulosPrecos").is_some()
        })
        .ok_or_else(|| SourceError::Other("missing work data".to_owned()))?;
        serde_json::from_value(value).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_reader(&self, path: &str) -> Result<Vec<Page>, SourceError> {
        let html = self.get_html(&format!("{BASE_URL}{path}")).await?;
        let value = nextjs::extract(&html, &|value: &Value| {
            value
                .get("capitulo")
                .and_then(Value::as_object)
                .is_some_and(|chapter| chapter.contains_key("capitulos_paginas"))
        });
        let pages = match value {
            Some(value) => {
                serde_json::from_value::<ReaderDto>(value)
                    .map_err(|error| SourceError::Other(error.to_string()))?
                    .capitulo
                    .capitulos_paginas
            }
            None => Vec::new(),
        };
        if pages.is_empty() {
            return Err(SourceError::Other(LOGIN_REQUIRED.to_owned()));
        }
        let mut pages = pages;
        pages.sort_by_key(|page| page.ordem);
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.imagem_path),
                music_key: None,
            })
            .collect())
    }

    fn build_filters() -> Vec<Filter> {
        vec![
            Filter::Select {
                name: "Ordem".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Gênero".to_owned(),
                values: GENRES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Group {
                name: "Situação".to_owned(),
                filters: STATUSES
                    .iter()
                    .map(|(label, _)| Filter::CheckBox {
                        name: (*label).to_owned(),
                        default: false,
                    })
                    .collect(),
            },
            Filter::Group {
                name: "Faixa etária".to_owned(),
                filters: AGE_RATINGS
                    .iter()
                    .map(|(label, _)| Filter::CheckBox {
                        name: (*label).to_owned(),
                        default: false,
                    })
                    .collect(),
            },
        ]
    }
}

fn selected(changes: &[FilterChange], position: i32) -> Option<usize> {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

fn group_values(changes: &[FilterChange], position: i32, options: &[&[&str]]) -> Option<String> {
    let mut checked = vec![false; options.len()];
    for change in changes.iter().filter(|change| change.position == position) {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        let Some(state) = inner.check_box_state else {
            continue;
        };
        if let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = checked.get_mut(index)
        {
            *slot = state;
        }
    }
    let values: Vec<&str> = options
        .iter()
        .zip(checked)
        .filter_map(|(values, on)| on.then_some(*values))
        .flatten()
        .copied()
        .collect();
    if values.is_empty() {
        return None;
    }
    let quoted: Vec<String> = values.iter().map(|value| format!("\"{value}\"")).collect();
    Some(format!("in.({})", quoted.join(",")))
}

fn url_pairs(changes: &[FilterChange]) -> Vec<(&'static str, String)> {
    let mut pairs = Vec::new();
    if let Some(state) = selected(changes, 1)
        && let Some((_, Some(id))) = GENRES.get(state)
    {
        pairs.push((
            "or",
            format!("(genero_principal_id.eq.{id},genero_secundario_id.eq.{id})"),
        ));
    }
    let status_options: Vec<&[&str]> = STATUSES.iter().map(|(_, values)| *values).collect();
    if let Some(status) = group_values(changes, 2, &status_options) {
        pairs.push(("status", status));
    }
    let age_options: Vec<&[&str]> = AGE_RATINGS.iter().map(|(_, values)| *values).collect();
    if let Some(age) = group_values(changes, 3, &age_options) {
        pairs.push(("classificacao_etaria", age));
    }
    pairs
}

fn parse_status(status: Option<&str>) -> i32 {
    match status {
        Some("Em produção") => ONGOING,
        Some("Finalizado") => COMPLETED,
        Some("Hiato") => ON_HIATUS,
        Some("Cancelado") => CANCELLED,
        _ => 0,
    }
}

fn parse_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
        .map_or(0, |date| date.timestamp_millis())
}

#[async_trait]
impl Source for KariKari {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Self::build_filters())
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
        self.fetch_works(page, POPULAR_ORDER, "", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_works(page, LATEST_ORDER, "", &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let order = selected(filters, 0)
            .and_then(|state| SORTS.get(state))
            .map_or(POPULAR_ORDER, |(_, order)| *order);
        let pairs = url_pairs(filters);
        self.fetch_works(page, order, query, &pairs).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let work = self.fetch_work_page(&manga.url).await?;
        let chapters = work.to_schapter_list((self.now)());
        Ok(MangaUpdate {
            manga: work.obra.to_smanga(),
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
        self.fetch_reader(&chapter.url).await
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
        let fetched = self.get(&url, false).await?.into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url, false).await?.into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chapter(id: &str, slug: &str, language: &str, scheduled: bool) -> ChapterDto {
        ChapterDto {
            id: id.to_owned(),
            slug: slug.to_owned(),
            titulo: None,
            idioma: Some(language.to_owned()),
            apenas_membros: None,
            exclusivo_apoia_campanha_id: None,
            publicacao_agendada: Some(scheduled),
            data_de_lancamento: Some("2026-01-01T00:00:00.000+00:00".to_owned()),
            created_at: None,
        }
    }

    fn page(chapters: Vec<ChapterDto>, prices: HashMap<String, i32>) -> WorkPageDto {
        WorkPageDto {
            obra: WorkDetailsDto {
                slug: "demo".to_owned(),
                titulo: "Demo".to_owned(),
                titulo_en: None,
                descricao: None,
                status: None,
                capa_vertical_path: None,
                idioma: Some("pt_en".to_owned()),
                genero_principal: None,
                genero_secundario: None,
                usuarios: None,
            },
            capitulos: chapters,
            capitulos_precos: prices,
        }
    }

    #[test]
    fn numbers_chapters_from_their_whole_list_position() {
        let page = page(
            vec![
                chapter("a", "one", "pt", false),
                chapter("b", "two", "pt", false),
            ],
            HashMap::new(),
        );
        let chapters = page.to_schapter_list(0);
        assert_eq!(chapters.first().unwrap().chapter_number, 2.0);
        assert_eq!(chapters.get(1).unwrap().chapter_number, 1.0);
    }

    #[test]
    fn bilingual_works_keep_only_portuguese_and_skip_scheduled_chapters() {
        let mut scheduled = chapter("c", "three", "pt", true);
        scheduled.data_de_lancamento = Some("2999-01-01T00:00:00.000+00:00".to_owned());
        let page = page(
            vec![
                chapter("a", "one", "en", false),
                chapter("b", "two", "pt", false),
                scheduled,
            ],
            HashMap::new(),
        );
        let chapters = page.to_schapter_list(1_000_000_000_000);
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().chapter_number, 2.0);
    }

    #[test]
    fn prices_and_supporter_flags_lock_chapters() {
        let mut prices = HashMap::new();
        prices.insert("b".to_owned(), 3);
        let page = page(
            vec![
                chapter("a", "one", "pt", false),
                chapter("b", "two", "pt", false),
            ],
            prices,
        );
        let chapters = page.to_schapter_list(0);
        assert_eq!(chapters.first().unwrap().name, "🔒 Capítulo 2");
        assert_eq!(chapters.get(1).unwrap().name, "Capítulo 1");
    }

    #[test]
    fn group_filters_become_postgrest_in_lists() {
        let changes = vec![FilterChange {
            position: 2,
            group_change: Some(Box::new(FilterChange {
                position: 0,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        }];
        assert_eq!(
            group_values(&changes, 2, &[&["Em produção"][..], &["Finalizado"][..]]),
            Some("in.(\"Em produção\")".to_owned())
        );
    }

    #[test]
    fn work_urls_join_the_order_with_the_id() {
        let url = KariKari::works_url(1, LATEST_ORDER, "", &[]).unwrap();
        assert_eq!(
            url.as_str(),
            "https://mlkrbaaowgpamvpxiqrw.supabase.co/rest/v1/obras?select=slug%2Ctitulo%2Ccapa_vertical_path&publico=eq.true&nao_listado=eq.false&tipo=eq.webcomic&order=atualizado_em.desc.nullslast%2Cid&offset=0&limit=24"
        );
    }
}
