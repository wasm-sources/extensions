use crate::other;
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use chrono::NaiveDateTime;
use ext_common::api::{
    MangaUpdate, MangasPage, Page, SChapter, SManga, STATUS_CANCELLED, STATUS_COMPLETED,
    STATUS_ON_HIATUS, STATUS_ONGOING, STATUS_UNKNOWN, SourceError,
};
use regex::Regex;
use scraper::{Html, Selector};
use serde::Deserialize;
use url::Url;

fn unescape(text: &str) -> String {
    if !text.contains('&') {
        return text.into();
    }
    Html::parse_fragment(&text.replace('<', "&lt;").replace('\r', "&#13;"))
        .root_element()
        .text()
        .collect()
}

#[derive(Deserialize)]
pub(crate) struct WordPress {
    pub id: i32,
}

#[derive(Deserialize)]
pub(crate) struct Listing {
    pub items: Vec<Series>,
    pub has_more: bool,
}

#[derive(Deserialize)]
pub(crate) struct Series {
    id: i32,
    title: String,
    url: String,
    thumbnail: Option<String>,
}

impl Listing {
    pub(crate) fn page(self) -> Result<MangasPage, SourceError> {
        let size = Regex::new(r"-[0-9]+x[0-9]+(\.[a-zA-Z0-9_]+)$").map_err(other)?;
        let mangas = self
            .items
            .into_iter()
            .map(|item| {
                let slug = item
                    .url
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or_default();
                SManga {
                    url: item.id.to_string(),
                    title: Some(unescape(&item.title)),
                    thumbnail_url: item.thumbnail.map(|s| size.replace(&s, "$1").into_owned()),
                    memo: [("slug".into(), slug.into())].into_iter().collect(),
                    ..SManga::default()
                }
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: self.has_more,
        })
    }
}

#[derive(Deserialize)]
struct Term {
    name: String,
}

fn names(terms: Vec<Term>) -> Option<String> {
    let text = terms
        .into_iter()
        .map(|t| t.name)
        .collect::<Vec<_>>()
        .join(", ");
    (!text.is_empty()).then_some(text)
}

#[derive(Deserialize)]
pub(crate) struct Details {
    id: i32,
    title: String,
    slug: String,
    description: Option<String>,
    cover: Option<String>,
    r#type: Option<String>,
    status: Option<String>,
    alternative: Option<String>,
    #[serde(default)]
    genres: Vec<Term>,
    #[serde(default)]
    authors: Vec<Term>,
    #[serde(default)]
    artists: Vec<Term>,
    #[serde(default)]
    chapters: Vec<Chapter>,
}

impl Details {
    pub(crate) fn update(self) -> MangaUpdate {
        let mut description = unescape(self.description.as_deref().unwrap_or_default())
            .trim()
            .to_owned();
        if let Some(alt) = self.alternative.as_ref().filter(|s| !s.trim().is_empty()) {
            if !description.is_empty() {
                description.push_str("\n\n");
            }
            description.push_str("**Alternative Names:**\n- ");
            description.push_str(alt.trim());
        }
        let mut genres = self.genres;
        if let Some(kind) = self.r#type {
            let mut chars = kind.chars();
            let name = chars.next().map_or_else(String::new, |first| {
                format!("{}{}", first.to_uppercase(), chars.as_str())
            });
            genres.insert(0, Term { name });
        }
        let chapters = self
            .chapters
            .into_iter()
            .map(|c| c.chapter(&self.slug))
            .collect();
        let manga = SManga {
            url: self.id.to_string(),
            title: Some(unescape(&self.title)),
            thumbnail_url: self.cover,
            author: names(self.authors),
            artist: names(self.artists),
            genre: names(genres),
            description: Some(description),
            alt_titles: self.alternative.into_iter().collect(),
            status: match self.status.as_deref() {
                Some("on-going") => STATUS_ONGOING,
                Some("completed") => STATUS_COMPLETED,
                Some("on-hold") => STATUS_ON_HIATUS,
                Some("canceled" | "cancelled") => STATUS_CANCELLED,
                _ => STATUS_UNKNOWN,
            },
            memo: [("slug".into(), self.slug.into())].into_iter().collect(),
            initialized: true,
            ..SManga::default()
        };
        MangaUpdate {
            manga,
            chapters,
            related: None,
        }
    }
}

#[derive(Deserialize)]
struct Chapter {
    id: i32,
    name: String,
    slug: String,
    date: Option<String>,
}

impl Chapter {
    fn chapter(self, series: &str) -> SChapter {
        SChapter {
            url: self.id.to_string(),
            name: unescape(&self.name),
            date_upload: self
                .date
                .and_then(|v| NaiveDateTime::parse_from_str(&v, "%Y-%m-%d %H:%M:%S").ok())
                .map_or(0, |v| v.and_utc().timestamp_millis()),
            memo: [
                ("series".into(), series.into()),
                ("slug".into(), self.slug.into()),
            ]
            .into_iter()
            .collect(),
            ..SChapter::default()
        }
    }
}

fn decode(encoded: &str) -> Result<String, SourceError> {
    let value = encoded.split_ascii_whitespace().collect::<String>();
    let bytes = STANDARD
        .decode(&value)
        .or_else(|_| STANDARD_NO_PAD.decode(value))
        .map_err(other)?;
    String::from_utf8(bytes).map_err(other)
}

pub(crate) fn gated(html: &Html) -> Result<bool, SourceError> {
    let selector = Selector::parse(".cf-turnstile, .g-recaptcha").map_err(other)?;
    Ok(html.select(&selector).next().is_some())
}

pub(crate) fn pages(html: &Html) -> Result<Vec<Page>, SourceError> {
    let selector = Selector::parse(".ao-reader-images__img[data-src]").map_err(other)?;
    html.select(&selector)
        .enumerate()
        .map(|(index, element)| {
            let proxy = Url::parse(&decode(element.attr("data-src").unwrap_or_default())?)
                .map_err(other)?;
            if !matches!(proxy.scheme(), "http" | "https") {
                return Err(other("Invalid image proxy URL"));
            }
            let (_, image) = proxy
                .query_pairs()
                .find(|(key, _)| key == "u")
                .ok_or_else(|| other("Missing image proxy parameter u"))?;
            Ok(Page {
                index: i32::try_from(index).map_err(other)?,
                url: String::new(),
                image_url: Some(decode(&image)?),
                music_key: None,
            })
        })
        .collect()
}
