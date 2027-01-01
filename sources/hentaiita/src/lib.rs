mod dto;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{NaiveDateTime, TimeZone, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{GalleryDto, PostDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentai-ita.net";
const HOME_URL: &str = "https://hentai-ita.net/it/";
const PAGE_SIZE: i32 = 24;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const FILTER_NOTE: &str = "Il sito non ha dati di popolarità: Popolari mostra i titoli consigliati dal sito. I contenuti con minori sono sempre esclusi.";
const PREMIUM_PATH: &str = "/area-premium/";
const MIN_DESCRIPTION: usize = 20;

const LIST_FIELDS: &str =
    "id,slug,link,title,date_gmt,class_list,_links.wp:featuredmedia,_embedded";
const DETAIL_FIELDS: &str = "id,slug,link,title,date_gmt,class_list,content,_links.wp:featuredmedia,_links.wp:term,_embedded";

const SECTIONS: &[(&str, Option<i32>)] = &[
    ("Tutti i fumetti", None),
    ("Manga hentai", Some(16)),
    ("Fumetti porno", Some(17)),
    ("Doujinshi", Some(47)),
    ("3D porn comics", Some(40)),
    ("Consigliati dal sito", Some(498)),
];

const NON_READING_CATEGORIES: &[(i32, &str)] = &[
    (53, "giochi-porno"),
    (442, "gameplay"),
    (315, "video-sub-ita"),
    (317, "mobile"),
];

const BLOCKED_CATEGORIES: &[(i32, &str)] = &[
    (145, "sailor-moon"),
    (146, "sailor-jupiter"),
    (204, "sailor-mercury"),
    (368, "sailor-venus"),
    (58, "due-fantagenitori"),
    (409, "boruto"),
    (332, "doraemon"),
    (67, "ben-ten"),
    (181, "gravity-falls"),
];

const HIDDEN_GENRES: &[&str] = &["best", "free", "mobile", "uncategorized"];

static SHORTCODE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\[/?[a-z_]+[^\]]*]").ok());
static LONG_TOKEN: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\S{30,}").ok());
static SPACES: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[ \t\u{a0}]+").ok());
static BLANK_LINES: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n{3,}").ok());
static PROMO_START: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)hentai (ita )?premium|nella nostra nuova area premium|volume completo|capitoli (successivi|precedenti)|i fumetti e i videogiochi della no safe zone",
    )
    .ok()
});
static SIZE_SUFFIX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"-\d+x\d+(\.(?:jpe?g|png|webp|avif))$").ok());
static BLOCKED_TEXT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(loli\w*|shota\w*|shotta\w*|preteen\w*|pre-teen\w*|underage|minorenn\w*|minori|bambin[aeio]|child(ren)?|toddler\w*|kodomo|elementari)\b",
    )
    .ok()
});

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortMode {
    Date,
    Modified,
    Title,
    Relevance,
}

impl SortMode {
    fn from_index(index: usize) -> Self {
        match index {
            1 => Self::Modified,
            2 => Self::Title,
            3 => Self::Relevance,
            _ => Self::Date,
        }
    }

    fn api_order_by(self) -> &'static str {
        match self {
            Self::Date => "date",
            Self::Modified => "modified",
            Self::Title => "title",
            Self::Relevance => "relevance",
        }
    }
}

struct Query {
    text: String,
    sort: SortMode,
    ascending: bool,
    section: Option<i32>,
}

impl Default for Query {
    fn default() -> Self {
        Self {
            text: String::new(),
            sort: SortMode::Date,
            ascending: false,
            section: None,
        }
    }
}

pub struct HentaiIta {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl HentaiIta {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 5_279_259_667_822_182_743,
                name: "Hentai ITA".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Hentai ITA ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(HOME_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    fn posts_url(query: &Query, page: i32) -> Result<Url, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/wp-json/wp/v2/posts"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let included: Vec<String> = query.section.into_iter().map(|id| id.to_string()).collect();
        let mut excluded: Vec<i32> = BLOCKED_CATEGORIES.iter().map(|(id, _)| *id).collect();
        excluded.extend(NON_READING_CATEGORIES.iter().map(|(id, _)| *id));
        let excluded = excluded
            .iter()
            .map(i32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let order_by = if query.sort == SortMode::Relevance && query.text.is_empty() {
            "date"
        } else {
            query.sort.api_order_by()
        };
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &page.to_string());
            pairs.append_pair("per_page", &PAGE_SIZE.to_string());
            if !included.is_empty() {
                pairs.append_pair("categories[terms]", &included.join(","));
                pairs.append_pair("categories[operator]", "AND");
            }
            pairs.append_pair("categories_exclude", &excluded);
            if !query.text.is_empty() {
                pairs.append_pair("search", &query.text);
            }
            pairs.append_pair("orderby", order_by);
            pairs.append_pair("order", if query.ascending { "asc" } else { "desc" });
            pairs.append_pair("_embed", "wp:featuredmedia");
            pairs.append_pair("_fields", LIST_FIELDS);
        }
        Ok(url)
    }

    async fn api_listing(&self, page: i32, query: &Query) -> Result<MangasPage, SourceError> {
        let response = self
            .net
            .send(Self::xhr(Self::posts_url(query, page)?.as_str()))
            .await?
            .success()?;
        let total_pages = response
            .header("X-WP-TotalPages")
            .and_then(|value| value.parse::<i32>().ok())
            .unwrap_or(0);
        let posts: Vec<PostDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: posts
                .iter()
                .filter(|post| is_allowed(&post.class_list(), &post.plain_title()))
                .map(to_smanga)
                .collect(),
            has_next_page: page < total_pages,
        })
    }

    fn xhr(url: &str) -> Request {
        Request::get(url)
            .header("Accept", "application/json")
            .header("X-Requested-With", "XMLHttpRequest")
    }

    async fn fetch_post(&self, slug: &str, details: bool) -> Result<Option<PostDto>, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/wp-json/wp/v2/posts"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("slug", slug);
            pairs.append_pair(
                "_embed",
                if details {
                    "wp:featuredmedia,wp:term"
                } else {
                    "wp:featuredmedia"
                },
            );
            pairs.append_pair("_fields", if details { DETAIL_FIELDS } else { LIST_FIELDS });
        }
        let response = self.net.send(Self::xhr(url.as_str())).await?.success()?;
        let posts: Vec<PostDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(posts.into_iter().next())
    }

    async fn page_images(&self, chapter: &SChapter) -> Result<Vec<String>, SourceError> {
        let url = chapter_url(chapter);
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        let doc = Html::parse_document(&response.text());
        let mut images = gallery_images(&doc)?;
        if images.is_empty() {
            images = content_images(&doc, &base);
        }
        if !images.is_empty() && images.iter().all(|image| image.contains(PREMIUM_PATH)) {
            return Err(SourceError::Io {
                host_unreachable: false,
            });
        }
        Ok(images)
    }
}

fn to_smanga(post: &PostDto) -> SManga {
    SManga {
        url: post.path(),
        title: Some(post.plain_title()),
        thumbnail_url: post.thumbnail(),
        ..SManga::default()
    }
}

fn is_allowed(classes: &[String], title: &str) -> bool {
    let blocked: Vec<String> = BLOCKED_CATEGORIES
        .iter()
        .chain(NON_READING_CATEGORIES)
        .map(|(_, slug)| format!("category-{slug}"))
        .collect();
    classes.iter().all(|class| !blocked.contains(class))
        && !BLOCKED_TEXT
            .as_ref()
            .is_some_and(|regex| regex.is_match(title))
}

fn synopsis(text: &str) -> Option<String> {
    let cleaned = SHORTCODE.as_ref().map_or_else(
        || text.to_owned(),
        |re| re.replace_all(text, " ").into_owned(),
    );
    let cleaned = LONG_TOKEN.as_ref().map_or_else(
        || cleaned.clone(),
        |re| re.replace_all(&cleaned, " ").into_owned(),
    );
    let end = PROMO_START
        .as_ref()
        .and_then(|re| re.find(&cleaned))
        .map_or(cleaned.len(), |found| found.start());
    let description = cleaned[..end]
        .lines()
        .map(|line| {
            SPACES
                .as_ref()
                .map_or_else(
                    || line.to_owned(),
                    |re| re.replace_all(line, " ").into_owned(),
                )
                .trim()
                .to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n");
    let description = BLANK_LINES.as_ref().map_or_else(
        || description.clone(),
        |re| re.replace_all(&description, "\n\n").into_owned(),
    );
    let description = description.trim().to_owned();
    (description.chars().count() >= MIN_DESCRIPTION).then_some(description)
}

fn genre(post: &PostDto) -> String {
    post.terms()
        .into_iter()
        .filter(|term| !HIDDEN_GENRES.contains(&term.slug.as_str()))
        .map(crate::dto::TermDto::plain_name)
        .collect::<Vec<_>>()
        .join(", ")
}

fn parse_date(raw: &str) -> i64 {
    NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S"))
        .map_or(0, |date| Utc.from_utc_datetime(&date).timestamp_millis())
}

fn gallery_images(doc: &Html) -> Result<Vec<String>, SourceError> {
    let Ok(selector) = Selector::parse("script.sgb-data") else {
        return Ok(Vec::new());
    };
    let mut images: Vec<String> = Vec::new();
    for script in doc.select(&selector) {
        let data = script.text().collect::<String>();
        let gallery: GalleryDto = serde_json::from_str(&data)
            .map_err(|error| SourceError::Other(format!("parse gallery: {error}")))?;
        for image in gallery.images {
            let url =
                Url::parse(&image.url).map_err(|error| SourceError::Other(error.to_string()))?;
            let url = url.to_string();
            if !images.contains(&url) {
                images.push(url);
            }
        }
    }
    Ok(images)
}

fn content_images(doc: &Html, base: &Url) -> Vec<String> {
    let Ok(selector) =
        Selector::parse("#tab-classic img, .wp-block-image img, .blocks-gallery-item img")
    else {
        return Vec::new();
    };
    let mut images: Vec<String> = Vec::new();
    for img in doc.select(&selector) {
        for attr in ["data-src", "data-lazy-src", "src"] {
            let Some(url) = abs_url(base, img, attr) else {
                continue;
            };
            if !url.contains("/wp-content/uploads/") {
                continue;
            }
            let url = SIZE_SUFFIX
                .as_ref()
                .map_or_else(|| url.clone(), |re| re.replace(&url, "$1").into_owned());
            if !images.contains(&url) {
                images.push(url);
            }
            break;
        }
    }
    images
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> Option<String> {
    element
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| base.join(value).ok())
        .map(|url| url.to_string())
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}{}", manga.url)
}

fn chapter_url(chapter: &SChapter) -> String {
    format!("{BASE_URL}{}", chapter.url)
}

fn selected_section(changes: &[FilterChange]) -> Option<i32> {
    let state = changes
        .iter()
        .find(|change| change.position == 1)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|state| *state < SECTIONS.len())
        .unwrap_or(0);
    SECTIONS.get(state)?.1
}

fn selected_sort(changes: &[FilterChange]) -> SortSelection {
    changes
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.sort_state)
        .unwrap_or(SortSelection {
            index: 0,
            ascending: false,
        })
}

#[async_trait]
impl Source for HentaiIta {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Sort {
                name: "Ordina per".to_owned(),
                values: vec![
                    "Data di uscita".to_owned(),
                    "Ultimo aggiornamento".to_owned(),
                    "Titolo".to_owned(),
                    "Pertinenza (con testo)".to_owned(),
                ],
                default: Some(SortSelection {
                    index: 0,
                    ascending: false,
                }),
            },
            Filter::Select {
                name: "Sezione".to_owned(),
                values: SECTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_NOTE.to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let query = Query {
            section: SECTIONS.last().and_then(|(_, id)| *id),
            ..Query::default()
        };
        self.api_listing(page, &query).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.api_listing(page, &Query::default()).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = selected_sort(filters);
        let index = usize::try_from(sort.index).unwrap_or(0);
        let search = Query {
            text: query.trim().to_owned(),
            sort: SortMode::from_index(index),
            ascending: sort.ascending,
            section: selected_section(filters),
        };
        self.api_listing(page, &search).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga
            .url
            .trim_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_owned();
        let Some(post) = self.fetch_post(&slug, true).await? else {
            return Err(SourceError::Io {
                host_unreachable: false,
            });
        };
        if !is_allowed(&post.class_list(), &post.plain_title()) {
            return Err(SourceError::Io {
                host_unreachable: false,
            });
        }
        let mut updated = manga;
        updated.title = Some(post.plain_title());
        if let Some(thumbnail) = post.thumbnail() {
            updated.thumbnail_url = Some(thumbnail);
        }
        updated.genre = Some(genre(&post));
        updated.description = synopsis(&post.content_text());
        updated.status = 2;
        updated.update_strategy = UpdateStrategy::OnlyFetchOnce;
        updated.initialized = true;
        let chapter = SChapter {
            url: updated.url.clone(),
            name: "Capitolo unico".to_owned(),
            chapter_number: 1.0,
            date_upload: post.date_gmt.as_deref().map_or(0, parse_date),
            ..SChapter::default()
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters: vec![chapter],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let images = self.page_images(chapter).await?;
        Ok(images
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_listing_query_in_the_recorded_order() {
        let query = Query {
            section: Some(498),
            ..Query::default()
        };
        assert_eq!(
            HentaiIta::posts_url(&query, 1).ok().map(|url| url.to_string()),
            Some("https://hentai-ita.net/wp-json/wp/v2/posts?page=1&per_page=24&categories%5Bterms%5D=498&categories%5Boperator%5D=AND&categories_exclude=145%2C146%2C204%2C368%2C58%2C409%2C332%2C67%2C181%2C53%2C442%2C315%2C317&orderby=date&order=desc&_embed=wp%3Afeaturedmedia&_fields=id%2Cslug%2Clink%2Ctitle%2Cdate_gmt%2Cclass_list%2C_links.wp%3Afeaturedmedia%2C_embedded".to_owned())
        );
    }

    #[test]
    fn relevance_falls_back_to_date_without_text() {
        let query = Query {
            sort: SortMode::Relevance,
            ..Query::default()
        };
        assert!(HentaiIta::posts_url(&query, 1).is_ok_and(|url| {
            url.query_pairs()
                .any(|(key, value)| key == "orderby" && value == "date")
        }));
    }

    #[test]
    fn cleans_synopses_and_blocks_low_titles() {
        assert_eq!(
            synopsis("[embed]A short but valid synopsis here[/embed]\n\n\nnext line").as_deref(),
            Some("A short but valid synopsis here\n\nnext line")
        );
        assert_eq!(synopsis("too short"), None);
        assert!(is_allowed(
            &["category-romance".to_owned()],
            "A normal title"
        ));
        assert!(!is_allowed(
            &["category-boruto".to_owned()],
            "A normal title"
        ));
        assert!(!is_allowed(&[], "A loli title"));
    }

    #[test]
    fn decodes_title_entities_and_parses_dates() {
        assert_eq!(
            crate::dto::unescape_entities("L&#8217;amore &amp; altro"),
            "L’amore & altro"
        );
        assert_eq!(parse_date("2025-04-23T05:34:24"), 1_745_386_464_000);
        assert_eq!(parse_date("nope"), 0);
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
