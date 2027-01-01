use chrono::{NaiveDate, NaiveTime, TimeZone};
use chrono_tz::America::Sao_Paulo;
use ext_common::api::{MangasPage, SChapter, SManga, UpdateStrategy};
use scraper::Html;
use serde::Deserialize;
use serde_json::{Map, Value};

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
pub(crate) struct MangaListDto {
    mangas: Vec<MangaDto>,
    paginacao: Option<PaginacaoDto>,
    pagina: Option<i32>,
    total_paginas: Option<i32>,
}

impl MangaListDto {
    pub(crate) fn into_page(self) -> MangasPage {
        let has_next_page = match self.paginacao {
            Some(paginacao) => paginacao.tem_proxima,
            None => self.pagina.unwrap_or(0) < self.total_paginas.unwrap_or(0),
        };
        MangasPage {
            mangas: self.mangas.into_iter().map(MangaDto::into_smanga).collect(),
            has_next_page,
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct PaginacaoDto {
    tem_proxima: bool,
}

#[derive(Deserialize)]
pub(crate) struct BuscaDto {
    pagina: i32,
    obras: BuscaObrasDto,
}

impl BuscaDto {
    pub(crate) fn into_page(self) -> MangasPage {
        MangasPage {
            has_next_page: self.pagina < self.obras.total_paginas,
            mangas: self
                .obras
                .lista
                .into_iter()
                .map(MangaDto::into_smanga)
                .collect(),
        }
    }
}

#[derive(Deserialize)]
struct BuscaObrasDto {
    lista: Vec<MangaDto>,
    total_paginas: i32,
}

#[derive(Deserialize)]
struct MangaDto {
    id: i32,
    titulo: String,
    thumbnail: Option<String>,
}

impl MangaDto {
    fn into_smanga(self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.titulo),
            thumbnail_url: self.thumbnail.filter(|url| !url.is_empty()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ObraDto {
    id: i32,
    titulo: String,
    alternativo: Option<String>,
    sinopse: Option<String>,
    capa_url: Option<String>,
    status: Option<String>,
    tipo: Option<String>,
    autor: Option<String>,
    artista: Option<String>,
    #[serde(default)]
    generos: Vec<NomeDto>,
    #[serde(default)]
    manga_autor: Vec<NomeDto>,
    #[serde(default)]
    manga_artista: Vec<NomeDto>,
    #[serde(default)]
    capitulos: Vec<CapituloDto>,
}

impl ObraDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        let genres: Vec<&str> = self
            .generos
            .iter()
            .map(|genre| genre.nome.as_str())
            .chain(self.tipo.as_deref())
            .collect();
        let mut memo = Map::new();
        memo.insert("id".to_owned(), Value::String(self.id.to_string()));
        SManga {
            url: self.id.to_string(),
            title: Some(self.titulo.clone()),
            author: join_names(&self.manga_autor, self.autor.as_deref()),
            artist: join_names(&self.manga_artista, self.artista.as_deref()),
            alt_titles: self.alternativo.clone().into_iter().collect(),
            original_language: self
                .tipo
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            description: self.description(),
            genre: (!genres.is_empty()).then(|| genres.join(", ")),
            status: status_code(self.status.as_deref()),
            thumbnail_url: self.capa_url.clone().filter(|url| !url.is_empty()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo,
            ..Default::default()
        }
    }

    pub(crate) fn to_chapters(&self) -> Vec<SChapter> {
        let mut chapters: Vec<SChapter> = self
            .capitulos
            .iter()
            .map(CapituloDto::to_schapter)
            .collect();
        chapters.sort_by(|left, right| right.chapter_number.total_cmp(&left.chapter_number));
        chapters
    }

    fn description(&self) -> Option<String> {
        let mut text = self
            .sinopse
            .as_deref()
            .map_or_default(|raw| fragment_text(raw).trim().to_owned());
        if let Some(alternative) = self
            .alternativo
            .as_deref()
            .filter(|alternative| !alternative.trim().is_empty())
        {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str("Títulos alternativos: ");
            text.push_str(alternative);
        }
        (!text.is_empty()).then_some(text)
    }
}

#[derive(Deserialize)]
struct NomeDto {
    nome: String,
}

#[derive(Deserialize)]
struct CapituloDto {
    id: i32,
    numero: Option<String>,
    titulo_post: String,
    data_publicacao: Option<String>,
}

impl CapituloDto {
    fn to_schapter(&self) -> SChapter {
        let number = self
            .numero
            .as_deref()
            .and_then(|raw| raw.replace(',', ".").parse::<f32>().ok());
        let name = number.map_or_else(
            || self.titulo_post.clone(),
            |number| format!("Capítulo {number}"),
        );
        SChapter {
            url: self.id.to_string(),
            name,
            number: number.map(|v| v.to_string()),
            chapter_number: number.unwrap_or(-1.0),
            scanlator: None,
            date_upload: parse_date(self.data_publicacao.as_deref()),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct LeitorDto {
    #[serde(rename = "manga_id")]
    pub manga_id: i32,
    pub imagens: Vec<ImagemDto>,
}

#[derive(Deserialize)]
pub(crate) struct ImagemDto {
    pub url: String,
}

#[derive(Deserialize)]
pub(crate) struct PostIdDto {
    pub id: i32,
}

fn join_names(names: &[NomeDto], fallback: Option<&str>) -> Option<String> {
    let joined = names
        .iter()
        .map(|name| name.nome.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let value = if joined.is_empty() {
        fallback.map(str::to_owned)
    } else {
        Some(joined)
    };
    value.filter(|value| !value.trim().is_empty())
}

fn fragment_text(raw: &str) -> String {
    Html::parse_fragment(raw)
        .root_element()
        .text()
        .collect::<String>()
}

fn status_code(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => STATUS_ONGOING,
        Some("completed") => STATUS_COMPLETED,
        Some("hiatus") => STATUS_ON_HIATUS,
        _ => STATUS_UNKNOWN,
    }
}

fn parse_date(raw: Option<&str>) -> i64 {
    raw.and_then(|raw| NaiveDate::parse_from_str(raw, "%Y-%m-%d").ok())
        .and_then(|date| {
            let midnight = date.and_time(NaiveTime::MIN);
            Sao_Paulo
                .from_local_datetime(&midnight)
                .earliest()
                .or_else(|| {
                    Sao_Paulo
                        .from_local_datetime(&date.and_hms_opt(1, 0, 0)?)
                        .earliest()
                })
        })
        .map_or(0, |start| start.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_start_of_day_in_sao_paulo() {
        assert_eq!(parse_date(Some("2024-01-02")), 1_704_164_400_000);
        assert_eq!(parse_date(Some("02/01/2024")), 0);
        assert_eq!(parse_date(None), 0);
    }

    #[test]
    fn status_words_map_to_codes() {
        assert_eq!(status_code(Some("Ongoing")), STATUS_ONGOING);
        assert_eq!(status_code(Some("hiatus")), STATUS_ON_HIATUS);
        assert_eq!(status_code(Some("other")), STATUS_UNKNOWN);
        assert_eq!(status_code(None), STATUS_UNKNOWN);
    }

    #[test]
    fn chapter_names_drop_the_fraction_suffix() {
        let chapter = CapituloDto {
            id: 7,
            numero: Some("12,0".to_owned()),
            titulo_post: "Ignored".to_owned(),
            data_publicacao: None,
        }
        .to_schapter();
        assert_eq!(chapter.name, "Capítulo 12");
        assert!((chapter.chapter_number - 12.0).abs() < f32::EPSILON);
    }
}
