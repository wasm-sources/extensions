use std::borrow::Cow;
use std::ops::Range;

use ext_common::api::{MangasPage, Page, SChapter, SManga};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::markdown::description;

const CDN_URL: &str = "https://cdn.baozinho.com";

#[derive(Deserialize)]
pub(crate) struct Works {
    data: Vec<Work>,
    page: i32,
    pages: i32,
}

impl Works {
    pub(crate) fn into_page(self) -> MangasPage {
        MangasPage {
            mangas: self.data.into_iter().map(Work::into_manga).collect(),
            has_next_page: self.page < self.pages,
        }
    }
}

#[derive(Deserialize)]
struct Name {
    nome: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Work {
    pub(crate) id: i32,
    nome: String,
    slug: String,
    imagem: Option<String>,
    descricao: Option<String>,
    titulos_alternativos: Option<String>,
    status: Option<String>,
    formato: Option<Name>,
    autor: Option<Name>,
    arte: Option<String>,
    #[serde(default)]
    tags: Vec<Name>,
}

impl Work {
    pub(crate) fn into_manga(self) -> SManga {
        let genre = self
            .formato
            .into_iter()
            .chain(self.tags)
            .map(|tag| tag.nome)
            .collect::<Vec<_>>();
        SManga {
            url: self.slug,
            title: Some(self.nome.clone()),
            thumbnail_url: self.imagem.map(|image| format!("{CDN_URL}/{image}")),
            author: self.autor.map(|author| author.nome),
            artist: self.arte,
            description: description(self.descricao.as_deref(), None),
            alt_titles: {
                let mut seen = Vec::new();
                if let Some(raw) = self.titulos_alternativos.as_deref() {
                    for part in raw.split('|') {
                        let trimmed = part.trim();
                        if !trimmed.is_empty()
                            && !trimmed.eq_ignore_ascii_case(&self.nome)
                            && !seen.iter().any(|existing: &String| existing == trimmed)
                        {
                            seen.push(trimmed.to_owned());
                        }
                    }
                }
                seen
            },
            genres: genre,
            status: match self.status.as_deref() {
                Some("em_lancamento") => 1,
                Some("finalizado") => 2,
                Some("cancelado") => 5,
                Some("hiato") => 6,
                _ => 0,
            },
            memo: id_memo(self.id),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    id: i32,
    numero: f64,
    nome: String,
    #[serde(rename = "lancadoEm")]
    lancado_em: Option<String>,
    #[serde(default, rename = "gratuito")]
    pub(crate) free: bool,
}

impl Chapter {
    pub(crate) fn into_chapter(self, slug: &str) -> SChapter {
        SChapter {
            url: format!("{slug}/capitulo-{}", chapter_number(self.numero)),
            name: self.nome,
            number: Some(self.numero.to_string()),
            content_access: if self.free {
                ext_common::api::ContentAccess::Open
            } else {
                ext_common::api::ContentAccess::Locked
            },
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "The legacy chapter_number field requires f32 alongside the full precision number"
            )]
            chapter_number: self.numero as f32,
            scanlator: None,
            date_upload: parse_date(self.lancado_em.as_deref()),
            memo: id_memo(self.id),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterPages {
    #[serde(default)]
    paginas: Vec<Image>,
}

#[derive(Deserialize)]
struct Image {
    url: String,
    ordem: i32,
}

impl ChapterPages {
    pub(crate) fn into_pages(mut self) -> Vec<Page> {
        self.paginas.sort_by_key(|page| page.ordem);
        (0..)
            .zip(self.paginas)
            .map(|(index, page)| Page {
                index,
                url: String::new(),
                image_url: Some(page.url),
                music_key: None,
            })
            .collect()
    }
}

fn id_memo(id: i32) -> Map<String, Value> {
    Map::from_iter([("id".to_owned(), Value::String(id.to_string()))])
}

pub(crate) fn memo_id(memo: &Map<String, Value>) -> Option<Cow<'_, str>> {
    match memo.get("id")? {
        Value::String(value) => Some(Cow::Borrowed(value)),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
        value @ (Value::Bool(_) | Value::Number(_)) => Some(Cow::Owned(value.to_string())),
    }
}

fn parse_date(value: Option<&str>) -> i64 {
    value
        .and_then(|date| chrono::DateTime::parse_from_rfc3339(date).ok())
        .map_or(0, |date| date.timestamp_millis())
}

fn chapter_number(number: f64) -> String {
    const DECIMAL_RANGE: Range<f64> = 0.001..10_000_000.0;
    if number == 0.0 || DECIMAL_RANGE.contains(&number.abs()) {
        return number.to_string();
    }
    let scientific = format!("{number:E}");
    scientific.split_once('E').map_or_else(
        || scientific.clone(),
        |(mantissa, exponent)| {
            let fraction = if mantissa.contains('.') { "" } else { ".0" };
            format!("{mantissa}{fraction}E{exponent}")
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_milliseconds_and_offsets() {
        assert_eq!(parse_date(Some("1970-01-01T01:00:00.123456+01:00")), 123);
        assert_eq!(parse_date(Some("not a date")), 0);
        assert_eq!(parse_date(None), 0);
    }

    #[test]
    fn formats_chapter_numbers_for_paths() {
        assert_eq!(chapter_number(8.0), "8");
        assert_eq!(chapter_number(8.25), "8.25");
        assert_eq!(chapter_number(0.001), "0.001");
        assert_eq!(chapter_number(0.0001), "1.0E-4");
    }
}
