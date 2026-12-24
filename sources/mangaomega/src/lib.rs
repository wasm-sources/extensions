#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use unicode_normalization::UnicodeNormalization;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangaomega.com";
const SOURCE_ID_EN: i64 = 2_894_342_535_414_560_681;
const SOURCE_ID_ES: i64 = 8_289_860_289_735_224_810;
const CATEGORY_EN: i32 = 5;
const CATEGORY_ES: i32 = 6;
const FIELDS: &str = "id,slug,title,date_gmt,categories,content";

static NUMBER_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\d+(?:\.\d+)?").ok());
static TRAILING_NUMBER_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?i)\s+(?:chapter\s+)?(\d+(?:\.\d+)?)(?:\s+(?:english|español))?$").ok()
});
static TRAILING_WORDS_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(?:\s+(?:chapter|english|español))+$").ok());
static PART_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?i)parte?\s*(\d+)").ok());

pub struct MangaOmega {
    info: SourceInfo,
    net: Net,
}

#[derive(Deserialize)]
struct Rendered {
    rendered: String,
}

#[derive(Deserialize)]
struct PostDto {
    id: i32,
    slug: String,
    title: Rendered,
    #[serde(rename = "date_gmt")]
    date_gmt: String,
    categories: Vec<i32>,
    content: Rendered,
}

#[derive(Deserialize)]
struct ContentDto {
    content: Rendered,
}

#[derive(Clone)]
struct CachedPost {
    id: i32,
    slug: String,
    lang: String,
    key: String,
    title: String,
    number: String,
    part: Option<String>,
    date: i64,
    cover: Option<String>,
    has_pages: bool,
}

struct Series {
    key: String,
    posts: Vec<CachedPost>,
    chapters: Vec<CachedPost>,
}

impl CachedPost {
    fn chapter_number(&self) -> f32 {
        let base = self.number.parse::<f32>().unwrap_or(0.0);
        let extra = self
            .part
            .as_deref()
            .and_then(|part| part.parse::<f32>().ok())
            .map_or(0.0, |part| (part - 1.0) / part);
        base + extra
    }

    fn to_s_chapter(&self, chapter_label: &str, part_label: &str) -> SChapter {
        let mut name = format!("{chapter_label} {}", self.number);
        if let Some(part) = &self.part {
            let _ = write!(name, " {part_label} {part}");
        }
        let mut memo = serde_json::Map::new();
        memo.insert(
            "slug".to_owned(),
            serde_json::Value::from(self.slug.clone()),
        );
        SChapter {
            url: self.id.to_string(),
            name,
            chapter_number: self.chapter_number(),
            date_upload: self.date,
            memo,
            ..SChapter::default()
        }
    }
}

impl Series {
    fn to_s_manga(&self) -> SManga {
        SManga {
            url: self.key.clone(),
            title: self.posts.first().map(|post| post.title.clone()),
            thumbnail_url: self.posts.iter().find_map(|post| post.cover.clone()),
            ..SManga::default()
        }
    }

    fn latest_date(&self) -> i64 {
        self.chapters
            .iter()
            .map(|post| post.date)
            .max()
            .unwrap_or(0)
    }
}

fn pattern(value: Option<&Regex>) -> Result<&Regex, SourceError> {
    value.ok_or_else(|| SourceError::Other("invalid regex".to_owned()))
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn unescape_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    Html::parse_fragment(text).root_element().text().collect()
}

fn to_key(value: &str) -> String {
    let lower = value.to_lowercase();
    let decomposed: String = lower.nfd().collect();
    decomposed
        .chars()
        .filter(|character| character.is_ascii_lowercase() || character.is_ascii_digit())
        .collect()
}

fn parse_instant(date: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(date).map_or(0, |parsed| parsed.timestamp_millis())
}

fn build_api_url(path: &str, pairs: &[(&str, String)]) -> Result<String, SourceError> {
    let mut url = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    url.set_path(path);
    {
        let mut query = url.query_pairs_mut();
        for (key, value) in pairs {
            query.append_pair(key, value);
        }
    }
    Ok(url.into())
}

fn posts_url(page: usize) -> Result<String, SourceError> {
    build_api_url(
        "/wp-json/wp/v2/posts",
        &[
            ("per_page", "100".to_owned()),
            ("page", page.to_string()),
            ("orderby", "id".to_owned()),
            ("order", "asc".to_owned()),
            ("_fields", FIELDS.to_owned()),
        ],
    )
}

impl MangaOmega {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = if lang == "es" {
            SOURCE_ID_ES
        } else {
            SOURCE_ID_EN
        };
        Self {
            info: SourceInfo {
                id,
                name: "Manga Omega".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Manga Omega ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/"))
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        url.query_pairs_mut()
            .append_pair("s", manga.title.as_deref().unwrap_or_default());
        Ok(url.as_str().replace('+', "%20"))
    }

    fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
        let slug = chapter
            .memo
            .get("slug")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| SourceError::Other("chapter memo has no slug".to_owned()))?;
        Ok(format!("{BASE_URL}/{slug}/"))
    }

    async fn fetch_posts(&self, modified_after: Option<&str>) -> Result<Vec<PostDto>, SourceError> {
        let mut first_url = posts_url(1)?;
        if let Some(modified_after) = modified_after {
            let _ = write!(first_url, "&modified_after={modified_after}");
        }
        let first = self.net.send(Request::get(first_url)).await?.success()?;
        let total_pages: usize = first
            .header("x-wp-totalpages")
            .and_then(|value| value.parse().ok())
            .unwrap_or(1);
        let mut posts: Vec<PostDto> = serde_json::from_slice(&first.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        for page in 2..=total_pages {
            let response = self
                .net
                .send(Request::get(posts_url(page)?))
                .await?
                .success()?;
            let mut parsed: Vec<PostDto> = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            posts.append(&mut parsed);
        }
        let mut seen = HashSet::new();
        posts.retain(|post| seen.insert(post.id));
        Ok(posts)
    }

    async fn posts(&self) -> Result<Vec<CachedPost>, SourceError> {
        Ok(self
            .fetch_posts(None)
            .await?
            .iter()
            .filter_map(PostDto::to_cached_post)
            .collect())
    }

    async fn series(&self) -> Result<Vec<Series>, SourceError> {
        let posts = self.posts().await?;
        let mut order: Vec<String> = Vec::new();
        let mut groups: HashMap<String, Vec<CachedPost>> = HashMap::new();
        for post in posts {
            if post.lang != self.info.lang {
                continue;
            }
            if !groups.contains_key(&post.key) {
                order.push(post.key.clone());
            }
            groups.entry(post.key.clone()).or_default().push(post);
        }
        let mut series = Vec::new();
        for key in order {
            let Some(mut group) = groups.remove(&key) else {
                continue;
            };
            let mut chapters: Vec<CachedPost> = group
                .iter()
                .filter(|post| post.has_pages)
                .cloned()
                .collect();
            if chapters.is_empty() {
                continue;
            }
            group.sort_by_key(|post| std::cmp::Reverse(post.date));
            chapters.sort_by(|left, right| {
                right
                    .chapter_number()
                    .total_cmp(&left.chapter_number())
                    .then_with(|| right.date.cmp(&left.date))
            });
            series.push(Series {
                key,
                posts: group,
                chapters,
            });
        }
        Ok(series)
    }

    fn chapter_labels(&self) -> (&'static str, &'static str) {
        if self.info.lang == "es" {
            ("Capítulo", "Parte")
        } else {
            ("Chapter", "Part")
        }
    }
}

impl PostDto {
    fn to_cached_post(&self) -> Option<CachedPost> {
        let raw_title = unescape_entities(&self.title.rendered).trim().to_owned();
        let lower = raw_title.to_lowercase();
        let lang = if lower.contains("español") {
            "es"
        } else if lower.contains("english") || self.categories.contains(&CATEGORY_EN) {
            "en"
        } else if self.categories.contains(&CATEGORY_ES) {
            "es"
        } else {
            return None;
        };

        let prefix = raw_title
            .split('【')
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned();
        let bracket = raw_title
            .split_once('【')
            .map_or("", |(_, rest)| rest)
            .to_owned();
        let number_re = pattern(NUMBER_RE.as_ref()).ok()?;
        let trailing_number_re = pattern(TRAILING_NUMBER_RE.as_ref()).ok()?;
        let trailing_words_re = pattern(TRAILING_WORDS_RE.as_ref()).ok()?;
        let part_re = pattern(PART_RE.as_ref()).ok()?;

        let (number, mut name) = if let Some(found) = number_re.find(&bracket) {
            let number = found.as_str().to_owned();
            let name = prefix
                .strip_suffix(&format!(" {number}"))
                .unwrap_or(&prefix)
                .to_owned();
            (number, name)
        } else {
            let trailing = trailing_number_re.captures(&prefix)?;
            let whole = trailing.get(0)?;
            let number = trailing.get(1)?.as_str().to_owned();
            (number, prefix[..whole.start()].to_owned())
        };
        let cleaned = trailing_words_re.replace_all(&name, "").trim().to_owned();
        name = cleaned;

        let document = Html::parse_fragment(&self.content.rendered);
        let cover_sel = selector("img.alignleft").ok()?;
        let page_sel = selector("img:not(.alignleft)").ok()?;
        let cover = document
            .select(&cover_sel)
            .next()
            .and_then(|image| image.attr("src"))
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);

        Some(CachedPost {
            id: self.id,
            slug: self.slug.clone(),
            lang: lang.to_owned(),
            key: to_key(&name),
            title: name,
            number: number.clone(),
            part: part_re
                .captures(&bracket)
                .and_then(|captures| captures.get(1))
                .map(|value| value.as_str().to_owned()),
            date: parse_instant(&format!("{}Z", self.date_gmt)),
            cover,
            has_pages: document.select(&page_sel).next().is_some(),
        })
    }
}

#[async_trait]
impl Source for MangaOmega {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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
        let mut series = self.series().await?;
        series.sort_by_key(|series| std::cmp::Reverse(series.chapters.len()));
        Ok(MangasPage {
            mangas: series.iter().map(Series::to_s_manga).collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mut series = self.series().await?;
        series.sort_by_key(|series| std::cmp::Reverse(series.latest_date()));
        Ok(MangasPage {
            mangas: series.iter().map(Series::to_s_manga).collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let key = to_key(query);
        let mut series: Vec<Series> = self
            .series()
            .await?
            .into_iter()
            .filter(|series| series.key.contains(&key))
            .collect();
        series.sort_by_key(|series| std::cmp::Reverse(series.chapters.len()));
        Ok(MangasPage {
            mangas: series.iter().map(Series::to_s_manga).collect(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (chapter_label, part_label) = self.chapter_labels();
        if let Some(series) = self
            .series()
            .await?
            .into_iter()
            .find(|series| series.key == manga.url)
        {
            let mut updated = series.to_s_manga();
            updated.initialized = true;
            Ok(MangaUpdate {
                manga: updated,
                chapters: series
                    .chapters
                    .iter()
                    .map(|post| post.to_s_chapter(chapter_label, part_label))
                    .collect(),
                related: None,
            })
        } else {
            manga.initialized = true;
            Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            })
        }
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url).transpose()?;
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Self::chapter_url(chapter).map(Some))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let id: i32 = chapter
            .url
            .parse()
            .map_err(|error| SourceError::Other(format!("invalid chapter url: {error}")))?;
        let url = build_api_url(
            &format!("/wp-json/wp/v2/posts/{id}"),
            &[("_fields", "content".to_owned())],
        )?;
        let response = self.net.send(Request::get(url)).await?;
        let response = match response.success() {
            Ok(response) => response,
            Err(SourceError::Http { code: 404 }) => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let post: ContentDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let document = Html::parse_fragment(&post.content.rendered);
        let image_sel = selector("img:not(.alignleft)")?;
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        Ok(document
            .select(&image_sel)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(
                    image
                        .attr("src")
                        .and_then(|value| base.join(value.trim()).ok())
                        .map_or_else(String::new, Into::into),
                ),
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
    fn keys_drop_case_accents_and_punctuation() {
        assert_eq!(to_key("ELECTRICIDAD VELOZ"), "electricidadveloz");
        assert_eq!(to_key("Kanojo, Okarishimasu!"), "kanojookarishimasu");
        assert_eq!(to_key("Español"), "espanol");
    }

    #[test]
    fn instants_parse_or_zero() {
        assert_eq!(parse_instant("2024-09-09T00:21:30Z"), 1_725_841_290_000);
        assert_eq!(parse_instant("not a date"), 0);
    }

    #[test]
    fn chapter_numbers_follow_parts() {
        let post = CachedPost {
            id: 1,
            slug: "slug".to_owned(),
            lang: "en".to_owned(),
            key: "key".to_owned(),
            title: "Title".to_owned(),
            number: "12".to_owned(),
            part: Some("2".to_owned()),
            date: 0,
            cover: None,
            has_pages: true,
        };
        assert_eq!(post.chapter_number().to_bits(), 12.5_f32.to_bits());
        let plain = CachedPost {
            part: None,
            ..post.clone()
        };
        assert_eq!(plain.chapter_number().to_bits(), 12.0_f32.to_bits());
    }

    #[test]
    fn titles_parse_with_and_without_brackets() {
        let post = |title: &str| PostDto {
            id: 1,
            slug: "slug".to_owned(),
            title: Rendered {
                rendered: title.to_owned(),
            },
            date_gmt: "2024-09-09T00:21:30".to_owned(),
            categories: vec![CATEGORY_EN],
            content: Rendered {
                rendered: "<p>text</p>".to_owned(),
            },
        };
        let bracketed = post("LOOKISM【Chapter 510】Manga English")
            .to_cached_post()
            .unwrap();
        assert_eq!(bracketed.key, "lookism");
        assert_eq!(bracketed.number, "510");
        let trailing = post("KANOJO OKARISHIMASU 12 Español【Manga Online】")
            .to_cached_post()
            .unwrap();
        assert_eq!(trailing.key, "kanojookarishimasu");
        assert_eq!(trailing.number, "12");
        assert_eq!(trailing.lang, "es");
        assert!(post("Hello world!").to_cached_post().is_none());
    }

    #[test]
    fn api_urls_match_the_recorded_shape() {
        assert_eq!(
            posts_url(3).unwrap(),
            "https://mangaomega.com/wp-json/wp/v2/posts?per_page=100&page=3&orderby=id&order=asc&_fields=id%2Cslug%2Ctitle%2Cdate_gmt%2Ccategories%2Ccontent"
        );
    }
}
