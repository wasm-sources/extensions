use ext_common::api::{SChapter, SManga, UpdateStrategy};
use scraper::Html;
use serde::Deserialize;
use serde_json::Map;

use crate::markdown::MarkdownDescription;

#[derive(Deserialize)]
pub(crate) struct Rendered {
    pub rendered: String,
}

#[derive(Deserialize)]
pub(crate) struct Media {
    #[serde(rename = "source_url")]
    source_url: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Term {
    name: String,
    taxonomy: String,
}

#[derive(Deserialize)]
pub(crate) struct Embedded {
    #[serde(rename = "wp:featuredmedia")]
    featured_media: Option<Vec<Media>>,
    #[serde(rename = "wp:term")]
    terms: Option<Vec<Vec<Term>>>,
}

#[derive(Deserialize)]
pub(crate) struct Post {
    slug: String,
    title: Rendered,
    #[serde(rename = "date_gmt")]
    date_gmt: Option<String>,
    pub content: Option<Rendered>,
    #[serde(rename = "_embedded")]
    embedded: Option<Embedded>,
}

#[derive(Deserialize)]
pub(crate) struct TermId {
    pub id: i64,
}

impl Post {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/{}/", self.slug),
            title: Some(unescape_entities(&self.title.rendered)),
            thumbnail_url: self
                .embedded
                .as_ref()
                .and_then(|embedded| embedded.featured_media.as_ref())
                .and_then(|media| media.first())
                .and_then(|media| media.source_url.clone()),
            ..SManga::default()
        }
    }

    #[must_use]
    pub(crate) fn to_smanga_details(&self) -> SManga {
        let mut manga = self.to_smanga();
        let terms: Vec<&Term> = self
            .embedded
            .as_ref()
            .and_then(|embedded| embedded.terms.as_ref())
            .map_or_else(Vec::new, |lists| lists.iter().flatten().collect());
        let names = |taxonomy: &str| -> Vec<String> {
            terms
                .iter()
                .filter(|term| term.taxonomy == taxonomy)
                .map(|term| unescape_entities(&term.name))
                .collect()
        };
        manga.author = joined(&names("post_tag"));
        manga.genre = joined(&names("category"));
        let series = names("series");
        manga.description = MarkdownDescription::default()
            .field("Serie", &series)
            .build();
        if let Some(value) = joined(&series) {
            manga.extra_info = vec![ext_common::api::ExtraInfo {
                label: "Serie".to_owned(),
                value,
            }];
        }
        manga.status = 2;
        manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
        manga
    }

    #[must_use]
    pub(crate) fn to_schapter(&self) -> SChapter {
        SChapter {
            url: format!("/{}/", self.slug),
            name: "Capítulo".to_owned(),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: self.date_gmt.as_deref().map_or(0, parse_gmt),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

fn joined(names: &[String]) -> Option<String> {
    let joined = names
        .iter()
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    (!joined.is_empty()).then_some(joined)
}

pub(crate) fn unescape_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let sentinel = '\u{E000}';
    let escaped = text.replace('<', &sentinel.to_string());
    let fragment = Html::parse_fragment(&escaped);
    let decoded: String = fragment.root_element().text().collect();
    decoded.replace(sentinel, "<")
}

fn parse_gmt(value: &str) -> i64 {
    use chrono::{NaiveDateTime, TimeZone as _, Utc};
    NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f"))
        .map_or(0, |date| Utc.from_utc_datetime(&date).timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unescapes_entities_without_touching_tags() {
        assert_eq!(
            unescape_entities("Ore no Joukyou Seiseikatsu &laquo;Double Joushi Hen&raquo;"),
            "Ore no Joukyou Seiseikatsu «Double Joushi Hen»"
        );
        assert_eq!(unescape_entities("plain"), "plain");
    }

    #[test]
    fn gmt_dates_are_utc() {
        assert_eq!(parse_gmt("2026-12-01T09:34:44"), 1_796_117_684_000);
        assert_eq!(parse_gmt("2026-12-01T09:34:44.500"), 1_796_117_684_500);
        assert_eq!(parse_gmt("nope"), 0);
    }
}
