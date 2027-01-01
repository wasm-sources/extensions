mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, TriState, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, document_base, jsoup_text, parse_selector, select_first};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 3_633_164_010_012_574_936;
const BASE_URL: &str = "https://www.quadrinhosdesexo.com";
const HIDDEN_CATEGORIES: &[i32] = &[1107, 661, 1292, 2360, 3387];
const FILTER_HINT: &str = "Toque em 'Redefinir' para carregar os filtros";

#[derive(Clone, Deserialize)]
struct PostDto {
    slug: String,
    link: String,
    title: Rendered,
    yoast_head_json: Option<YoastDto>,
}

#[derive(Clone, Deserialize)]
struct Rendered {
    rendered: String,
}

#[derive(Clone, Deserialize)]
struct YoastDto {
    og_image: Option<Vec<ImageDto>>,
}

#[derive(Clone, Deserialize)]
struct ImageDto {
    url: String,
}

#[derive(Clone, Deserialize)]
struct CategoryDto {
    id: i32,
    name: String,
    count: i32,
}

impl PostDto {
    fn into_manga(self) -> SManga {
        let title = decode_entities(&self.title.rendered);
        SManga {
            url: self.slug,
            title: Some(title),
            thumbnail_url: self
                .yoast_head_json
                .and_then(|yoast| yoast.og_image)
                .and_then(|images| images.first().map(|image| image.url.clone())),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

pub struct QuadrinhosDeSexo {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    categories: Mutex<Option<Vec<CategoryDto>>>,
}

impl QuadrinhosDeSexo {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Quadrinhos de Sexo".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Quadrinhos de Sexo ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            categories: Mutex::new(None),
        }
    }

    fn host() -> &'static str {
        "www.quadrinhosdesexo.com"
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = document_base(&document, &response.url)?;
        Ok((document, base))
    }

    async fn get_json(&self, url: &str) -> Result<(String, Option<String>), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let total = response.header("X-WP-TotalPages").map(str::to_owned);
        Ok((response.text(), total))
    }

    async fn load_categories(&self) -> Result<Vec<CategoryDto>, SourceError> {
        if let Some(cached) = self.categories.lock().ok().and_then(|guard| guard.clone()) {
            return Ok(cached);
        }
        let first_url = categories_url(1);
        let (body, total) = self.get_json(&first_url).await?;
        let total = total
            .and_then(|total| total.parse::<i32>().ok())
            .ok_or_else(|| SourceError::Other("missing X-WP-TotalPages".to_owned()))?;
        let mut categories: Vec<CategoryDto> =
            serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))?;
        for page in 2..=total {
            let (body, _) = self.get_json(&categories_url(page)).await?;
            let page_items: Vec<CategoryDto> = serde_json::from_str(&body)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            categories.extend(page_items);
        }
        categories
            .retain(|category| category.count > 0 && !HIDDEN_CATEGORIES.contains(&category.id));
        if let Ok(mut guard) = self.categories.lock() {
            *guard = Some(categories.clone());
        }
        Ok(categories)
    }

    fn cached_categories(&self) -> Option<Vec<CategoryDto>> {
        self.categories.lock().ok().and_then(|guard| guard.clone())
    }
}

#[async_trait]
impl Source for QuadrinhosDeSexo {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_query(page, "", None).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut included = Vec::new();
        let mut excluded = Vec::new();
        if filters.iter().any(|change| change.position == 0) {
            let categories = self.load_categories().await?;
            collect_categories(filters, &categories, &mut included, &mut excluded);
        }
        self.search_query(page, query, Some((included, excluded)))
            .await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(categories) = self.cached_categories() {
            return Ok(vec![Filter::Group {
                name: "Categorias".to_owned(),
                filters: categories
                    .into_iter()
                    .map(|category| Filter::TriState {
                        name: decode_entities(&category.name),
                        default: TriState::Ignore,
                    })
                    .collect(),
            }]);
        }
        let _preload = self.load_categories().await;
        Ok(vec![Filter::Header {
            name: FILTER_HINT.to_owned(),
        }])
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}/{}/", manga.url);
        let (document, _) = self.get_document(&url).await?;
        let is_preview =
            select_first(&document, ".cn-links a.cat[href*='/category/area-vip/']")?.is_some();
        let published = select_first(&document, "meta[property='article:published_time']")?
            .and_then(|meta| meta.attr("content"))
            .map_or(0, parse_instant);
        let mut details = parse_details(&document, &manga.url)?;
        details.url.clone_from(&manga.url);
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![SChapter {
                url: manga.url,
                name: if is_preview {
                    "Prévia"
                } else {
                    "Capítulo Único"
                }
                .to_owned(),
                chapter_number: -1.0,
                scanlator: None,
                date_upload: published,
                memo: Map::new(),
                ..Default::default()
            }],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}/{}/", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/{}/", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{BASE_URL}/{}/", chapter.url);
        let (document, base) = self.get_document(&url).await?;
        let selector = parse_selector(".cn-texts .gallery img")?;
        Ok(document
            .select(&selector)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(largest_image_url(image, &base)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}

impl QuadrinhosDeSexo {
    async fn search_query(
        &self,
        page: i32,
        query: &str,
        categories: Option<(Vec<i32>, Vec<i32>)>,
    ) -> Result<MangasPage, SourceError> {
        let (included, mut excluded) = categories.unwrap_or_default();
        excluded.extend_from_slice(HIDDEN_CATEGORIES);
        let mut url = format!("{BASE_URL}/wp-json/wp/v2/posts?page={page}&per_page=40");
        if query.trim().is_empty() {
            url.push_str("&orderby=modified");
        } else {
            url.push_str("&search=");
            url.push_str(&encode_query(query.trim()));
            url.push_str("&orderby=relevance");
        }
        if !included.is_empty() {
            url.push_str("&categories%5Bterms%5D=");
            url.push_str(&encode_query(
                &included
                    .iter()
                    .map(i32::to_string)
                    .collect::<Vec<_>>()
                    .join(","),
            ));
            url.push_str("&categories%5Boperator%5D=AND");
        }
        url.push_str("&categories_exclude=");
        url.push_str(&encode_query(
            &excluded
                .iter()
                .map(i32::to_string)
                .collect::<Vec<_>>()
                .join(","),
        ));
        url.push_str("&_fields=slug%2Clink%2Ctitle%2Cyoast_head_json.og_image");
        let (body, total) = self.get_json(&url).await?;
        let total_pages = total
            .and_then(|total| total.parse::<i32>().ok())
            .unwrap_or(0);
        let posts: Vec<PostDto> =
            serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))?;
        let mangas = posts
            .into_iter()
            .filter(|post| {
                Url::parse(&post.link).is_ok_and(|link| link.host_str() == Some(Self::host()))
            })
            .map(PostDto::into_manga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: page < total_pages,
        })
    }
}

fn parse_details(document: &Html, slug: &str) -> Result<SManga, SourceError> {
    let title = select_first(document, ".cn-article h1")?
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let category_selector = parse_selector(".cn-links a.cat")?;
    let genre = Some(
        document
            .select(&category_selector)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", "),
    )
    .filter(|genre| !genre.is_empty());
    let paragraph_selector = parse_selector(".cn-texts > p")?;
    let description = Some(
        document
            .select(&paragraph_selector)
            .map(jsoup_text)
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"),
    )
    .filter(|text| !text.is_empty());
    let thumbnail_url = select_first(document, "meta[property='og:image']")?
        .and_then(|meta| meta.attr("content"))
        .map(str::to_owned);
    Ok(SManga {
        url: slug.to_owned(),
        title: Some(title),
        thumbnail_url,
        artist: None,
        author: None,
        description,
        genre,
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn largest_image_url(image: ElementRef<'_>, base: &Url) -> String {
    let srcset = image.attr("srcset").unwrap_or_default();
    let mut best: Option<(i32, &str)> = None;
    for entry in srcset.split(',') {
        let parts = entry.trim().split(' ').collect::<Vec<_>>();
        let [url, size] = parts.as_slice() else {
            continue;
        };
        let Some(width) = size.trim_end_matches('w').parse::<i32>().ok() else {
            continue;
        };
        if best.is_none_or(|(current, _)| width > current) {
            best = Some((width, *url));
        }
    }
    match best {
        Some((_, url)) => base.join(url).map_or_else(|_| url.to_owned(), Into::into),
        None => abs_url(base, image, "src"),
    }
}

fn collect_categories(
    changes: &[FilterChange],
    categories: &[CategoryDto],
    included: &mut Vec<i32>,
    excluded: &mut Vec<i32>,
) {
    for change in changes.iter().filter(|change| change.position == 0) {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        let Ok(index) = usize::try_from(inner.position) else {
            continue;
        };
        let Some(category) = categories.get(index) else {
            continue;
        };
        match inner.tri_state {
            Some(TriState::Include) => included.push(category.id),
            Some(TriState::Exclude) => excluded.push(category.id),
            _ => {}
        }
    }
}

fn categories_url(page: i32) -> String {
    format!(
        "{BASE_URL}/wp-json/wp/v2/categories?page={page}&per_page=100&_fields=id%2Cname%2Ccount"
    )
}

fn decode_entities(text: &str) -> String {
    Html::parse_fragment(text)
        .root_element()
        .text()
        .collect::<String>()
}

fn parse_instant(text: &str) -> i64 {
    DateTime::parse_from_rfc3339(text).map_or(0, |date| date.timestamp_millis())
}

fn encode_query(value: &str) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(*byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_values_encode_commas() {
        assert_eq!(encode_query("1,2,3"), "1%2C2%2C3");
        assert_eq!(encode_query("love"), "love");
    }

    #[test]
    fn instants_keep_their_offset() {
        assert_eq!(
            parse_instant("2026-12-04T14:34:51+00:00"),
            1_796_394_891_000
        );
        assert_eq!(parse_instant("not a date"), 0);
    }
}
