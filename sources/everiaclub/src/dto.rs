use serde::Deserialize;

#[derive(Deserialize)]
pub struct Post {
    pub link: String,
    pub title: Rendered,
    #[serde(default, rename = "_embedded")]
    pub embedded: Option<Embedded>,
}

impl Post {
    #[must_use]
    pub fn thumbnail(&self) -> Option<String> {
        self.embedded
            .as_ref()?
            .featured_media
            .as_ref()?
            .first()
            .map(|media| media.source_url.clone())
    }
}

#[derive(Deserialize)]
pub struct Rendered {
    pub rendered: String,
}

#[derive(Deserialize)]
pub struct Embedded {
    #[serde(default, rename = "wp:featuredmedia")]
    pub featured_media: Option<Vec<FeaturedMedia>>,
}

#[derive(Deserialize)]
pub struct FeaturedMedia {
    #[serde(rename = "source_url")]
    pub source_url: String,
}
