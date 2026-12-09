use ext_common::api::{SChapter, SManga};
use serde::Deserialize;
use url::Url;

#[derive(Deserialize)]
pub struct ApiResponse<T> {
    pub data: T,
}

#[derive(Deserialize)]
pub struct PopularResponse {
    pub ranking: Vec<Ranking>,
}

#[derive(Deserialize)]
pub struct Ranking {
    pub id: i32,
    title: String,
    #[serde(default, rename = "main_image_url")]
    main_image_url: Option<String>,
}

impl Ranking {
    #[must_use]
    pub fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.title.clone()),
            thumbnail_url: self.main_image_url.as_deref().map(strip_two_segments),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub struct SeriesResponse {
    #[serde(default, rename = "next_page_number")]
    next_page_number: Option<i32>,
    #[serde(default, rename = "next_url")]
    next_url: Option<String>,
    #[serde(default, rename = "official_works")]
    pub official_works: Vec<OfficialWork>,
}

impl SeriesResponse {
    #[must_use]
    pub fn has_next_page(&self) -> bool {
        self.next_page_number.is_some() || self.next_url.is_some()
    }
}

#[derive(Deserialize)]
pub struct StoreSearchResponse {
    #[serde(default, rename = "next_page_number")]
    next_page_number: Option<i32>,
    #[serde(default, rename = "next_url")]
    next_url: Option<String>,
    #[serde(default)]
    pub products: Vec<Product>,
}

impl StoreSearchResponse {
    #[must_use]
    pub fn has_next_page(&self) -> bool {
        self.next_page_number.is_some() || self.next_url.is_some()
    }
}

#[derive(Deserialize)]
pub struct Product {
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
    pub fn to_smanga(&self) -> SManga {
        let mut memo = serde_json::Map::new();
        if self.official_work_id.is_none() {
            memo.insert(
                "store".to_owned(),
                serde_json::Value::String("1".to_owned()),
            );
        }
        SManga {
            url: self
                .official_work_id
                .map_or_else(|| self.key.clone(), |id| id.to_string()),
            title: Some(self.title.clone()),
            description: self.explanation.as_deref().map(html_text),
            author: self.author_name.clone(),
            thumbnail_url: self.image_url.as_deref().map(strip_two_segments),
            memo,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub struct OfficialWork {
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
    pub fn to_smanga(&self) -> SManga {
        let mut description = String::new();
        if let Some(raw) = &self.description {
            description.push_str(&html_text(raw));
        }
        if let Some(name) = self
            .magazine
            .as_ref()
            .map(|magazine| magazine.name.as_str())
            && !name.is_empty()
        {
            description.push_str("\n\nMagazine: ");
            description.push_str(name);
        }
        let categories = self.categories.as_ref().map(|categories| {
            categories
                .iter()
                .map(|category| category.name.clone())
                .collect::<Vec<_>>()
                .join(", ")
        });
        let tags = self.tags.as_ref().map(|tags| {
            tags.iter()
                .map(|tag| tag.name.clone())
                .collect::<Vec<_>>()
                .join(", ")
        });
        SManga {
            url: self.id.to_string(),
            title: Some(self.name.clone()),
            description: Some(description),
            author: self.author.clone(),
            genre: Some(combine_genres(categories, tags)),
            thumbnail_url: self.image.as_ref().and_then(|image| image.main_big.clone()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub struct Image {
    #[serde(default, rename = "main_big")]
    main_big: Option<String>,
}

#[derive(Deserialize)]
pub struct Magazine {
    name: String,
}

#[derive(Deserialize)]
pub struct Genres {
    name: String,
}

#[derive(Deserialize)]
pub struct DetailsResponse {
    #[serde(rename = "official_work")]
    pub official_work: OfficialWork,
}

#[derive(Deserialize)]
pub struct ChapterResponse {
    #[serde(default)]
    pub episodes: Vec<Episodes>,
}

#[derive(Deserialize)]
pub struct Episodes {
    #[serde(default)]
    pub episode: Option<Episode>,
}

#[derive(Deserialize)]
pub struct Episode {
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
    pub fn is_locked(&self) -> bool {
        self.state.as_deref() != Some("readable")
    }

    #[must_use]
    pub fn to_schapter(&self) -> SChapter {
        let lock = if self.is_locked() { "🔒 " } else { "" };
        let subtitle = match &self.sub_title {
            Some(subtitle) if !subtitle.is_empty() => format!(": {subtitle}"),
            _ => String::new(),
        };
        SChapter {
            url: self.id.to_string(),
            name: format!("{lock}{}{subtitle}", self.numbering_title),
            date_upload: self.read_start_at.unwrap_or_default(),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub struct ProductResponse {
    pub product: Product,
    #[serde(default)]
    pub variants: Vec<Variant>,
}

#[derive(Deserialize)]
pub struct VolumeResponse {
    #[serde(default)]
    pub variants: Vec<Variant>,
}

#[derive(Deserialize)]
pub struct Variant {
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
    pub fn is_locked(&self) -> bool {
        self.purchased_at.is_none() && self.price.as_ref().and_then(|price| price.value) != Some(0)
    }

    #[must_use]
    pub fn to_schapter(&self) -> SChapter {
        let lock = if self.is_locked() { "🔒 " } else { "" };
        SChapter {
            url: self.sku.clone(),
            name: format!("{lock}{}", self.name),
            date_upload: self.permit_start_on.unwrap_or_default(),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub struct Price {
    #[serde(default)]
    value: Option<i32>,
}

#[derive(Deserialize)]
pub struct ViewerResponse {
    #[serde(rename = "reading_episode")]
    pub reading_episode: ReadingEpisode,
}

#[derive(Deserialize)]
pub struct ReadingEpisode {
    #[serde(default)]
    pub pages: Option<Vec<Page>>,
}

#[derive(Deserialize)]
pub struct Page {
    pub url: String,
}

#[derive(Deserialize)]
pub struct CategoryResponse {
    #[serde(default)]
    pub categories: Vec<Category>,
}

#[derive(Deserialize)]
pub struct Category {
    pub name: String,
}

fn html_text(raw: &str) -> String {
    let fragment = scraper::Html::parse_fragment(raw);
    let mut out = String::new();
    append_element(fragment.root_element(), &mut out);
    normalize(&out)
}

fn append_element(element: scraper::ElementRef<'_>, out: &mut String) {
    for node in element.children() {
        match node.value() {
            scraper::Node::Text(text) => out.push_str(&text.text),
            scraper::Node::Element(inner) if inner.name() == "br" => out.push(' '),
            _ => {
                if let Some(child) = scraper::ElementRef::wrap(node) {
                    let block = is_block(child.value().name());
                    append_element(child, out);
                    if block {
                        out.push(' ');
                    }
                }
            }
        }
    }
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "div"
            | "dl"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "li"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "ul"
    )
}

fn normalize(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    for character in raw.chars() {
        if matches!(
            character,
            ' ' | '\t' | '\n' | '\r' | '\u{000C}' | '\u{00A0}'
        ) {
            pending_space = !out.is_empty();
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(character);
        }
    }
    out
}

fn combine_genres(categories: Option<String>, tags: Option<String>) -> String {
    match categories {
        Some(categories) => format!("{categories}{}", tags.unwrap_or_else(|| "null".to_owned())),
        None => tags.unwrap_or_else(|| "null".to_owned()),
    }
}

#[must_use]
pub fn strip_two_segments(raw: &str) -> String {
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
    fn genre_concatenation_keeps_the_original_bug() {
        assert_eq!(
            combine_genres(
                Some("ファンタジー, アクション".to_owned()),
                Some("聖女".to_owned())
            ),
            "ファンタジー, アクション聖女"
        );
        assert_eq!(combine_genres(None, Some("聖女".to_owned())), "聖女");
        assert_eq!(combine_genres(None, None), "null");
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
    fn description_html_is_flattened() {
        assert_eq!(html_text("a<br>b <b>c</b>"), "a b c");
    }
}
