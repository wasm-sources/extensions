use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct Entry {
    pub link: String,
    pub title: Rendered,
    #[serde(flatten)]
    pub media: Media,
}

#[derive(Deserialize)]
pub(crate) struct SearchResult {
    pub id: i32,
    pub title: String,
    pub url: String,
    pub subtype: Subtype,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Subtype {
    Page,
    Post,
}

impl Subtype {
    pub(crate) fn endpoint(self) -> &'static str {
        match self {
            Self::Page => "pages",
            Self::Post => "posts",
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Cover {
    pub id: i32,
    #[serde(flatten)]
    pub media: Media,
}

#[derive(Deserialize)]
pub(crate) struct Details {
    pub date_gmt: String,
    pub title: Rendered,
    #[serde(flatten)]
    pub media: Media,
}

#[derive(Deserialize)]
pub(crate) struct Rendered {
    pub rendered: String,
}

#[derive(Deserialize)]
pub(crate) struct Media {
    #[serde(rename = "_embedded")]
    embedded: Option<Embedded>,
}

impl Media {
    pub(crate) fn cover(self) -> Option<String> {
        let first = self.embedded?.featured?.into_iter().next()?;
        first
            .details
            .and_then(|d| d.sizes?.large)
            .map(|s| s.source_url)
            .or(first.source_url)
    }
}

#[derive(Deserialize)]
struct Embedded {
    #[serde(rename = "wp:featuredmedia")]
    featured: Option<Vec<Featured>>,
}

#[derive(Deserialize)]
struct Featured {
    source_url: Option<String>,
    #[serde(rename = "media_details")]
    details: Option<MediaDetails>,
}

#[derive(Deserialize)]
struct MediaDetails {
    sizes: Option<Sizes>,
}

#[derive(Deserialize)]
struct Sizes {
    large: Option<Size>,
}

#[derive(Deserialize)]
struct Size {
    source_url: String,
}

#[derive(Deserialize)]
pub(crate) struct Tag {
    pub id: i32,
    pub name: String,
}
