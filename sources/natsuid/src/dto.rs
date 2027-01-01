use std::collections::HashSet;

use ext_common::api::SManga;
use ext_common::metadata::comic_type_language;
use scraper::Html;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Term {
    pub name: String,
    pub slug: String,
    pub taxonomy: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Manga {
    pub id: i64,
    pub slug: String,
    pub title: Rendered,
    pub content: Rendered,
    #[serde(default, alias = "metadata")]
    pub meta: Option<MangaMeta>,
    #[serde(rename = "_embedded")]
    pub embedded: Embedded,
    #[serde(default, rename = "yoast_head_json")]
    pub yoast: Option<Yoast>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Rendered {
    pub rendered: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct MangaMeta {
    #[serde(default)]
    pub meta: Option<InnerMeta>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct InnerMeta {
    #[serde(default, rename = "alternative_title")]
    pub alternative_title: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Embedded {
    #[serde(default, rename = "wp:featuredmedia")]
    pub featured_media: Option<Vec<FeaturedMedia>>,
    #[serde(rename = "wp:term")]
    pub terms: Vec<Vec<Term>>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct FeaturedMedia {
    #[serde(default)]
    pub source_url: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Yoast {
    #[serde(default)]
    pub og_image: Option<Vec<OgImage>>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct OgImage {
    pub url: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct MangaUrl {
    pub id: i64,
    pub slug: String,
}

impl Embedded {
    fn terms(&self, taxonomy: &str) -> Vec<String> {
        self.terms
            .iter()
            .find(|group| group.first().is_some_and(|term| term.taxonomy == taxonomy))
            .map_or_else(Vec::new, |group| {
                group.iter().map(|term| term.name.clone()).collect()
            })
    }
}

impl Manga {
    #[must_use]
    pub(crate) fn is_novel(&self) -> bool {
        self.embedded
            .terms("type")
            .iter()
            .any(|name| name == "Novel")
    }

    #[must_use]
    pub(crate) fn to_manga(&self) -> SManga {
        let title = unescape(&self.title.rendered);
        let mut description = wholetext(&self.content.rendered).trim().to_owned();
        let alt_titles = self.alt_titles(&title);
        if !alt_titles.is_empty() {
            if !description.is_empty() {
                description.push_str("\n\n");
            }
            description.push_str("Alternative Names:\n");
            let lines: Vec<String> = alt_titles.iter().map(|name| format!("- {name}")).collect();
            description.push_str(&lines.join("\n"));
        }
        let original_language = self
            .embedded
            .terms("type")
            .iter()
            .find_map(|term| comic_type_language(term))
            .map(str::to_owned);
        let mut memo = Map::new();
        memo.insert("id".to_owned(), json!(self.id));
        SManga {
            url: serde_json::to_string(&MangaUrl {
                id: self.id,
                slug: self.slug.clone(),
            })
            .unwrap_or_default(),
            title: Some(title),
            description: non_empty(description.trim().to_owned()),
            alt_titles,
            thumbnail_url: self.thumbnail(),
            author: Some(self.embedded.terms("series-author").join(", ")),
            artist: Some(self.embedded.terms("artist").join(", ")),
            genre: non_empty(self.genres().join(", ")),
            original_language,
            status: self.status(),
            memo,
            initialized: true,
            ..SManga::default()
        }
    }

    fn alt_titles(&self, title: &str) -> Vec<String> {
        let raw = self
            .meta
            .as_ref()
            .and_then(|meta| meta.meta.as_ref())
            .and_then(|inner| inner.alternative_title.as_deref())
            .unwrap_or_default();
        let mut seen = HashSet::new();
        raw.split(',')
            .map(|part| unescape(part.trim()))
            .filter(|part| !part.is_empty() && !part.eq_ignore_ascii_case(title))
            .filter(|part| seen.insert(part.clone()))
            .collect()
    }

    fn thumbnail(&self) -> Option<String> {
        self.embedded
            .featured_media
            .as_ref()
            .and_then(|media| media.first())
            .and_then(|media| media.source_url.clone())
            .or_else(|| {
                self.yoast
                    .as_ref()
                    .and_then(|yoast| yoast.og_image.as_ref())
                    .and_then(|images| images.first())
                    .map(|image| image.url.clone())
            })
    }

    fn genres(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        self.embedded
            .terms("genre")
            .into_iter()
            .chain(self.embedded.terms("type"))
            .filter(|name| seen.insert(name.clone()))
            .collect()
    }

    fn status(&self) -> i32 {
        let statuses = self.embedded.terms("status");
        let has = |name: &str| statuses.iter().any(|status| status == name);
        if has("Ongoing") {
            1
        } else if has("Completed") {
            2
        } else if has("Cancelled") {
            5
        } else if has("On Hiatus") {
            6
        } else {
            0
        }
    }
}

fn non_empty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

fn unescape(text: &str) -> String {
    Html::parse_fragment(text)
        .root_element()
        .text()
        .collect::<String>()
}

fn wholetext(html: &str) -> String {
    let frag = Html::parse_fragment(html);
    let mut out = String::new();
    for node in frag.root_element().descendants() {
        match node.value() {
            scraper::Node::Text(t) => out.push_str(t),
            scraper::Node::Element(el) if el.name().eq_ignore_ascii_case("br") => out.push('\n'),
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Element(_)
            | scraper::Node::ProcessingInstruction(_) => {}
        }
    }
    out
}

pub(crate) fn memo_id(memo: &Map<String, Value>) -> Option<String> {
    memo.get("id").map(|value| match value {
        Value::String(text) => text.clone(),
        other @ (Value::Null
        | Value::Bool(_)
        | Value::Number(_)
        | Value::Array(_)
        | Value::Object(_)) => other.to_string(),
    })
}
