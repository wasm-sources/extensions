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
use scraper::Html;
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://egotoons.com";
const API_URL: &str = "https://api.egotoons.com";
const SOURCE_ID: i64 = 4_749_792_168_996_703_143;
const MANGA_PAGE_SIZE: i32 = 24;
const CHAPTER_PAGE_SIZE: i32 = 80;
const MANIFEST_PAGE_SIZE: i32 = 24;

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Mais recentes", "recentes"),
    ("Mais populares", "populares"),
    ("A-Z", "alfabetica"),
];

pub struct EgoToons {
    info: SourceInfo,
    net: Net,
}

impl EgoToons {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Ego Toons".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Ego Toons ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn manga_list(
        &self,
        page: i32,
        query: &str,
        sort: &str,
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/api/obras.js"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("pagina", &page.to_string());
            pairs.append_pair("limite", &MANGA_PAGE_SIZE.to_string());
            pairs.append_pair("ordenarPor", sort);
            if !query.trim().is_empty() {
                pairs.append_pair("busca", query);
            }
        }
        let result: MangaListDto = self.get_json(url.to_string()).await?;
        Ok(MangasPage {
            mangas: result.obras.iter().map(MangaDto::to_smanga).collect(),
            has_next_page: result.pagination.has_next_page,
        })
    }

    async fn chapter_page(&self, manga_id: i32, page: i32) -> Result<ChapterListDto, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/api/obras/{manga_id}/capitulos.js"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("pagina", &page.to_string());
            pairs.append_pair("limite", &CHAPTER_PAGE_SIZE.to_string());
            pairs.append_pair("ordenar", "desc");
            pairs.append_pair("fields", "list");
        }
        self.get_json(url.to_string()).await
    }

    async fn chapter_list(&self, manga_id: i32) -> Result<Vec<SChapter>, SourceError> {
        let first = self.chapter_page(manga_id, 1).await?;
        let mut chapters: Vec<SChapter> = first
            .capitulos
            .iter()
            .map(ChapterDto::to_schapter)
            .collect();
        for page in 2..=first.pagination.total_pages {
            let next = self.chapter_page(manga_id, page).await?;
            chapters.extend(next.capitulos.iter().map(ChapterDto::to_schapter));
        }
        Ok(chapters)
    }

    async fn fetch_to_file(&self, url: &str, referer: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url).header("Referer", referer))
            .await?
            .success()?
            .into_fetched())
    }
}

#[derive(Deserialize)]
struct MangaListDto {
    obras: Vec<MangaDto>,
    pagination: PaginationDto,
}

#[derive(Deserialize)]
struct MangaDetailsDto {
    obra: MangaDto,
}

#[derive(Deserialize)]
struct PaginationDto {
    #[serde(rename = "hasNextPage")]
    has_next_page: bool,
    #[serde(rename = "totalPaginas")]
    total_pages: i32,
}

#[derive(Deserialize)]
struct MangaDto {
    id: i32,
    nome: String,
    #[serde(default)]
    imagem: Option<String>,
    #[serde(default)]
    descricao: Option<String>,
    #[serde(default)]
    formato_nome: Option<String>,
    #[serde(default)]
    status_nome: Option<String>,
    #[serde(default)]
    tags: Vec<FilterOptionDto>,
}

impl MangaDto {
    fn to_smanga(&self) -> SManga {
        let description = self
            .descricao
            .as_deref()
            .map(fragment_text)
            .filter(|text| !text.is_empty());
        let mut genre: Vec<String> = Vec::new();
        for value in self
            .formato_nome
            .iter()
            .chain(self.tags.iter().map(|tag| &tag.nome))
        {
            if !value.trim().is_empty() && !genre.contains(value) {
                genre.push(value.clone());
            }
        }
        SManga {
            url: format!("/obra/{}", self.id),
            title: Some(self.nome.clone()),
            thumbnail_url: self
                .imagem
                .as_deref()
                .and_then(|path| resolve(BASE_URL, path)),
            description,
            genre: Some(genre.join(", ")),
            status: match self
                .status_nome
                .as_deref()
                .unwrap_or("")
                .to_lowercase()
                .as_str()
            {
                "ativo" | "em andamento" | "em-andamento" => 1,
                "finalizado" | "completo" => 2,
                "hiato" => 6,
                _ => 0,
            },
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct ChapterListDto {
    capitulos: Vec<ChapterDto>,
    pagination: PaginationDto,
}

#[derive(Deserialize)]
struct ChapterDetailsDto {
    capitulo: ChapterDto,
}

#[derive(Deserialize)]
struct ChapterDto {
    id: i64,
    obra_id: i32,
    numero: String,
    #[serde(default)]
    numero_key: Option<String>,
    #[serde(default)]
    titulo: Option<String>,
    #[serde(default)]
    nome: Option<String>,
    #[serde(default)]
    criado_em: Option<String>,
}

impl ChapterDto {
    fn to_schapter(&self) -> SChapter {
        let slug = self
            .numero_key
            .clone()
            .unwrap_or_else(|| strip_number_suffix(&self.numero));
        let name = self
            .titulo
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| {
                self.nome
                    .as_deref()
                    .filter(|value| !value.trim().is_empty())
            })
            .map_or_else(|| format!("Capítulo {slug}"), str::to_owned);
        SChapter {
            url: format!("/obra/{}/capitulo/{slug}", self.obra_id),
            name,
            chapter_number: self.numero.trim().parse::<f32>().unwrap_or(-1.0),
            date_upload: self.criado_em.as_deref().map_or(0, parse_instant),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
struct ChapterManifestDto {
    pages: Vec<ManifestPageDto>,
    #[serde(rename = "nextOffset", default)]
    next_offset: Option<i32>,
}

#[derive(Deserialize)]
struct ManifestPageDto {
    index: i32,
    url: String,
}

#[derive(Deserialize)]
struct FilterOptionDto {
    nome: String,
}

fn strip_number_suffix(number: &str) -> String {
    let trimmed = number.strip_suffix(".00").unwrap_or(number);
    trimmed.strip_suffix(".0").unwrap_or(trimmed).to_owned()
}

fn resolve(base: &str, path: &str) -> Option<String> {
    Url::parse(base)
        .ok()?
        .join(path)
        .ok()
        .map(|url| url.to_string())
}

fn parse_instant(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw).map_or(0, |datetime| datetime.timestamp_millis())
}

fn fragment_text(raw: &str) -> String {
    Html::parse_fragment(raw)
        .root_element()
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn path_segments(value: &str) -> Result<Vec<String>, SourceError> {
    let url = if value.starts_with("http") {
        value.to_owned()
    } else {
        format!("{BASE_URL}/{}", value.trim_start_matches('/'))
    };
    let parsed = Url::parse(&url).map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(parsed
        .path_segments()
        .map_or_default(|segments| segments.map(str::to_owned).collect()))
}

fn manga_id(value: &str) -> Result<i32, SourceError> {
    let segments = path_segments(value)?;
    let index = segments
        .iter()
        .position(|segment| segment == "obra" || segment == "manga");
    index
        .and_then(|index| segments.get(index + 1))
        .and_then(|segment| segment.parse::<i32>().ok())
        .ok_or_else(|| SourceError::Other("Invalid manga URL".to_owned()))
}

fn chapter_number(value: &str) -> Result<String, SourceError> {
    let segments = path_segments(value)?;
    let index = segments
        .iter()
        .position(|segment| segment == "capitulo" || segment == "chapter");
    index
        .and_then(|index| segments.get(index + 1))
        .cloned()
        .ok_or_else(|| SourceError::Other("Invalid chapter URL".to_owned()))
}

fn sort_value(index: i32) -> &'static str {
    SORT_OPTIONS
        .get(usize::try_from(index).unwrap_or(usize::MAX))
        .map_or("recentes", |(_, value)| *value)
}

#[async_trait]
impl Source for EgoToons {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Ordenar por".to_owned(),
                values: SORT_OPTIONS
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
        self.manga_list(page, "", "populares").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(page, "", "recentes").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .map_or("recentes", sort_value);
        self.manga_list(page, query, sort).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        details: bool,
        chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = manga_id(&manga.url)?;
        let updated = if details {
            let response: MangaDetailsDto =
                self.get_json(format!("{BASE_URL}/api/obras/{id}")).await?;
            let mut manga = response.obra.to_smanga();
            manga.initialized = true;
            manga
        } else {
            manga.clone()
        };
        let list = if chapters_requested {
            self.chapter_list(id).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters: list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga
            .map(|manga| manga_id(&manga.url).map(|id| format!("{BASE_URL}/obra/{id}")))
            .transpose()?;
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                let id = manga_id(&chapter.url)?;
                let number = chapter_number(&chapter.url)?;
                Ok(Some(format!("{BASE_URL}/obra/{id}/capitulo/{number}")))
            })
            .collect::<Result<Vec<_>, SourceError>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let id = manga_id(&chapter.url)?;
        let number = chapter_number(&chapter.url)?;
        let details: ChapterDetailsDto = self
            .get_json(format!(
                "{BASE_URL}/api/obras/{id}/capitulos/{number}/index.js"
            ))
            .await?;
        let reader_url = format!("{BASE_URL}/obra/{id}/capitulo/{number}");
        let cdn = Url::parse(API_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        let mut pages = Vec::new();
        let mut offset = 0;
        loop {
            let request = Request::get(format!(
                "{API_URL}/api/leitor/capitulos/{}/manifest?offset={offset}&limit={MANIFEST_PAGE_SIZE}",
                details.capitulo.id
            ))
            .header("Referer", &reader_url);
            let response = self.net.send(request).await?.success()?;
            let manifest: ChapterManifestDto = serde_json::from_str(&response.text())
                .map_err(|error| SourceError::Other(error.to_string()))?;
            for page in &manifest.pages {
                pages.push(Page {
                    index: page.index,
                    url: reader_url.clone(),
                    image_url: cdn.join(&page.url).ok().map(|url| url.to_string()),
                    music_key: None,
                });
            }
            match manifest.next_offset {
                Some(next) => offset = next,
                None => break,
            }
        }
        Ok(pages)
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
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let referer = if page.url.is_empty() {
            format!("{BASE_URL}/")
        } else {
            page.url.clone()
        };
        let fetched = self.fetch_to_file(&url, &referer).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url, &format!("{BASE_URL}/")).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ids_from_paths() {
        assert_eq!(manga_id("/obra/12598").unwrap(), 12598);
        assert_eq!(manga_id("https://egotoons.com/obra/12598").unwrap(), 12598);
        assert_eq!(
            chapter_number("/obra/12598/capitulo/135").unwrap(),
            "135".to_owned()
        );
        assert!(manga_id("/zzzz-missing").is_err());
    }

    #[test]
    fn strips_number_suffixes() {
        assert_eq!(strip_number_suffix("135"), "135");
        assert_eq!(strip_number_suffix("135.00"), "135");
        assert_eq!(strip_number_suffix("135.0"), "135");
        assert_eq!(strip_number_suffix("12.5"), "12.5");
    }

    #[test]
    fn normalizes_descriptions() {
        assert_eq!(fragment_text("a\n\nb  c"), "a b c");
        assert_eq!(fragment_text("  x "), "x");
    }

    #[test]
    fn resolves_covers() {
        assert_eq!(
            resolve(BASE_URL, "/api/obras/12598/capa?v=abc"),
            Some("https://egotoons.com/api/obras/12598/capa?v=abc".to_owned())
        );
    }

    #[test]
    fn maps_sort_states() {
        assert_eq!(sort_value(0), "recentes");
        assert_eq!(sort_value(1), "populares");
        assert_eq!(sort_value(2), "alfabetica");
    }
}
