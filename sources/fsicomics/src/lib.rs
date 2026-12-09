#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_NAME: &str = "FSI Comics";
const API_LIMIT: i32 = 20;
const STATUS_COMPLETED: i32 = 2;
const POST_FIELDS: &str = "link,title,categories,_embedded,_links.wp:featuredmedia";
const FILTER_HINT_EN: &str = "Tap 'Reset' to load filters";
const FILTER_HINT_DE: &str = "Tippe auf „Zurücksetzen“, um die Filter zu laden";
const FILTER_HINT_ES: &str = "Pulse 'Restablecer' para cargar los filtros";

static SCALED_SUFFIX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"-scaled(\.\w+)$").ok());
static NOSCRIPT_TAG: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)</?noscript[^>]*>").ok());

pub struct FsiComics {
    info: SourceInfo,
    net: Net,
}

#[derive(Deserialize)]
struct WPPostDto {
    link: String,
    title: WPRenderedDto,
    #[serde(default)]
    categories: Vec<i32>,
    #[serde(default, rename = "_embedded")]
    embedded: Option<WPEmbeddedDto>,
}

#[derive(Deserialize)]
struct WPRenderedDto {
    rendered: String,
}

#[derive(Deserialize)]
struct WPEmbeddedDto {
    #[serde(rename = "wp:featuredmedia")]
    featured_media: Option<Vec<WPFeaturedMediaDto>>,
}

#[derive(Deserialize)]
struct WPFeaturedMediaDto {
    source_url: String,
}

#[derive(Deserialize)]
struct WPTagDto {
    id: i32,
    #[serde(default)]
    name: String,
    #[serde(default)]
    slug: String,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn collapse_whitespace(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    for node in element.descendants() {
        if let Node::Text(text) = node.value() {
            raw.push_str(&text.text);
        }
    }
    collapse_whitespace(&raw)
}

fn html_unescape(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    Html::parse_fragment(input).root_element().text().collect()
}

fn encoded_path(link: &str) -> String {
    Url::parse(link).map_or_else(|_| link.to_owned(), |url| url.path().to_owned())
}

fn parse_instant(date: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(date).map_or(0, |parsed| parsed.timestamp_millis())
}

fn description_markers(lang: &str) -> Vec<&'static str> {
    match lang {
        "es" => vec!["es el editor de este episodio"],
        "fr" => vec!["est l’auteur de cet épisode", "publie cet épisode"],
        "de" => vec!["ist der Herausgeber dieser", "ist die Herausgeberin dieser"],
        "it" => vec!["è l’editore di questo episodio"],
        _ => vec![
            "Publisher of This Comic Book Episode",
            "Watch comics feature genres",
        ],
    }
}

fn excluded_categories(lang: &str) -> HashSet<i32> {
    if lang == "en" {
        HashSet::from([320])
    } else {
        HashSet::new()
    }
}

fn select_state(changes: &[FilterChange], position: i32) -> Option<usize> {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

fn text_state(changes: &[FilterChange], position: i32) -> Option<String> {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.text_state.clone())
}

fn category_uri_part(state: usize) -> Option<String> {
    [""].get(state)
        .map(|value| (*value).to_owned())
        .filter(|value| !value.is_empty())
}

impl WPPostDto {
    fn thumbnail(&self) -> Option<String> {
        self.embedded
            .as_ref()
            .and_then(|embedded| embedded.featured_media.as_ref())
            .and_then(|media| media.first())
            .map(|media| media.source_url.clone())
    }

    fn to_s_manga(&self) -> SManga {
        SManga {
            url: encoded_path(&self.link),
            title: Some(html_unescape(&self.title.rendered)),
            thumbnail_url: self.thumbnail(),
            ..SManga::default()
        }
    }
}

impl FsiComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: source_id(lang),
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(base_url(lang).to_owned()),
                home_url: Some(base_url(lang).to_owned()),
            },
            net,
        }
    }

    fn base(&self) -> &'static str {
        base_url(&self.info.lang)
    }

    async fn get(&self, url: &str) -> Result<ext_common::Response, SourceError> {
        self.net.send(Request::get(url)).await?.success()
    }

    async fn get_json<T: for<'de> Deserialize<'de>>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.get(url).await?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_posts(&self, url: &str, page: i32) -> Result<MangasPage, SourceError> {
        let response = self.get(url).await?;
        let total_pages: i32 = response
            .header("x-wp-totalpages")
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        let excluded = excluded_categories(&self.info.lang);
        let posts: Vec<WPPostDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: posts
                .iter()
                .filter(|post| {
                    !post
                        .categories
                        .iter()
                        .any(|category| excluded.contains(category))
                })
                .map(WPPostDto::to_s_manga)
                .collect(),
            has_next_page: page < total_pages,
        })
    }

    fn posts_url(&self, page: i32) -> Result<Url, SourceError> {
        let mut url = base(self.base(), "/wp-json/wp/v2/posts")?;
        url.query_pairs_mut()
            .append_pair("page", &page.to_string())
            .append_pair("per_page", &API_LIMIT.to_string())
            .append_pair("_embed", "wp:featuredmedia")
            .append_pair("_fields", POST_FIELDS);
        Ok(url)
    }

    async fn resolve_tag_id(&self, query: &str) -> Result<Option<String>, SourceError> {
        let mut url = base(self.base(), "/wp-json/wp/v2/tags")?;
        url.query_pairs_mut()
            .append_pair("search", query.trim())
            .append_pair("per_page", "100")
            .append_pair("_fields", "id,name,slug");
        let tags: Vec<WPTagDto> = self.get_json(url.as_str()).await?;
        let norm = query.trim().to_lowercase();
        Ok(tags
            .iter()
            .find(|tag| tag.name.to_lowercase() == norm || tag.slug.to_lowercase() == norm)
            .map(|tag| tag.id.to_string()))
    }

    async fn fetch_manga_update(&self, manga: SManga) -> Result<MangaUpdate, SourceError> {
        let response = self.get(&format!("{}{}", self.base(), manga.url)).await?;
        let document = Html::parse_document(&response.text());
        let title_sel = selector("h1.s-title")?;
        let title = document
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("Title is mandatory".to_owned()))
            .map(jsoup_text)?;
        let paragraph_sel = selector("div.entry-content > p.wp-block-paragraph")?;
        let markers = description_markers(&self.info.lang);
        let lowered: Vec<String> = markers.iter().map(|marker| marker.to_lowercase()).collect();
        let paragraphs: Vec<String> = document
            .select(&paragraph_sel)
            .map(jsoup_text)
            .take_while(|text| {
                let text = text.to_lowercase();
                !lowered.iter().any(|marker| text.contains(marker))
            })
            .collect();
        let description = paragraphs.join("\n\n");
        let description = (!description.trim().is_empty()).then_some(description);
        let tag_sel = selector("a[rel=tag]")?;
        let genre = document
            .select(&tag_sel)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", ");
        let time_sel = selector("time.published")?;
        let date = document
            .select(&time_sel)
            .next()
            .and_then(|time| time.attr("datetime"))
            .map_or(0, parse_instant);
        let mut updated = SManga {
            url: manga.url.clone(),
            title: Some(title),
            description,
            genre: Some(genre),
            status: STATUS_COMPLETED,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            ..SManga::default()
        };
        updated.initialized = true;
        let chapter = SChapter {
            url: manga.url,
            name: "Chapter".to_owned(),
            date_upload: date,
            ..SChapter::default()
        };
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters: vec![chapter],
        })
    }
}

fn base_url(lang: &str) -> &'static str {
    match lang {
        "de" => "https://de.fsicomics.com",
        "es" => "https://es.fsicomics.com",
        "fr" => "https://fr.fsicomics.com",
        "it" => "https://it.fsicomics.com",
        _ => "https://fsicomics.com",
    }
}

fn source_id(lang: &str) -> i64 {
    match lang {
        "de" => 8_864_443_696_116_780_443,
        "es" => 602_403_175_358_649_566,
        "fr" => 3_957_062_723_829_771_136,
        "it" => 439_087_378_480_236_546,
        _ => 6_559_215_119_939_537_337,
    }
}

fn base(base_url: &str, path: &str) -> Result<Url, SourceError> {
    let mut url = Url::parse(base_url)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    url.set_path(path);
    Ok(url)
}

fn filter_hint(lang: &str) -> &'static str {
    match lang {
        "de" => FILTER_HINT_DE,
        "es" => FILTER_HINT_ES,
        _ => FILTER_HINT_EN,
    }
}

fn filter_list(lang: &str) -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Sort".to_owned(),
            values: vec![
                "Newest".to_owned(),
                "Oldest".to_owned(),
                "Relevance".to_owned(),
                "Title A-Z".to_owned(),
            ],
            default: 0,
        },
        Filter::Select {
            name: "Category".to_owned(),
            values: vec!["Any".to_owned()],
            default: 0,
        },
        Filter::Text {
            name: "Tag (e.g. Fantasy)".to_owned(),
            default: String::new(),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: filter_hint(lang).to_owned(),
        },
    ]
}

#[async_trait]
impl Source for FsiComics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list(&self.info.lang))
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = base(
            self.base(),
            "/wp-json/wordpress-popular-posts/v1/popular-posts",
        )?;
        url.query_pairs_mut()
            .append_pair("limit", &API_LIMIT.to_string())
            .append_pair("offset", &((page - 1) * API_LIMIT).to_string())
            .append_pair("range", "last30days")
            .append_pair("order_by", "views")
            .append_pair("embed", "true")
            .append_pair("_embed", "wp:featuredmedia")
            .append_pair(
                "_fields",
                "title,link,categories,_embedded,_links.wp:featuredmedia",
            );
        let response = self.get(url.as_str()).await?;
        let posts: Vec<WPPostDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let excluded = excluded_categories(&self.info.lang);
        let has_next_page = i32::try_from(posts.len()).unwrap_or(0) >= API_LIMIT;
        Ok(MangasPage {
            mangas: posts
                .iter()
                .filter(|post| {
                    !post
                        .categories
                        .iter()
                        .any(|category| excluded.contains(category))
                })
                .map(WPPostDto::to_s_manga)
                .collect(),
            has_next_page,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = self.posts_url(page)?;
        self.fetch_posts(url.as_str(), page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let category = category_uri_part(select_state(filters, 1).unwrap_or(0));
        let tag_query = text_state(filters, 2).filter(|text| !text.trim().is_empty());
        let tag = match &tag_query {
            Some(text) => self.resolve_tag_id(text).await.unwrap_or_default(),
            None => None,
        };
        if tag_query.is_some() && tag.is_none() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let sort = select_state(filters, 0).unwrap_or(0);
        let mut url = self.posts_url(page)?;
        {
            let mut pairs = url.query_pairs_mut();
            if !query.is_empty() {
                pairs.append_pair("search", query);
            }
            if let Some(category) = category {
                pairs.append_pair("categories", &category);
            }
            if let Some(tag) = &tag {
                pairs.append_pair("tags", tag);
            }
            match sort {
                1 => {
                    pairs.append_pair("orderby", "date");
                    pairs.append_pair("order", "asc");
                }
                2 => {
                    if query.is_empty() {
                        pairs.append_pair("orderby", "date");
                    } else {
                        pairs.append_pair("orderby", "relevance");
                    }
                    pairs.append_pair("order", "desc");
                }
                3 => {
                    pairs.append_pair("orderby", "title");
                    pairs.append_pair("order", "asc");
                }
                _ => {
                    pairs.append_pair("orderby", "date");
                }
            }
        }
        self.fetch_posts(url.as_str(), page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_manga_update(manga).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{}{}", self.base(), manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{}{}", self.base(), chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self.get(&format!("{}{}", self.base(), chapter.url)).await?;
        let text = response.text();
        let unwrapped = NOSCRIPT_TAG.as_ref().map_or_else(
            || text.clone(),
            |tag| tag.replace_all(&text, "").into_owned(),
        );
        let document = Html::parse_document(&unwrapped);
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let image_sel = selector(".entry-content .wp-block-gallery img")?;
        let scaled = SCALED_SUFFIX
            .as_ref()
            .ok_or_else(|| SourceError::Other("invalid regex".to_owned()))?;
        let mut seen = HashSet::new();
        let urls: Vec<String> = document
            .select(&image_sel)
            .filter_map(|image| image.attr("src"))
            .filter_map(|src| base.join(src.trim()).ok())
            .map(Into::into)
            .filter(|url: &String| !url.is_empty() && !url.starts_with("data:image"))
            .map(|url| scaled.replace(&url, "$1").into_owned())
            .filter(|url| seen.insert(url.clone()))
            .collect();
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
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
        if let Some(sender) = progress {
            let _ = sender.send(100).await;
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_hints_are_localized_like_the_app() {
        assert_eq!(filter_hint("de"), FILTER_HINT_DE);
        assert_eq!(filter_hint("es"), FILTER_HINT_ES);
        assert_eq!(filter_hint("fr"), FILTER_HINT_EN);
        assert_eq!(filter_hint("it"), FILTER_HINT_EN);
    }

    #[test]
    fn scaled_suffixes_are_stripped() {
        let scaled = SCALED_SUFFIX.as_ref().unwrap();
        assert_eq!(scaled.replace("a-scaled.webp", "$1"), "a.webp");
        assert_eq!(scaled.replace("a.webp", "$1"), "a.webp");
    }

    #[test]
    fn texts_collapse_whitespace_like_jsoup() {
        let doc = Html::parse_fragment("<p class=\"x\">  a\n\t b <b>c</b>  </p>");
        let sel = Selector::parse("p").unwrap();
        let element = doc.select(&sel).next().unwrap();
        assert_eq!(jsoup_text(element), "a b c");
    }

    #[test]
    fn rendered_titles_decode_entities() {
        assert_eq!(html_unescape("A &amp; B &#39;C&#39;"), "A & B 'C'");
        assert_eq!(html_unescape("plain"), "plain");
    }

    #[test]
    fn paths_drop_the_domain_and_query() {
        assert_eq!(
            encoded_path("https://fsicomics.com/my-neighbors-widow/?x=1"),
            "/my-neighbors-widow/"
        );
    }

    #[test]
    fn popular_urls_paginate_by_twenty() {
        let mut url = base(
            "https://fsicomics.com",
            "/wp-json/wordpress-popular-posts/v1/popular-posts",
        )
        .unwrap();
        url.query_pairs_mut()
            .append_pair("limit", "20")
            .append_pair("offset", "20")
            .append_pair("range", "last30days")
            .append_pair("order_by", "views")
            .append_pair("embed", "true")
            .append_pair("_embed", "wp:featuredmedia")
            .append_pair(
                "_fields",
                "title,link,categories,_embedded,_links.wp:featuredmedia",
            );
        assert_eq!(
            url.as_str(),
            "https://fsicomics.com/wp-json/wordpress-popular-posts/v1/popular-posts?limit=20&offset=20&range=last30days&order_by=views&embed=true&_embed=wp%3Afeaturedmedia&_fields=title%2Clink%2Ccategories%2C_embedded%2C_links.wp%3Afeaturedmedia"
        );
    }

    #[test]
    fn noscript_fallbacks_are_unwrapped() {
        let tag = NOSCRIPT_TAG.as_ref().unwrap();
        let raw = "<figure><noscript><img src=\"a.webp\"></noscript></figure>";
        let unwrapped = tag.replace_all(raw, "");
        let doc = Html::parse_fragment(&unwrapped);
        let sel = Selector::parse("img").unwrap();
        assert_eq!(doc.select(&sel).count(), 1);
    }

    #[test]
    fn instants_parse_offsets() {
        assert_eq!(
            parse_instant("2026-12-02T19:16:15+05:30"),
            1_796_219_175_000
        );
        assert_eq!(parse_instant("nope"), 0);
    }
}
