use ext_common::api::{SManga, UpdateStrategy};
use scraper::{Html, Selector};
use serde::Deserialize;
use url::Url;

const STATUS_COMPLETED: i32 = 2;

#[derive(Deserialize)]
pub(crate) struct PostDto {
    pub id: i64,
    pub title: RenderedDto,
    pub content: RenderedDto,
    #[serde(rename = "date_gmt")]
    pub date_gmt: Option<String>,
    #[serde(rename = "_embedded")]
    pub embedded: Option<EmbeddedDto>,
}

#[derive(Deserialize)]
pub(crate) struct PostContentDto {
    pub content: RenderedDto,
}

#[derive(Deserialize)]
pub(crate) struct RenderedDto {
    pub rendered: String,
}

#[derive(Deserialize)]
pub(crate) struct EmbeddedDto {
    #[serde(rename = "wp:term", default)]
    pub terms: Vec<Vec<TermDto>>,
}

#[derive(Deserialize, Clone)]
pub(crate) struct TermDto {
    pub id: i64,
    pub name: String,
}

impl PostDto {
    #[must_use]
    pub(crate) fn to_smanga(&self, image_base_url: &Url) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(unescape_entities(&self.title.rendered)),
            thumbnail_url: self.content.image_urls(image_base_url).first().cloned(),
            genre: self.embedded.as_ref().map(|embedded| {
                embedded
                    .terms
                    .iter()
                    .flatten()
                    .map(|term| term.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            }),
            status: STATUS_COMPLETED,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            ..SManga::default()
        }
    }
}

impl RenderedDto {
    #[must_use]
    pub(crate) fn image_urls(&self, image_base_url: &Url) -> Vec<String> {
        let Ok(selector) = Selector::parse("img[src]") else {
            return Vec::new();
        };
        Html::parse_fragment(&self.rendered)
            .select(&selector)
            .filter_map(|image| image.attr("src").map(str::trim))
            .filter(|src| !src.is_empty())
            .filter_map(|src| image_base_url.join(src).ok())
            .map(Into::into)
            .collect()
    }
}

#[must_use]
pub(crate) fn unescape_entities(rendered: &str) -> String {
    Html::parse_fragment(rendered)
        .root_element()
        .text()
        .collect()
}
