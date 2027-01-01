#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangotoons.com";
const API_URL: &str = "https://api.mangotoons.com/api/v1";
const CDN_URL: &str = "https://cdn.mangotoons.com";
const SOURCE_ID: i64 = 8_989_984_812_354_857_153;
const PAGE_LIMIT: i32 = 24;

#[derive(Deserialize)]
struct MangaListDto {
    pagina: i32,
    total_paginas: i32,
    obras: Vec<MangaDto>,
}

#[derive(Deserialize)]
struct MangaDto {
    id: i64,
    nome: String,
    #[serde(default)]
    descricao: Option<String>,
    #[serde(default)]
    imagem: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    capitulos: Vec<ChapterDto>,
}

#[derive(Deserialize)]
struct ChapterDto {
    numero: String,
    #[serde(default)]
    published_at: Option<String>,
}

#[derive(Deserialize)]
struct ManifestDto {
    pages: Vec<PageDto>,
}

#[derive(Deserialize)]
struct PageDto {
    index: i32,
    url: String,
}

pub struct MangoToons {
    info: SourceInfo,
    net: Net,
}

impl MangoToons {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Mango Toons".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Mango Toons ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn manga_list(
        &self,
        page: i32,
        extra: Option<(&str, &str)>,
    ) -> Result<MangasPage, SourceError> {
        let mut url = format!("{API_URL}/obras?pagina={page}&limite={PAGE_LIMIT}");
        if let Some((key, value)) = extra {
            url.push('&');
            url.push_str(key);
            url.push('=');
            url.push_str(value);
        }
        let response = self.net.send(Request::get(url)).await?.success()?;
        let list: MangaListDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mangas = list
            .obras
            .iter()
            .map(|manga| manga.to_smanga(BASE_URL))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: list.pagina < list.total_paginas,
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

impl MangaDto {
    fn to_smanga(&self, base_url: &str) -> SManga {
        let thumbnail_url = self.imagem.as_ref().map(|image| {
            if image.starts_with('/') {
                format!("{base_url}{image}")
            } else {
                image.clone()
            }
        });
        let description = self
            .descricao
            .clone()
            .filter(|text| !text.trim().is_empty());
        let genre = {
            let joined = self.tags.join(", ");
            (!joined.is_empty()).then_some(joined)
        };
        SManga {
            url: format!("/obra/{}", self.id),
            title: Some(self.nome.clone()),
            thumbnail_url,
            description,
            genre,
            status: parse_status(self.status.as_deref()),
            ..SManga::default()
        }
    }

    fn chapter_list(&self) -> Vec<SChapter> {
        let mut chapters: Vec<SChapter> = self
            .capitulos
            .iter()
            .map(|chapter| chapter.to_schapter(self.id))
            .collect();
        chapters.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
        chapters
    }
}

impl ChapterDto {
    fn to_schapter(&self, manga_id: i64) -> SChapter {
        let parsed = self.numero.parse::<f32>().ok();
        let number = parsed.map_or_else(
            || self.numero.clone(),
            |value| {
                let text = value.to_string();
                text.strip_suffix(".0").unwrap_or(&text).to_owned()
            },
        );
        SChapter {
            url: format!("/obra/{manga_id}/capitulo/{number}"),
            name: format!("Capitulo {number}"),
            chapter_number: parsed.unwrap_or(-1.0),
            date_upload: parse_instant(self.published_at.as_deref()),
            ..SChapter::default()
        }
    }
}

impl ManifestDto {
    fn into_page_list(self) -> Vec<Page> {
        let mut pages: Vec<Page> = self
            .pages
            .into_iter()
            .map(|page| Page {
                index: page.index,
                url: String::new(),
                image_url: Some(if page.url.starts_with('/') {
                    format!("{CDN_URL}{}", page.url)
                } else {
                    page.url
                }),
                music_key: None,
            })
            .collect();
        pages.sort_by_key(|page| page.index);
        pages
    }
}

#[async_trait]
impl Source for MangoToons {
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(page, Some(("ordenar", "populares"))).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(page, Some(("ordenar", "recentes"))).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let query = query.trim();
        let extra = (!query.is_empty()).then_some(("busca", query));
        self.manga_list(page, extra).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{API_URL}/obras/{}", manga_id(&manga.url));
        let response = self.net.send(Request::get(url)).await?.success()?;
        let dto: MangaDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mut updated = dto.to_smanga(BASE_URL);
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters: dto.chapter_list(),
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
        let manga = manga_id(&chapter.url);
        let number = chapter_number(&chapter.url);
        let url = format!("{API_URL}/leitor/obras/{manga}/capitulos/{number}/manifest");
        let response = self.net.send(Request::get(url)).await?.success()?;
        let manifest: ManifestDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(manifest.into_page_list())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))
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

fn manga_id(url: &str) -> &str {
    url.split_once("/obra/")
        .map_or(url, |(_, rest)| rest)
        .split('/')
        .next()
        .unwrap_or_default()
        .split('?')
        .next()
        .unwrap_or_default()
}

fn chapter_number(url: &str) -> &str {
    url.split('?')
        .next()
        .unwrap_or_default()
        .rsplit('/')
        .next()
        .unwrap_or_default()
}

fn parse_status(status: Option<&str>) -> i32 {
    match status.map(|value| value.trim().to_lowercase()).as_deref() {
        Some("em andamento" | "lançando" | "ativo") => 1,
        Some("concluído" | "finalizado") => 2,
        Some("hiato" | "pausado") => 3,
        Some("cancelado") => 4,
        _ => 0,
    }
}

fn parse_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|text| DateTime::parse_from_rfc3339(text).ok())
        .map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_come_from_obra_urls() {
        assert_eq!(manga_id("/obra/700"), "700");
        assert_eq!(manga_id("/obra/700/capitulo/42"), "700");
        assert_eq!(manga_id("/obra/700?slug=some-slug"), "700");
    }

    #[test]
    fn chapter_numbers_come_from_the_url_tail() {
        assert_eq!(chapter_number("/obra/700/capitulo/42"), "42");
        assert_eq!(chapter_number("/obra/700/capitulo/2.5?x=1"), "2.5");
    }

    #[test]
    fn chapter_urls_keep_the_old_number_format() {
        let chapter = ChapterDto {
            numero: "42".to_owned(),
            published_at: None,
        };
        let chapter = chapter.to_schapter(7);
        assert_eq!(chapter.url, "/obra/7/capitulo/42");
        assert_eq!(chapter.name, "Capitulo 42");
        assert_eq!(chapter.chapter_number.to_bits(), 42.0_f32.to_bits());

        let decimal = ChapterDto {
            numero: "2.5".to_owned(),
            published_at: None,
        };
        assert_eq!(decimal.to_schapter(7).url, "/obra/7/capitulo/2.5");
    }

    #[test]
    fn statuses_map_like_the_original() {
        assert_eq!(parse_status(Some("Em andamento")), 1);
        assert_eq!(parse_status(Some(" Concluído ")), 2);
        assert_eq!(parse_status(Some("Pausado")), 3);
        assert_eq!(parse_status(Some("Cancelado")), 4);
        assert_eq!(parse_status(Some("desconhecido")), 0);
        assert_eq!(parse_status(None), 0);
    }
}
