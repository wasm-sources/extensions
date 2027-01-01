use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct BloggerDto {
    pub feed: BloggerFeedDto,
}

#[derive(Deserialize)]
pub(crate) struct BloggerFeedDto {
    #[serde(default)]
    pub category: Vec<BloggerCategoryDto>,
    #[serde(default)]
    pub entry: Vec<BloggerFeedEntryDto>,
}

#[derive(Deserialize)]
pub(crate) struct BloggerFeedEntryDto {
    pub published: BloggerTextDto,
    #[serde(default)]
    pub category: Vec<BloggerCategoryDto>,
    pub title: BloggerTextDto,
    pub content: BloggerTextDto,
    pub link: Vec<BloggerLinkDto>,
}

#[derive(Deserialize)]
pub(crate) struct BloggerLinkDto {
    pub rel: String,
    pub href: String,
}

#[derive(Clone, Deserialize)]
pub(crate) struct BloggerCategoryDto {
    pub term: String,
}

#[derive(Deserialize)]
pub(crate) struct BloggerTextDto {
    #[serde(rename = "$t")]
    pub t: String,
}
