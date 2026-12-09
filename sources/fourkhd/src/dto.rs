use serde::Deserialize;

#[derive(Deserialize, Default)]
pub struct Post {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub link: String,
    #[serde(default)]
    pub title: Rendered,
    #[serde(default)]
    pub content: Rendered,
    #[serde(default, rename = "jetpack_featured_media_url")]
    pub jetpack_featured_media_url: Option<String>,
    #[serde(default, rename = "_embedded")]
    pub embedded: Option<Embedded>,
}

#[derive(Deserialize, Default)]
pub struct Rendered {
    #[serde(default)]
    pub rendered: String,
}

#[derive(Deserialize, Default)]
pub struct Embedded {
    #[serde(default, rename = "wp:featuredmedia")]
    pub featured_media: Option<Vec<FeaturedMedia>>,
    #[serde(default, rename = "wp:term")]
    pub terms: Option<Vec<Vec<Term>>>,
}

#[derive(Deserialize, Default)]
pub struct FeaturedMedia {
    #[serde(default, rename = "source_url")]
    pub source_url: String,
}

#[derive(Deserialize, Default)]
pub struct Term {
    #[serde(default)]
    pub name: String,
}
