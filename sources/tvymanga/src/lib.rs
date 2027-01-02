#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::metadata::chapter_number_string;
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{Html, Selector};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const DEFAULT_BASE_URL: &str = "https://tvymanga3.com";
const SOURCE_ID: i64 = 7_347_819_692_329_027_089;
const COVER_FRAGMENT: &str = "cover";
const OTHER_CATEGORIES: &str = "1,99";

static CHAPTER_CANDIDATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(\d+(?:\.\d+)?)(?: parte (\d+))?").ok());

#[derive(Deserialize)]
struct CategoryDto {
    id: i32,
    name: String,
    slug: String,
}

impl CategoryDto {
    fn to_smanga(&self, cover: Option<String>, initialized: bool) -> SManga {
        let mut memo = Map::new();
        memo.insert("id".to_owned(), Value::from(self.id));
        SManga {
            url: self.slug.clone(),
            title: Some(self.name.clone()),
            thumbnail_url: cover,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized,
            memo,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct PostDto {
    content: RenderedDto,
    #[serde(rename = "_embedded")]
    embedded: EmbeddedDto,
}

impl PostDto {
    fn cover(&self) -> Result<Option<String>, SourceError> {
        let doc = Html::parse_fragment(&self.content.rendered);
        let sel = parse_selector("img[width='0']")?;
        Ok(doc
            .select(&sel)
            .next()
            .and_then(|img| img.value().attr("src"))
            .filter(|src| !src.is_empty())
            .map(str::to_owned))
    }

    fn to_smangas(&self, initialized: bool) -> Result<Vec<SManga>, SourceError> {
        let cover = self.cover()?;
        let Some(first) = self.embedded.terms.first() else {
            return Ok(Vec::new());
        };
        Ok(first
            .iter()
            .map(|cat| cat.to_smanga(cover.clone(), initialized))
            .collect())
    }

    fn to_pages(&self) -> Result<Vec<Page>, SourceError> {
        let doc = Html::parse_fragment(&self.content.rendered);
        let sel = parse_selector("img:not([width='0'])")?;
        Ok(doc
            .select(&sel)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: img
                    .value()
                    .attr("src")
                    .filter(|src| !src.is_empty())
                    .map(str::to_owned),
                music_key: None,
            })
            .collect())
    }
}

#[derive(Deserialize)]
struct EmbeddedDto {
    #[serde(rename = "wp:term")]
    terms: Vec<Vec<CategoryDto>>,
}

#[derive(Deserialize)]
struct ChapterDto {
    slug: String,
    title: RenderedDto,
    date_gmt: String,
}

impl ChapterDto {
    fn to_schapter(&self) -> SChapter {
        let name = unescape_html_entities(&self.title.rendered);
        let parsed_num = extract_chapter_number(&name);
        let (chapter_number, number) = match parsed_num {
            Some(num) => {
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_possible_truncation,
                    reason = "SChapter stores f32"
                )]
                let f32_num = num as f32;
                (f32_num, Some(chapter_number_string(num)))
            }
            None => (-2.0, None),
        };
        let date_upload = DateTime::parse_from_rfc3339(&format!("{}Z", self.date_gmt))
            .map_or(0, |dt| dt.timestamp_millis());
        SChapter {
            url: self.slug.clone(),
            name,
            chapter_number,
            date_upload,
            memo: Map::new(),
            number,
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
struct RenderedDto {
    rendered: String,
}

pub struct TvYManga {
    net: Net,
    _clock: Clock,
    info: SourceInfo,
    base_url: Mutex<String>,
}

impl TvYManga {
    #[must_use]
    pub fn new(net: Net, clock: Clock) -> Self {
        Self {
            net,
            _clock: clock,
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Tv y Manga".to_owned(),
                lang: "es".to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: "Tv y Manga (ES)".to_owned(),
                base_url: Some(DEFAULT_BASE_URL.to_owned()),
                home_url: Some(DEFAULT_BASE_URL.to_owned()),
            },
            base_url: Mutex::new(DEFAULT_BASE_URL.to_owned()),
        }
    }

    fn current_base_url(&self) -> String {
        self.base_url
            .lock()
            .ok()
            .map_or_else(|| DEFAULT_BASE_URL.to_owned(), |guard| guard.clone())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.current_base_url();
        vec![Preference::EditTextPreference {
            key: Some("overrideBaseUrl".to_owned()),
            title: Some("URL base personalizada".to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(DEFAULT_BASE_URL.to_owned()),
            dialog_title: Some("URL base personalizada".to_owned()),
            dialog_message: Some("Dejar en blanco para usar la predeterminada".to_owned()),
            text: None,
        }]
    }

    fn api_url(&self, path: &str, params: &[(&str, &str)]) -> Result<Url, SourceError> {
        let base = self.current_base_url();
        let mut url = Url::parse(&format!("{base}/wp-json/wp/v2/{path}"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            for (key, value) in params {
                pairs.append_pair(key, value);
            }
        }
        Ok(url)
    }

    fn posts_url(&self, extra: &[(&str, &str)]) -> Result<Url, SourceError> {
        let mut params = Vec::with_capacity(extra.len() + 2);
        params.extend_from_slice(extra);
        params.push(("_embed", "wp:term"));
        params.push((
            "_fields",
            "content.rendered,_links.wp:term,_embedded.wp:term",
        ));
        self.api_url("posts", &params)
    }

    fn newest_post_url(&self, manga: &SManga) -> Result<Url, SourceError> {
        let id = manga_id(manga)?;
        self.posts_url(&[("categories", &id), ("per_page", "1")])
    }

    async fn fetch_details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let url = self.newest_post_url(manga)?;
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let posts: Vec<PostDto> = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let first = posts
            .first()
            .ok_or_else(|| SourceError::Other("empty posts list".to_owned()))?;
        first
            .to_smangas(true)?
            .into_iter()
            .find(|item| item.url == manga.url)
            .ok_or_else(|| {
                SourceError::Other(
                    "java.util.NoSuchElementException: Collection contains no element matching the predicate."
                        .to_owned(),
                )
            })
    }

    async fn fetch_chapter_page(&self, id: &str, page: i32) -> Result<Response, SourceError> {
        let page_str = page.to_string();
        let url = self.api_url(
            "posts",
            &[
                ("categories", id),
                ("page", &page_str),
                ("per_page", "100"),
                ("_fields", "slug,title.rendered,date_gmt"),
            ],
        )?;
        self.net.send(Request::get(url.as_str())).await?.success()
    }

    async fn fetch_chapters(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let id = manga_id(manga)?;
        let first = self.fetch_chapter_page(&id, 1).await?;
        let total = total_pages(&first)?;
        let mut pages = vec![first];
        for page in 2..=total {
            pages.push(self.fetch_chapter_page(&id, page).await?);
        }
        let mut chapters = Vec::new();
        for response in pages {
            let items: Vec<ChapterDto> = serde_json::from_str(&response.text())
                .map_err(|error| SourceError::Other(error.to_string()))?;
            chapters.extend(items.iter().map(ChapterDto::to_schapter));
        }
        Ok(chapters)
    }

    async fn image(&self, url: &str) -> Result<Fetched, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let content_type = response
            .header("content-type")
            .unwrap_or("image/jpeg")
            .to_owned();
        Ok(Fetched {
            body: response.body,
            content_type,
        })
    }
}

fn parse_selector(selector: &str) -> Result<Selector, SourceError> {
    Selector::parse(selector).map_err(|error| SourceError::Other(format!("{error:?}")))
}

fn manga_id(manga: &SManga) -> Result<String, SourceError> {
    match manga.memo.get("id") {
        Some(Value::String(text)) => Ok(text.clone()),
        Some(Value::Number(num)) => Ok(num.to_string()),
        _ => Err(SourceError::Other("missing manga id".to_owned())),
    }
}

fn total_pages(response: &Response) -> Result<i32, SourceError> {
    response
        .header("X-WP-TotalPages")
        .ok_or_else(|| SourceError::Other("missing X-WP-TotalPages header".to_owned()))?
        .parse::<i32>()
        .map_err(|error| SourceError::Other(error.to_string()))
}

fn unescape_html_entities(raw: &str) -> String {
    let fragment = Html::parse_fragment(raw);
    fragment.root_element().text().collect()
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn valid_lookbehind(prefix: &str) -> bool {
    if let Some(prev) = prefix.chars().next_back()
        && (is_word_char(prev) || prev == '.')
    {
        return false;
    }
    let lower = prefix.to_lowercase();
    !lower.ends_with("parte ") && !lower.ends_with("no. ")
}

fn valid_lookahead(suffix: &str) -> bool {
    if suffix.is_empty() {
        return true;
    }
    let lower = suffix.to_lowercase();
    if lower.starts_with(" español") || lower.starts_with(" en español") {
        return true;
    }
    let trimmed = suffix.strip_prefix(' ').unwrap_or(suffix);
    trimmed
        .chars()
        .next()
        .is_some_and(|ch| !is_word_char(ch) && !ch.is_whitespace())
}

fn extract_chapter_number(name: &str) -> Option<f64> {
    let regex = CHAPTER_CANDIDATE_RE.as_ref()?;
    let mut last_match = None;
    for captures in regex.captures_iter(name) {
        let Some(full) = captures.get(0) else {
            continue;
        };
        let prefix = &name[..full.start()];
        let suffix = &name[full.end()..];
        if !valid_lookbehind(prefix) || !valid_lookahead(suffix) {
            continue;
        }
        let Some(number) = captures.get(1).map(|m| m.as_str()) else {
            continue;
        };
        let parsed = match captures.get(2).map(|m| m.as_str()) {
            Some(part) if !part.is_empty() => format!("{number}.{part}").parse::<f64>().ok(),
            _ => number.parse::<f64>().ok(),
        };
        if parsed.is_some() {
            last_match = parsed;
        }
    }
    last_match
}

#[async_trait]
impl Source for TvYManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(raw) = value
            && let Ok(mut guard) = self.base_url.lock()
        {
            let trimmed = raw.trim().trim_end_matches('/');
            *guard = if trimmed.is_empty() {
                DEFAULT_BASE_URL.to_owned()
            } else {
                trimmed.to_owned()
            };
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search(page, "", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let page_str = page.to_string();
        let url = self.posts_url(&[
            ("categories_exclude", OTHER_CATEGORIES),
            ("page", &page_str),
            ("per_page", "50"),
        ])?;
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let has_next_page = page < total_pages(&response)?;
        let posts: Vec<PostDto> = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mut seen = HashSet::new();
        let mut mangas = Vec::new();
        for post in posts {
            for manga in post.to_smangas(false)? {
                if seen.insert(manga.url.clone()) {
                    mangas.push(manga);
                }
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let page_str = page.to_string();
        let url = self.api_url(
            "categories",
            &[
                ("search", query.trim()),
                ("exclude", OTHER_CATEGORIES),
                ("orderby", "count"),
                ("order", "desc"),
                ("page", &page_str),
                ("per_page", "100"),
                ("_fields", "id,name,slug"),
            ],
        )?;
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let has_next_page = page < total_pages(&response)?;
        let categories: Vec<CategoryDto> = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mut mangas = Vec::with_capacity(categories.len());
        for category in categories {
            let mut manga = category.to_smanga(None, false);
            let mut cover_url = self.newest_post_url(&manga)?;
            cover_url.set_fragment(Some(COVER_FRAGMENT));
            manga.thumbnail_url = Some(cover_url.to_string());
            mangas.push(manga);
        }
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let updated_manga = if fetch_details {
            self.fetch_details(&manga).await?
        } else {
            manga.clone()
        };
        let updated_chapters = if fetch_chapters {
            self.fetch_chapters(&manga).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.current_base_url();
        let manga_url = manga.map(|item| format!("{base}/category/{}/", item.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}/{}/", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = self.posts_url(&[("slug", &chapter.url)])?;
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let posts: Vec<PostDto> = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let first = posts
            .first()
            .ok_or_else(|| SourceError::Other("empty posts list".to_owned()))?;
        first.to_pages()
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.image(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        let parsed = Url::parse(url).map_err(|error| SourceError::Other(error.to_string()))?;
        if parsed.fragment() == Some(COVER_FRAGMENT) {
            let mut api_url = parsed;
            api_url.set_fragment(None);
            let response = self
                .net
                .send(Request::get(api_url.as_str()))
                .await?
                .success()?;
            let posts: Vec<PostDto> = serde_json::from_str(&response.text())
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let cover = posts
                .first()
                .ok_or_else(|| SourceError::Other("empty posts list".to_owned()))?
                .cover()?
                .ok_or_else(|| SourceError::Other("missing cover image".to_owned()))?;
            return self.image(&cover).await;
        }
        self.image(url).await
    }
}
