mod dates;
mod dto;
mod filters;
mod html;
mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{Category, Media, Post};
use crate::filters::{THEMES, series_slug};
use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector, strip_domain};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.mangaplexe.com";
const API_URL: &str = "https://www.mangaplexe.com/wp-json/wp/v2";
const NAME: &str = "Mangaplexe";
const SOURCE_ID: i64 = 1_743_749_461_698_673_410;
const HEROINES_PATH: &str = "heroines-hentai";
const THEMES_PATH: &str = "porno-hentai";

pub struct Mangaplexe {
    info: SourceInfo,
    net: Net,
}

impl Mangaplexe {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn read<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    fn api_url(path: &str, parameters: &[(&str, String)]) -> String {
        let mut url = format!("{API_URL}/{path}");
        for (index, (name, value)) in parameters.iter().enumerate() {
            url.push(if index == 0 { '?' } else { '&' });
            url.push_str(name);
            url.push('=');
            url.push_str(&encode_query_value(value));
        }
        url
    }

    async fn get_entries(
        &self,
        themes: bool,
        series: Option<&str>,
        query: &str,
    ) -> Result<Vec<SManga>, SourceError> {
        let list = if themes { THEMES_PATH } else { HEROINES_PATH };
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/{list}/")))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        let figures = parse_selector("figure.wp-caption")?;
        let category_link = parse_selector("a[href*=\"/category/\"]")?;
        let captions = parse_selector("figcaption")?;
        let links = parse_selector("a")?;
        let query = query.to_lowercase();

        let mut entries = Vec::new();
        for figure in doc.select(&figures) {
            if figure.select(&category_link).next().is_none() {
                continue;
            }
            let caption = figure
                .select(&captions)
                .next()
                .ok_or_else(|| SourceError::Other("missing figcaption".to_owned()))?;
            if !jsoup_text(caption).to_lowercase().contains(&query) {
                continue;
            }
            let link = figure
                .select(&links)
                .next()
                .ok_or_else(|| SourceError::Other("missing link".to_owned()))?;
            let href = abs_url(Some(&base), link, "href");
            if let Some(series) = series
                && path_segment(&href, 2).as_deref() != Some(series)
            {
                continue;
            }
            entries.push(entry_to_manga(figure, &base)?);
        }
        Ok(entries)
    }

    async fn get_category(&self, slug: &str) -> Result<Category, SourceError> {
        let url = Self::api_url(
            "categories",
            &[("slug", slug.to_owned()), ("_embed", "up".to_owned())],
        );
        let categories: Vec<Category> = self.read(&url).await?;
        categories.into_iter().next().ok_or_else(dto::empty_list)
    }

    async fn get_posts(&self, category_id: i64) -> Result<Vec<Post>, SourceError> {
        let url = Self::api_url(
            "posts",
            &[
                ("categories", category_id.to_string()),
                ("order", "asc".to_owned()),
                ("per_page", "100".to_owned()),
                ("_fields", "date_gmt,featured_media".to_owned()),
            ],
        );
        self.read(&url).await
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn path_segment(url: &str, index: usize) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let segments: Vec<&str> = parsed.path_segments().map_or_default(Iterator::collect);
    segments.get(index).map(|segment| (*segment).to_owned())
}

fn entry_to_manga(figure: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link = figure
        .select(&parse_selector("a")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing link".to_owned()))?;
    let caption = figure
        .select(&parse_selector("figcaption")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing figcaption".to_owned()))?;
    let title = caption
        .select(&parse_selector("b")?)
        .next()
        .map_or_else(|| jsoup_text(caption), jsoup_text);
    let thumbnail = figure
        .select(&parse_selector("img")?)
        .next()
        .map(|image| abs_url(Some(base), image, "src"))
        .map(|url| strip_size(&url));
    Ok(SManga {
        url: strip_domain(&abs_url(Some(base), link, "href")),
        title: Some(title),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        thumbnail_url: thumbnail,
        update_strategy: ext_common::api::UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: serde_json::Map::new(),
        ..Default::default()
    })
}

fn strip_size(url: &str) -> String {
    static SIZE: std::sync::LazyLock<Option<regex::Regex>> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"-\d+x\d+(\.(?-u:\w+))$").ok());
    SIZE.as_ref().map_or_else(
        || url.to_owned(),
        |regex| regex.replace(url, "$1").into_owned(),
    )
}

fn encode_query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[async_trait]
impl Source for Mangaplexe {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filter_list())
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: self.get_entries(false, None, "").await?,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let state = filters::selected_state(changes);
        let mangas = self
            .get_entries(state == THEMES, series_slug(state), query.trim())
            .await?;
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga
            .url
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("");
        let category = self.get_category(slug).await?;
        let mut details = category.to_smanga(&manga)?;
        details.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: details,
                chapters,
                related: None,
            });
        }
        let posts = self.get_posts(category.id).await?;
        let last = posts.last().ok_or_else(dto::empty_list)?;
        let media: Vec<String> = posts
            .iter()
            .map(|post| post.featured_media.to_string())
            .collect();
        let mut memo = serde_json::Map::new();
        memo.insert("media".to_owned(), serde_json::Value::from(media.join(",")));
        let chapter = SChapter {
            url: manga.url.clone(),
            name: "Images".to_owned(),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: dates::parse_datetime(&last.date_gmt),
            memo,
            ..Default::default()
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let media = chapter
            .memo
            .get("media")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                SourceError::Other("java.util.NoSuchElementException: List is empty.".to_owned())
            })?;
        let url = Self::api_url(
            "media",
            &[
                ("include", media.to_owned()),
                ("orderby", "include".to_owned()),
                ("per_page", "100".to_owned()),
                ("_fields", "source_url".to_owned()),
            ],
        );
        let items: Vec<Media> = self.read(&url).await?;
        Ok(items
            .iter()
            .enumerate()
            .map(|(index, media)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(media.source_url.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_sizes_are_stripped_from_thumbnail_urls() {
        assert_eq!(
            strip_size("https://www.mangaplexe.com/a/Agnes-Johnson-150x150.jpeg"),
            "https://www.mangaplexe.com/a/Agnes-Johnson.jpeg"
        );
        assert_eq!(
            strip_size("https://www.mangaplexe.com/a/cover.webp"),
            "https://www.mangaplexe.com/a/cover.webp"
        );
    }

    #[test]
    fn api_urls_keep_the_parameter_order() {
        assert_eq!(
            Mangaplexe::api_url(
                "posts",
                &[
                    ("categories", "983".to_owned()),
                    ("order", "asc".to_owned()),
                    ("per_page", "100".to_owned()),
                    ("_fields", "date_gmt,featured_media".to_owned()),
                ],
            ),
            "https://www.mangaplexe.com/wp-json/wp/v2/posts?categories=983&order=asc&per_page=100&_fields=date_gmt%2Cfeatured_media"
        );
    }
}
