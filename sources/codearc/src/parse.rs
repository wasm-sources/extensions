use super::{MangaUpdate, MangasPage, Response, SChapter, SManga, SourceError, Url, error};
use chrono::DateTime;
use ext_common::api::{STATUS_COMPLETED, STATUS_ONGOING, STATUS_UNKNOWN};
use ext_common::markdown::MarkdownDescription;
use scraper::{Html, Selector};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;

fn css(s: &str) -> Result<Selector, SourceError> {
    Selector::parse(s).map_err(error)
}

pub(crate) fn list(response: &Response, popular: Option<i32>) -> Result<MangasPage, SourceError> {
    let doc = Html::parse_document(&response.text());
    let base = Url::parse(&response.url).map_err(error)?;
    let (links, title) = if popular.is_some() {
        ("a.group.relative.min-w-0[href]", "div.truncate.text-base")
    } else {
        ("a.group.overflow-hidden[href]", "div.line-clamp-2")
    };
    let title = css(title)?;
    let img = css("img")?;
    let mut mangas = Vec::new();
    for link in doc.select(&css(links)?) {
        let text = link
            .select(&title)
            .next()
            .ok_or_else(|| error("Missing manga title"))?
            .text()
            .collect::<String>();
        mangas.push(SManga {
            url: base
                .join(link.attr("href").unwrap_or_default())
                .map_err(error)?
                .path()
                .into(),
            title: Some(text.split_whitespace().collect::<Vec<_>>().join(" ")),
            thumbnail_url: link
                .select(&img)
                .next()
                .and_then(|i| i.attr("src"))
                .and_then(|s| base.join(s).ok())
                .map(Into::into),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: popular.is_none_or(|p| p < 5)
            && doc
                .select(&css(r#"[aria-label="Pagina siguiente"]:not([disabled])"#)?)
                .next()
                .is_some(),
    })
}

#[derive(Deserialize)]
struct Search {
    items: Vec<SearchItem>,
}
#[derive(Deserialize)]
struct SearchItem {
    slug: String,
    titulo: String,
    portada: Option<String>,
}

pub(crate) fn search(body: &[u8]) -> Result<MangasPage, SourceError> {
    let found: Search = serde_json::from_slice(body).map_err(error)?;
    Ok(MangasPage {
        mangas: found
            .items
            .into_iter()
            .map(|item| SManga {
                url: format!("/{}", item.slug),
                title: Some(item.titulo),
                thumbnail_url: item.portada,
                ..SManga::default()
            })
            .collect(),
        has_next_page: false,
    })
}

#[derive(Deserialize)]
struct Related {
    href: String,
    titulo: String,
    portada: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Details {
    manga_slug_value: String,
    titulo: String,
    portada_url: String,
    estado_key: String,
    artista_data: Vec<Name>,
    tags_data: Vec<Name>,
    sipnosis: String,
    chapters: Vec<Chapter>,
}
#[derive(Deserialize)]
struct Name {
    name: String,
}
#[derive(Deserialize)]
struct Chapter {
    numero: String,
    titulo: Option<String>,
    created_at: String,
}

fn find<T: DeserializeOwned>(value: &Value, key: &str) -> Option<T> {
    match value {
        Value::Object(map) if map.contains_key(key) => T::deserialize(value).ok(),
        Value::Array(items) if items.first()?.get(key).is_some() && key == "href" => {
            T::deserialize(value).ok()
        }
        Value::Object(map) => map.values().find_map(|v| find(v, key)),
        Value::Array(items) => items.iter().find_map(|v| find(v, key)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

fn extract<T: DeserializeOwned>(body: &str, key: &str) -> Option<T> {
    body.lines()
        .filter(|line| line.contains(key))
        .find_map(|line| {
            let (_, json) = line.split_once(':')?;
            find(&serde_json::from_str(json).ok()?, key)
        })
}

pub(crate) fn related(body: &str) -> Result<Vec<SManga>, SourceError> {
    extract::<Vec<Related>>(body, "href")
        .unwrap_or_default()
        .into_iter()
        .map(|item| {
            Ok(SManga {
                url: Url::parse(&item.href).map_err(error)?.path().into(),
                title: Some(item.titulo),
                thumbnail_url: Some(item.portada),
                ..SManga::default()
            })
        })
        .collect()
}

fn names(items: Vec<Name>) -> Option<String> {
    let joined = items
        .into_iter()
        .map(|n| n.name)
        .collect::<Vec<_>>()
        .join(", ");
    (!joined.is_empty()).then_some(joined)
}

fn cover(path: &str) -> Result<String, SourceError> {
    let (sub, path) = path.strip_prefix("r2://data/").map_or_else(
        || ("cdn", path.strip_prefix("/uploads/").unwrap_or(path)),
        |p| ("data", p),
    );
    let mut url = Url::parse(&format!("https://{sub}.codearctraducciones.com")).map_err(error)?;
    url.path_segments_mut()
        .map_err(|()| error("Invalid cover URL"))?
        .extend(path.split('/'));
    Ok(url.into())
}

fn synopsis<'a>(body: &'a str, value: &'a str) -> &'a str {
    if let Some(id) = value.strip_prefix('$')
        && !id.is_empty()
        && id.bytes().all(|b| b.is_ascii_hexdigit())
        && let Some((_, rest)) = body.split_once(&format!("\n{id}:T"))
        && let Some((len, text)) = rest.split_once(',')
        && let Ok(size) = usize::from_str_radix(len, 16)
        && let Some(text) = text.get(..size)
    {
        return text;
    }
    value.strip_prefix("$$").map_or(value, |_| &value[1..])
}

pub(crate) fn details(body: &str, url: String) -> Result<Option<MangaUpdate>, SourceError> {
    let Some(data) = extract::<Details>(body, "mangaSlugValue") else {
        return Ok(None);
    };
    let mut description = MarkdownDescription::default();
    description.description_text(synopsis(body, &data.sipnosis));
    let artist = names(data.artista_data);
    let chapters = data
        .chapters
        .into_iter()
        .map(|ch| SChapter {
            url: format!("/reader/{}/{}/cascade", data.manga_slug_value, ch.numero),
            name: ch
                .titulo
                .filter(|t| t != &data.titulo)
                .unwrap_or_else(|| format!("Capítulo {}", ch.numero)),
            number: ch
                .numero
                .parse::<f64>()
                .ok()
                .map(ext_common::metadata::chapter_number_string),
            chapter_number: ch.numero.parse().unwrap_or(-1.0),
            date_upload: DateTime::parse_from_rfc3339(&ch.created_at)
                .map_or(0, |date| date.timestamp_millis()),
            ..SChapter::default()
        })
        .collect();
    let manga = SManga {
        url,
        title: Some(data.titulo),
        thumbnail_url: Some(cover(&data.portada_url)?),
        author: artist.clone(),
        artist,
        description: description.build(),
        genre: names(data.tags_data),
        initialized: true,
        status: match data.estado_key.as_str() {
            "FINALIZADO" => STATUS_COMPLETED,
            "EN_EMISION" => STATUS_ONGOING,
            _ => STATUS_UNKNOWN,
        },
        ..SManga::default()
    };
    Ok(Some(MangaUpdate {
        manga,
        chapters,
        related: None,
    }))
}
