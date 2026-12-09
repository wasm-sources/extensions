use serde::Deserialize;

#[derive(Deserialize)]
pub struct BloggerDto {
    pub feed: BloggerFeedDto,
}

#[derive(Deserialize)]
pub struct BloggerFeedDto {
    #[serde(default)]
    pub category: Vec<BloggerCategoryDto>,
    #[serde(default)]
    pub entry: Vec<BloggerFeedEntryDto>,
}

#[derive(Deserialize)]
pub struct BloggerFeedEntryDto {
    pub published: BloggerTextDto,
    #[serde(default)]
    pub category: Vec<BloggerCategoryDto>,
    pub title: BloggerTextDto,
    pub content: BloggerTextDto,
    pub link: Vec<BloggerLinkDto>,
}

#[derive(Deserialize)]
pub struct BloggerLinkDto {
    pub rel: String,
    pub href: String,
}

#[derive(Clone, Deserialize)]
pub struct BloggerCategoryDto {
    pub term: String,
}

#[derive(Deserialize)]
pub struct BloggerTextDto {
    #[serde(rename = "$t")]
    pub t: String,
}
