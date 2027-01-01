use std::fmt::Write as _;

use ext_common::api::{Page, SChapter, SManga};
use serde::Deserialize;
use url::Url;

use crate::genres::genres_of;
use crate::markdown::MarkdownDescription;

pub(crate) const COMIC_TYPES: &[(&str, &str)] = &[("comic", "Cómic"), ("manga", "Manga")];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchDto {
    pub obras: Vec<WorkDto>,
    pub total_obras: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkDto {
    id: i32,
    titulo: String,
    portada: Option<String>,
    tipo_entrega: String,
}

impl WorkDto {
    pub(crate) fn is_comic(&self) -> bool {
        COMIC_TYPES
            .iter()
            .any(|(value, _)| *value == self.tipo_entrega)
    }

    pub(crate) fn to_s_manga(&self, base: &Url) -> SManga {
        SManga {
            url: format!("/obra/{}", self.id),
            title: Some(self.titulo.clone()),
            thumbnail_url: image(base, self.portada.as_deref()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct RecentDto {
    pub items: Vec<RecentItemDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecentItemDto {
    obra_id: i32,
    titulo_obra: String,
    portada: Option<String>,
    tipo_entrega: String,
}

impl RecentItemDto {
    pub(crate) fn is_comic(&self) -> bool {
        COMIC_TYPES
            .iter()
            .any(|(value, _)| *value == self.tipo_entrega)
    }

    pub(crate) fn to_s_manga(&self, base: &Url) -> SManga {
        SManga {
            url: format!("/obra/{}", self.obra_id),
            title: Some(self.titulo_obra.clone()),
            thumbnail_url: image(base, self.portada.as_deref()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct WorkDetailsDto {
    pub obra: WorkDetailDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkDetailDto {
    id: i32,
    titulo: String,
    descripcion: Option<String>,
    genero: Option<String>,
    tipo_entrega: String,
    serie_concluida: bool,
    portada: Option<String>,
    autor: Option<String>,
    pub capitulos: Vec<ChapterDto>,
}

impl WorkDetailDto {
    pub(crate) fn to_s_manga(&self, base: &Url) -> SManga {
        let mut parts: Vec<String> = COMIC_TYPES
            .iter()
            .filter(|(value, _)| *value == self.tipo_entrega)
            .map(|(_, label)| (*label).to_owned())
            .collect();
        for category in self.genero.as_deref().unwrap_or_default().split(',') {
            let category = category.trim();
            if category.is_empty() {
                continue;
            }
            parts.push(genres_of(category).unwrap_or(category).to_owned());
        }
        let genre = parts.join(", ");
        let mut description = MarkdownDescription::default();
        description.description(self.descripcion.as_deref());

        SManga {
            url: format!("/obra/{}", self.id),
            title: Some(self.titulo.clone()),
            thumbnail_url: image(base, self.portada.as_deref()),
            author: self.autor.clone(),
            genre: (!genre.is_empty()).then_some(genre),
            status: if self.serie_concluida { 2 } else { 1 },
            description: description.build(),
            initialized: true,
            ..SManga::default()
        }
    }

    pub(crate) fn to_s_chapters(&self) -> Vec<SChapter> {
        let mut chapters: Vec<&ChapterDto> = self.capitulos.iter().collect();
        chapters.sort_by_key(|chapter| std::cmp::Reverse(chapter.numero_capitulo));
        chapters
            .into_iter()
            .map(|chapter| chapter.to_s_chapter(self.id))
            .collect()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    numero_capitulo: i32,
    titulo: Option<String>,
    creado_en: Option<String>,
    bloqueado: bool,
}

impl ChapterDto {
    fn to_s_chapter(&self, work_id: i32) -> SChapter {
        let mut name = String::new();
        if self.bloqueado {
            name.push_str("🔒 ");
        }
        match self
            .titulo
            .as_deref()
            .filter(|title| !title.trim().is_empty())
        {
            Some(title) => name.push_str(title),
            None => {
                let _formatted = write!(name, "Capítulo {}", self.numero_capitulo);
            }
        }
        SChapter {
            url: format!("/obra/{work_id}/capitulo/{}", self.numero_capitulo),
            name,
            chapter_number: f32::from(i16::try_from(self.numero_capitulo).unwrap_or(i16::MAX)),
            date_upload: parse_date(self.creado_en.as_deref()),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ReaderDto {
    obra: ReaderWorkDto,
}

impl ReaderDto {
    pub(crate) fn to_pages(&self, base: &Url) -> Vec<Page> {
        let chapter = &self.obra.capitulo_actual;
        if chapter.bloqueado {
            return Vec::new();
        }
        let cover = chapter
            .portada_lectura
            .as_deref()
            .or(chapter.miniatura.as_deref())
            .or(if chapter.numero_capitulo == 1 {
                self.obra.portada.as_deref()
            } else {
                None
            });
        let mut urls: Vec<String> = image(base, cover).into_iter().collect();
        for page in &self.obra.paginas {
            if let Some(url) = image(base, Some(&page.imagen)) {
                urls.push(url);
            }
        }
        urls.into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            })
            .collect()
    }
}

#[derive(Deserialize)]
pub(crate) struct ReaderWorkDto {
    portada: Option<String>,
    #[serde(rename = "capituloActual")]
    capitulo_actual: CurrentChapterDto,
    paginas: Vec<PageDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CurrentChapterDto {
    numero_capitulo: i32,
    portada_lectura: Option<String>,
    miniatura: Option<String>,
    bloqueado: bool,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    imagen: String,
}

pub(crate) fn image(base: &Url, path: Option<&str>) -> Option<String> {
    let path = path?;
    base.join(path).ok().map(Into::into)
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(value) = raw else {
        return 0;
    };
    chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S")
        .map_or(0, |date| date.and_utc().timestamp_millis())
}
