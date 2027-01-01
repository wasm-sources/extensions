use ext_common::api::{SChapter, SManga};
use ext_common::markdown::MarkdownDescription;
use serde::Deserialize;
use url::Url;

#[derive(Deserialize)]
pub(crate) struct ApiResponse<T> {
    pub data: T,
}

#[derive(Deserialize)]
pub(crate) struct PopularResponse {
    pub ranking: Vec<Ranking>,
}

#[derive(Deserialize)]
pub(crate) struct Ranking {
    pub id: i32,
    title: String,
    #[serde(default, rename = "main_image_url")]
    main_image_url: Option<String>,
}

impl Ranking {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.title.clone()),
            thumbnail_url: self.main_image_url.as_deref().map(strip_two_segments),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct SeriesResponse {
    #[serde(default, rename = "next_page_number")]
    next_page_number: Option<i32>,
    #[serde(default, rename = "next_url")]
    next_url: Option<String>,
    #[serde(default, rename = "official_works")]
    pub official_works: Vec<OfficialWork>,
}

impl SeriesResponse {
    #[must_use]
    pub(crate) fn has_next_page(&self) -> bool {
        self.next_page_number.is_some() || self.next_url.is_some()
    }
}

#[derive(Deserialize)]
pub(crate) struct StoreSearchResponse {
    #[serde(default, rename = "next_page_number")]
    next_page_number: Option<i32>,
    #[serde(default, rename = "next_url")]
    next_url: Option<String>,
    #[serde(default)]
    pub products: Vec<Product>,
}

impl StoreSearchResponse {
    #[must_use]
    pub(crate) fn has_next_page(&self) -> bool {
        self.next_page_number.is_some() || self.next_url.is_some()
    }
}

#[derive(Deserialize)]
pub(crate) struct Product {
    key: String,
    title: String,
    #[serde(default)]
    explanation: Option<String>,
    #[serde(default, rename = "image_url")]
    image_url: Option<String>,
    #[serde(default, rename = "author_name")]
    author_name: Option<String>,
    #[serde(default, rename = "official_work_id")]
    official_work_id: Option<i32>,
}

impl Product {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        let mut memo = serde_json::Map::new();
        if self.official_work_id.is_none() {
            memo.insert(
                "store".to_owned(),
                serde_json::Value::String("1".to_owned()),
            );
        }
        let mut description = MarkdownDescription::default();
        if let Some(explanation) = &self.explanation {
            description.description_html(explanation, "", false);
        }
        SManga {
            url: self
                .official_work_id
                .map_or_else(|| self.key.clone(), |id| id.to_string()),
            title: Some(self.title.clone()),
            description: description.build(),
            author: self.author_name.clone(),
            thumbnail_url: self.image_url.as_deref().map(strip_two_segments),
            memo,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct OfficialWork {
    pub id: i32,
    name: String,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    categories: Option<Vec<Genres>>,
    #[serde(default)]
    magazine: Option<Magazine>,
    #[serde(default)]
    tags: Option<Vec<Genres>>,
    #[serde(default, rename = "store_product_key")]
    pub store_product_key: Option<String>,
    #[serde(default)]
    image: Option<Image>,
}

impl OfficialWork {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        let mut description = MarkdownDescription::default();
        if let Some(raw) = &self.description {
            description.description_html(raw, "", false);
        }
        description.field(
            "掲載誌",
            self.magazine
                .as_ref()
                .map(|magazine| magazine.name.as_str()),
        );
        SManga {
            url: self.id.to_string(),
            title: Some(self.name.clone()),
            description: description.build(),
            author: self.author.clone(),
            extra_info: [("掲載誌", self.magazine.as_ref().map(|v| v.name.clone()))]
                .into_iter()
                .filter_map(|(label, value)| {
                    Some(ext_common::api::ExtraInfo {
                        label: label.into(),
                        value: value.filter(|v| !v.trim().is_empty())?,
                    })
                })
                .collect(),
            genre: genre_names(self.categories.as_ref(), self.tags.as_ref()),
            thumbnail_url: self.image.as_ref().and_then(|image| image.main_big.clone()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Image {
    #[serde(default, rename = "main_big")]
    main_big: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Magazine {
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct Genres {
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct DetailsResponse {
    #[serde(rename = "official_work")]
    pub official_work: OfficialWork,
}

#[derive(Deserialize)]
pub(crate) struct ChapterResponse {
    #[serde(default)]
    pub episodes: Vec<Episodes>,
}

#[derive(Deserialize)]
pub(crate) struct Episodes {
    #[serde(default)]
    pub episode: Option<Episode>,
}

#[derive(Deserialize)]
pub(crate) struct Episode {
    id: i32,
    #[serde(rename = "numbering_title")]
    numbering_title: String,
    #[serde(default, rename = "sub_title")]
    sub_title: Option<String>,
    #[serde(default, rename = "read_start_at")]
    read_start_at: Option<i64>,
    #[serde(default)]
    state: Option<String>,
}

impl Episode {
    #[must_use]
    pub(crate) fn is_locked(&self) -> bool {
        self.state.as_deref() != Some("readable")
    }

    #[must_use]
    pub(crate) fn to_schapter(&self) -> SChapter {
        let lock = if self.is_locked() { "🔒 " } else { "" };
        let subtitle = match &self.sub_title {
            Some(subtitle) if !subtitle.is_empty() => format!(": {subtitle}"),
            _ => String::new(),
        };
        SChapter {
            url: self.id.to_string(),
            content_access: if self.is_locked() {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            name: format!("{lock}{}{subtitle}", self.numbering_title),
            date_upload: self.read_start_at.unwrap_or_default(),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ProductResponse {
    pub product: Product,
    #[serde(default)]
    pub variants: Vec<Variant>,
}

#[derive(Deserialize)]
pub(crate) struct VolumeResponse {
    #[serde(default)]
    pub variants: Vec<Variant>,
}

#[derive(Deserialize)]
pub(crate) struct Variant {
    sku: String,
    name: String,
    #[serde(default, rename = "permit_start_on")]
    permit_start_on: Option<i64>,
    #[serde(default)]
    price: Option<Price>,
    #[serde(default, rename = "purchased_at")]
    purchased_at: Option<i64>,
}

impl Variant {
    #[must_use]
    pub(crate) fn is_locked(&self) -> bool {
        self.purchased_at.is_none() && self.price.as_ref().and_then(|price| price.value) != Some(0)
    }

    #[must_use]
    pub(crate) fn to_schapter(&self) -> SChapter {
        let lock = if self.is_locked() { "🔒 " } else { "" };
        SChapter {
            url: self.sku.clone(),
            content_access: if self.is_locked() {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            name: format!("{lock}{}", self.name),
            date_upload: self.permit_start_on.unwrap_or_default(),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Price {
    #[serde(default)]
    value: Option<i32>,
}

#[derive(Deserialize)]
pub(crate) struct ViewerResponse {
    #[serde(rename = "reading_episode")]
    pub reading_episode: ReadingEpisode,
}

#[derive(Deserialize)]
pub(crate) struct ReadingEpisode {
    #[serde(default)]
    pub pages: Option<Vec<Page>>,
}

#[derive(Deserialize)]
pub(crate) struct Page {
    pub url: String,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default = "default_grid_size", rename = "gridsize")]
    pub grid_size: u32,
}

const fn default_grid_size() -> u32 {
    32
}

#[derive(Deserialize)]
pub(crate) struct CategoryResponse {
    #[serde(default)]
    pub categories: Vec<Category>,
}

#[derive(Deserialize)]
pub(crate) struct Category {
    pub name: String,
}

fn genre_names(categories: Option<&Vec<Genres>>, tags: Option<&Vec<Genres>>) -> Option<String> {
    let names: Vec<&str> = categories
        .into_iter()
        .flatten()
        .chain(tags.into_iter().flatten())
        .map(|genre| genre.name.as_str())
        .collect();
    (!names.is_empty()).then(|| names.join(", "))
}

#[must_use]
pub(crate) fn strip_two_segments(raw: &str) -> String {
    let Ok(mut parsed) = Url::parse(raw) else {
        return raw.to_owned();
    };
    let path = parsed.path().to_owned();
    let mut segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    if segments.len() > 1 {
        segments.remove(1);
    }
    if !segments.is_empty() {
        segments.remove(0);
    }
    parsed.set_path(&format!("/{}", segments.join("/")));
    parsed.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_urls_lose_the_first_two_segments() {
        assert_eq!(
            strip_two_segments(
                "https://public-img-comic.pximg.net/c!/f=webp%3Ajpeg,w=200/images/work_main/ab/1.jpg?2026"
            ),
            "https://public-img-comic.pximg.net/images/work_main/ab/1.jpg?2026"
        );
        assert_eq!(
            strip_two_segments(
                "https://img-comic.pximg.net/c/q90_gridshuffle32:32/images/page/1/a/1.jpg?1"
            ),
            "https://img-comic.pximg.net/images/page/1/a/1.jpg?1"
        );
    }

    #[test]
    fn genres_join_categories_then_tags() {
        let categories = vec![Genres {
            name: "ファンタジー".to_owned(),
        }];
        let tags = vec![
            Genres {
                name: "アクション".to_owned(),
            },
            Genres {
                name: "聖女".to_owned(),
            },
        ];
        assert_eq!(
            genre_names(Some(&categories), Some(&tags)).as_deref(),
            Some("ファンタジー, アクション, 聖女")
        );
        assert_eq!(genre_names(None, None), None);
    }

    #[test]
    fn episodes_are_locked_unless_readable() {
        let episode = Episode {
            id: 1,
            numbering_title: "第2話①".to_owned(),
            sub_title: Some("「聖女信仰」".to_owned()),
            read_start_at: Some(1),
            state: Some("readable".to_owned()),
        };
        assert_eq!(episode.to_schapter().name, "第2話①: 「聖女信仰」");
        assert!(!episode.is_locked());
        let locked = Episode {
            state: None,
            ..episode
        };
        assert_eq!(locked.to_schapter().name, "🔒 第2話①: 「聖女信仰」");
    }

    #[test]
    fn descriptions_keep_paragraph_breaks() {
        let mut description = MarkdownDescription::default();
        description.description_html("<p>a</p><p>b</p>", "", false);
        description.field("掲載誌", Some("誌"));
        assert_eq!(
            description.build().as_deref(),
            Some("a\n\nb\n\n**掲載誌:** 誌")
        );
    }
}
