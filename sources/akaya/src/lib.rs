#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod html;
mod livewire;
mod parse;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{doc_base, selector};
use crate::parse::{
    format_chapters, parse_chapters, parse_livewire_manga_list, parse_manga_details,
    parse_manga_list, parse_page_list,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://akaya.io";
const POPULAR_PATH: &str = "collection/6aadb3142d515";
const EXPLORER_PATH: &str = "explorer/all";
const LIVEWIRE_PATH: &str = "livewire-c4e82cae/update";

const GENRES: &[(&str, i32)] = &[
    ("Acción", 9),
    ("Arte", 34),
    ("Amor entre chicos", 18),
    ("Comedia", 21),
    ("Crimen", 25),
    ("Distopía", 15),
    ("Drama", 35),
    ("Fantasía", 8),
    ("Amor entre chicas", 27),
    ("Isekai", 19),
    ("LGBTQ+", 16),
    ("Monstruos", 10),
    ("Contenido adulto", 17),
    ("Psicológico", 26),
    ("Romance", 24),
    ("Ciencia ficción", 23),
    ("Recuentos de la vida", 13),
    ("Steampunk", 20),
    ("Superhéroes", 11),
    ("Sobrenatural", 22),
    ("Suspenso", 14),
    ("Thriller", 12),
];

pub struct Akaya {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl Akaya {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 670_820_877_691_078_900,
                name: "AKAYA".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("AKAYA ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        let is_serie = request.url.starts_with(&format!("{BASE_URL}/serie"));
        let response = self.net.send(request).await?;
        if is_serie && response.url.trim_end_matches('/') == BASE_URL {
            return Err(SourceError::Other(
                "Esta serie no se encuentra disponible".to_owned(),
            ));
        }
        response.success()
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url, Response), SourceError> {
        let response = self.send(Request::get(url)).await?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base(&doc, &response.url)?;
        Ok((doc, base, response))
    }

    fn livewire_request(body: Vec<u8>) -> Request {
        Request::post(format!("{BASE_URL}/{LIVEWIRE_PATH}"), body)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .header("X-Livewire", "true")
            .header("X-Requested-With", "XMLHttpRequest")
            .header("Origin", BASE_URL)
    }

    async fn livewire_search(&self, query: &str) -> Result<Response, SourceError> {
        let (snapshot, token) = {
            let (document, _base, _) = self.get_doc(format!("{BASE_URL}/")).await?;
            let component_sel = selector(r#"[wire\:name="home.input-search"]"#)?;
            let component = document.select(&component_sel).next().ok_or_else(|| {
                SourceError::Other("No se encontró el buscador de Akaya".to_owned())
            })?;
            let snapshot = component.attr("wire:snapshot").unwrap_or("").to_owned();
            if snapshot.trim().is_empty() {
                return Err(SourceError::Other(
                    "El buscador no tiene snapshot Livewire".to_owned(),
                ));
            }
            (snapshot, csrf_token(&document))
        };
        let body = livewire::search_body(&token, &snapshot, query)?;
        self.send(Self::livewire_request(body)).await
    }

    async fn livewire_genre_search(
        &self,
        genres: &[i32],
        page: i32,
    ) -> Result<Response, SourceError> {
        let explorer_url = format!("{BASE_URL}/{EXPLORER_PATH}?page={page}");
        let (snapshot, token) = {
            let (document, _base, _) = self.get_doc(explorer_url.clone()).await?;
            let component_sel = selector(r"[wire\:snapshot]")?;
            let component = document
                .select(&component_sel)
                .find(|element| {
                    let lowered = crate::html::text(*element).to_lowercase();
                    lowered.contains("togglegenres") || lowered.contains("acción")
                })
                .ok_or_else(|| {
                    SourceError::Other("No se encontró el filtro de géneros de Akaya".to_owned())
                })?;
            let snapshot = component.attr("wire:snapshot").unwrap_or("").to_owned();
            if snapshot.trim().is_empty() {
                return Err(SourceError::Other(
                    "El filtro de géneros no tiene snapshot Livewire".to_owned(),
                ));
            }
            (snapshot, csrf_token(&document))
        };
        let body = livewire::genre_body(&token, &snapshot, genres)?;
        let request = Self::livewire_request(body).header("Referer", explorer_url);
        self.send(request).await
    }

    fn parse_livewire_list(response: &Response) -> Result<MangasPage, SourceError> {
        if !response.url.contains(&format!("/{LIVEWIRE_PATH}")) {
            let doc = Html::parse_document(&response.text());
            let base = doc_base(&doc, &response.url)?;
            return parse_manga_list(&doc, &base);
        }
        let html = livewire::response_html(&response.text())?;
        if html.trim().is_empty() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        parse_livewire_manga_list(&html, &base)
    }

    async fn livewire_page_request(
        &self,
        snapshot: &str,
        token: &str,
        page: i32,
        referer: &str,
    ) -> Result<Response, SourceError> {
        let body = livewire::page_body(token, snapshot, page)?;
        let request = Self::livewire_request(body).header("Referer", referer);
        self.net.send(request).await
    }

    async fn chapters_with_pagination(
        &self,
        plan: ChapterPlan,
    ) -> Result<Vec<SChapter>, SourceError> {
        let ChapterPlan {
            mut chapters,
            snapshot,
            token,
            referer,
        } = plan;
        let Some(mut snapshot) = snapshot else {
            return Ok(format_chapters(chapters));
        };
        if token.is_empty() {
            return Ok(format_chapters(chapters));
        }
        let mut page = 2_i32;
        loop {
            let Ok(response) = self
                .livewire_page_request(&snapshot, &token, page, &referer)
                .await
            else {
                break;
            };
            if !response.is_success() {
                break;
            }
            let Ok(parsed) = serde_json::from_str::<dto::LivewireResponse>(&response.text()) else {
                break;
            };
            let Some(component) = parsed.first() else {
                break;
            };
            let Some(html) = component
                .effects
                .as_ref()
                .and_then(|effects| effects.html.clone())
            else {
                break;
            };
            let page_document = Html::parse_document(&html);
            let page_chapters = parse_chapters(&page_document)?;
            let previous_count = chapters.len();
            chapters.extend(page_chapters);
            if chapters.len() == previous_count {
                break;
            }
            let Some(next) = component.snapshot.clone() else {
                break;
            };
            snapshot = next;
            page += 1;
        }
        Ok(format_chapters(chapters))
    }
}

struct ChapterPlan {
    chapters: Vec<SChapter>,
    snapshot: Option<String>,
    token: String,
    referer: String,
}

fn plan_chapters(document: &Html, base: &Url) -> Result<ChapterPlan, SourceError> {
    let chapters = parse_chapters(document)?;
    let snapshot_sel = selector("*")?;
    let snapshot = document
        .select(&snapshot_sel)
        .find(|element| {
            element
                .attr("wire:snapshot")
                .is_some_and(|value| value.contains("serie.index"))
        })
        .and_then(|element| element.attr("wire:snapshot").map(str::to_owned));
    Ok(ChapterPlan {
        chapters,
        snapshot,
        token: csrf_token(document),
        referer: base
            .as_str()
            .split('?')
            .next()
            .unwrap_or(base.as_str())
            .to_owned(),
    })
}

fn csrf_token(document: &Html) -> String {
    selector("meta[name=csrf-token]")
        .ok()
        .and_then(|sel| document.select(&sel).next())
        .and_then(|element| element.attr("content"))
        .unwrap_or("")
        .to_owned()
}

fn selected_genres(changes: &[FilterChange]) -> Vec<i32> {
    let mut genres = Vec::new();
    for change in changes {
        if change.position != 3 {
            continue;
        }
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        if inner.check_box_state != Some(true) {
            continue;
        }
        let index = usize::try_from(inner.position).ok();
        if let Some((_, id)) = index.and_then(|index| GENRES.get(index)) {
            genres.push(*id);
        }
    }
    genres
}

#[async_trait]
impl Source for Akaya {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Los filtros se ignorarán al hacer una búsqueda por texto".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Ordenar por".to_owned(),
                values: ["Populares", "Recientes", "Nombre"]
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Group {
                name: "Géneros".to_owned(),
                filters: GENRES
                    .iter()
                    .map(|(name, _)| Filter::CheckBox {
                        name: (*name).to_owned(),
                        default: false,
                    })
                    .collect(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (document, base, _) = self
            .get_doc(format!("{BASE_URL}/{POPULAR_PATH}?page={page}"))
            .await?;
        parse_manga_list(&document, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (document, base, _) = self
            .get_doc(format!("{BASE_URL}/{EXPLORER_PATH}?page={page}"))
            .await?;
        parse_manga_list(&document, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.is_empty() {
            let response = self.livewire_search(query).await?;
            return Self::parse_livewire_list(&response);
        }
        let genres = selected_genres(filters);
        if !genres.is_empty() {
            let response = self.livewire_genre_search(&genres, page).await?;
            return Self::parse_livewire_list(&response);
        }
        let (document, base, _) = self
            .get_doc(format!("{BASE_URL}/{EXPLORER_PATH}?page={page}"))
            .await?;
        parse_manga_list(&document, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (plan, updated_manga) = serie_plan(self, format!("{BASE_URL}{}", manga.url)).await?;
        let updated_chapters = self.chapters_with_pagination(plan).await?;
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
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
        if chapter.url.rsplit('#').next() == Some("lock") {
            return Err(SourceError::Other("Capítulo bloqueado".to_owned()));
        }
        let (document, base, _) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        parse_page_list(&document, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        finish_progress(progress).await;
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

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}

async fn finish_progress(progress: Option<Sender<i32>>) {
    if let Some(sender) = progress {
        let _progress_sent = sender.send(100).await;
    }
}

async fn serie_plan(source: &Akaya, url: String) -> Result<(ChapterPlan, SManga), SourceError> {
    let (document, base, _) = source.get_doc(url).await?;
    let plan = plan_chapters(&document, &base)?;
    let manga = parse_manga_details(&document)?;
    Ok((plan, manga))
}
