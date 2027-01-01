use ext_common::api::{SManga, UpdateStrategy};
use scraper::Html;
use serde::Deserialize;

use crate::markdown::MarkdownBuilder;

pub(crate) const LIST_FIELDS: &str = "id,title,categories,yoast_head_json.og_image";
pub(crate) const DETAILS_FIELDS: &str =
    "id,title,date_gmt,yoast_head_json.og_image,_links.wp:term,_embedded";

pub(crate) const TYPES: &[(&str, i32)] = &[
    ("3D", 151),
    ("AI", 929),
    ("Bisexual", 300),
    ("CG/Art", 20),
    ("Furry", 33),
    ("Short Story", 213),
    ("Softcore", 56),
    ("Tentacles", 14),
];

#[derive(Deserialize)]
pub(crate) struct PostDto {
    id: i32,
    title: RenderedDto,
    #[serde(rename = "yoast_head_json")]
    yoast_head: Option<YoastHeadDto>,
}

impl PostDto {
    pub(crate) fn to_s_manga(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.title.text()),
            thumbnail_url: self.yoast_head.as_ref().and_then(YoastHeadDto::cover),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct PostDetailsDto {
    id: i32,
    title: RenderedDto,
    #[serde(rename = "date_gmt")]
    date_gmt: String,
    #[serde(rename = "yoast_head_json")]
    yoast_head: Option<YoastHeadDto>,
    #[serde(rename = "_embedded")]
    embedded: EmbeddedDto,
}

impl PostDetailsDto {
    pub(crate) fn to_s_manga(&self) -> SManga {
        let terms: Vec<&TermDto> = self
            .embedded
            .terms
            .iter()
            .flatten()
            .filter(|term| term.taxonomy == "category")
            .collect();
        let (languages, others): (Vec<&TermDto>, Vec<&TermDto>) = terms
            .into_iter()
            .partition(|term| term.link.contains("/category/languages/"));
        let (types, creators): (Vec<&TermDto>, Vec<&TermDto>) = others
            .into_iter()
            .partition(|term| TYPES.iter().any(|(_, id)| *id == term.id));
        let author = join_names(&creators);
        let genre = join_names(&types);
        let mut builder = MarkdownBuilder::new();
        builder.field(
            "Language",
            &languages.iter().map(|term| term.name()).collect::<Vec<_>>(),
        );
        SManga {
            url: self.id.to_string(),
            title: Some(self.title.text()),
            artist: None,
            author,
            description: builder.build(),
            genre,
            status: 2,
            thumbnail_url: self.yoast_head.as_ref().and_then(YoastHeadDto::cover),
            extra_info: if languages.is_empty() {
                Vec::new()
            } else {
                vec![ext_common::api::ExtraInfo {
                    label: "Language".to_owned(),
                    value: languages
                        .iter()
                        .map(|term| term.name())
                        .collect::<Vec<_>>()
                        .join(", "),
                }]
            },
            language: ext_common::metadata::to_manga_language(
                languages
                    .iter()
                    .filter_map(|term| language_tag_for_id(term.id)),
            ),
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            ..SManga::default()
        }
    }

    #[must_use]
    pub(crate) fn date_gmt(&self) -> &str {
        &self.date_gmt
    }
}

fn join_names(terms: &[&TermDto]) -> Option<String> {
    let joined = terms
        .iter()
        .map(|term| term.name())
        .collect::<Vec<_>>()
        .join(", ");
    (!joined.is_empty()).then_some(joined)
}

#[derive(Deserialize)]
pub(crate) struct PostContentDto {
    pub content: RenderedDto,
}

impl RenderedDto {
    #[must_use]
    pub(crate) fn rendered(&self) -> &str {
        &self.rendered
    }

    #[must_use]
    pub(crate) fn text(&self) -> String {
        unescape_entities(&self.rendered)
    }
}

#[derive(Deserialize)]
pub(crate) struct RenderedDto {
    rendered: String,
}

struct YoastHeadDto {
    og_image: Vec<OgImageDto>,
}

impl<'de> Deserialize<'de> for YoastHeadDto {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let serde_json::Value::Object(map) = value else {
            return Err(serde::de::Error::custom(
                "expected an object for yoast_head_json",
            ));
        };
        let og_image = match map.get("og_image") {
            None | Some(serde_json::Value::Null) => Vec::new(),
            Some(value) => {
                serde_json::from_value(value.clone()).map_err(serde::de::Error::custom)?
            }
        };
        Ok(Self { og_image })
    }
}

impl YoastHeadDto {
    fn cover(&self) -> Option<String> {
        self.og_image
            .first()
            .map(|image| image.url.replacen("http://", "https://", 1))
    }
}

#[derive(Deserialize)]
struct OgImageDto {
    url: String,
}

#[derive(Deserialize)]
struct EmbeddedDto {
    #[serde(rename = "wp:term")]
    terms: Vec<Vec<TermDto>>,
}

#[derive(Deserialize)]
struct TermDto {
    id: i32,
    name: String,
    link: String,
    taxonomy: String,
}

impl TermDto {
    fn name(&self) -> String {
        unescape_entities(&self.name)
    }
}

pub(crate) fn unescape_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let sentinel = '\u{E000}';
    let escaped = input.replace('<', &sentinel.to_string());
    let fragment = Html::parse_fragment(&escaped);
    let decoded: String = fragment.root_element().text().collect();
    decoded.replace(sentinel, "<")
}

fn language_tag_for_id(id: i32) -> Option<&'static str> {
    match id {
        36 => Some("zh"),
        3 => Some("en"),
        716 => Some("fil"),
        63 => Some("fr"),
        786 => Some("hu"),
        471 => Some("id"),
        502 => Some("it"),
        4 => Some("ja"),
        71 => Some("ko"),
        188 => Some("pt"),
        400 => Some("ru"),
        61 => Some("es"),
        493 => Some("sv"),
        73 => Some("th"),
        127 => Some("vi"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unescapes_rendered_titles_and_keeps_angle_brackets() {
        assert_eq!(
            unescape_entities("A &amp; B &#8211; C &lt;tag&gt; <literal>"),
            "A & B \u{2013} C <tag> <literal>"
        );
    }

    #[test]
    fn rewrites_http_covers_to_https() {
        let head: YoastHeadDto =
            serde_json::from_str(r#"{"og_image":[{"url":"http://x/1.jpg"}]}"#).unwrap();
        assert_eq!(head.cover().unwrap(), "https://x/1.jpg");
    }

    #[test]
    fn parses_a_post_list_item() {
        let post: PostDto = serde_json::from_str(
            r#"{"id":7,"title":{"rendered":"A &amp; B"},"categories":[3],"yoast_head_json":{"og_image":[{"url":"https://x/1.jpg"}]}}"#,
        )
        .unwrap();
        let manga = post.to_s_manga();
        assert_eq!(manga.url, "7");
        assert_eq!(manga.title.unwrap(), "A & B");
        assert_eq!(manga.thumbnail_url.unwrap(), "https://x/1.jpg");
    }
}
