use ext_common::api::{SManga, SourceError};
use serde::Deserialize;
use url::Url;

use crate::html::unescape_entities;
use crate::markdown;

#[derive(Deserialize)]
pub(crate) struct SeriesDto {
    pub slug: String,
    title: Rendered,
    #[serde(default)]
    content: Option<Rendered>,
    #[serde(rename = "_embedded", default)]
    embedded: Option<Embedded>,
}

#[derive(Deserialize)]
struct Rendered {
    rendered: String,
}

#[derive(Deserialize, Default)]
struct Embedded {
    #[serde(rename = "wp:featuredmedia", default)]
    featured_media: Vec<Media>,
    #[serde(rename = "wp:term", default)]
    terms: Vec<Vec<Term>>,
}

#[derive(Deserialize)]
struct Media {
    source_url: String,
}

#[derive(Deserialize)]
struct Term {
    name: String,
}

pub(crate) fn parse_series(body: &[u8]) -> Result<Vec<SeriesDto>, SourceError> {
    serde_json::from_slice(body).map_err(|error| SourceError::Other(error.to_string()))
}

impl SeriesDto {
    pub(crate) fn name(&self) -> String {
        unescape_entities(&self.title.rendered)
    }

    pub(crate) fn to_manga(&self, base: &Url) -> SManga {
        let thumbnail_url = self
            .embedded
            .as_ref()
            .and_then(|embedded| embedded.featured_media.first())
            .map(|media| media.source_url.clone());
        let genres: Vec<String> = self.embedded.as_ref().map_or_else(Vec::new, |embedded| {
            embedded
                .terms
                .iter()
                .flatten()
                .map(|term| unescape_entities(&term.name))
                .collect()
        });
        let genre = joined(&genres);
        let description = self
            .content
            .as_ref()
            .filter(|content| !content.rendered.contains("patron_only"))
            .and_then(|content| markdown::description(&content.rendered, base));
        SManga {
            url: format!("/series/{}/", self.slug),
            title: Some(self.name()),
            description,
            genre,
            thumbnail_url,
            ..SManga::default()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_series_with_embedded_media_and_terms() {
        let body = br#"[{
            "id": 1,
            "slug": "one",
            "title": {"rendered": "One &amp; Two"},
            "content": {"rendered": "<p>Hello</p>"},
            "_embedded": {
                "wp:featuredmedia": [{"source_url": "https://example.test/cover.webp"}],
                "wp:term": [[{"name": "specials"}], []]
            }
        }]"#;
        let series = parse_series(body).unwrap();
        assert_eq!(series.len(), 1);
        let base = Url::parse("https://example.test").unwrap();
        let manga = series.first().unwrap().to_manga(&base);
        assert_eq!(manga.url, "/series/one/");
        assert_eq!(manga.title.as_deref(), Some("One & Two"));
        assert_eq!(manga.genre.as_deref(), Some("specials"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://example.test/cover.webp")
        );
        assert_eq!(manga.description.as_deref(), Some("Hello"));
    }

    #[test]
    fn patron_only_content_has_no_description() {
        let body = br#"[{"id": 2, "slug": "two", "title": {"rendered": "Two"},
            "content": {"rendered": "<div class=\"patron_only_banner\">x</div>"}}]"#;
        let series = parse_series(body).unwrap();
        let base = Url::parse("https://example.test").unwrap();
        assert_eq!(series.first().unwrap().to_manga(&base).description, None);
    }
}
