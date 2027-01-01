mod html;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{
    abs_url, doc_base_url, elements_each_text, elements_text, jsoup_text, own_text, parse_selector,
    strip_domain,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://gensura.net";
const ADV_SEARCH: &str = "https://gensura.net/advanced-search";
const SOURCE_ID: i64 = 6_602_595_408_477_221_375;
const COMPLETED: i32 = 2;
const PREF_SHOW_ALL_CHAPTERS: &str = "pref_show_all_chapters";

const TYPES: &[(&str, &str)] = &[("All", "0"), ("Manga", "1"), ("Doujinshi", "2")];
const SORTS: &[(&str, &str)] = &[
    ("Newest", "2"),
    ("Popular", "1"),
    ("Relevance", "0"),
    ("Best Rated", "3"),
    ("Most Viewed", "4"),
];

static CHAPTER_INFO_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^#?([0-9.]+)\s+(.+)$").ok());

pub struct Mangahen {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    show_all_chapters: Mutex<bool>,
    tags: Mutex<Option<HashMap<String, String>>>,
}

#[derive(Default)]
struct SearchTerms {
    sort: usize,
    kind: usize,
    tags: String,
}

fn missing(selector: &str) -> SourceError {
    SourceError::Other(format!("missing element {selector}"))
}

fn okhttp_encode(input: &str) -> String {
    const EXCLUDED: &[char] = &[' ', '"', '\'', '<', '>', '#', '&', '=', '+', '%'];
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        let ch = char::from(*byte);
        if ch.is_ascii_graphic() && !EXCLUDED.contains(&ch) {
            out.push(ch);
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn build_filters() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Sort by".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "Types".to_owned(),
            values: TYPES.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Separate tags with commas (,)".to_owned(),
        },
        Filter::Header {
            name: "Prepend with dash (-) to exclude".to_owned(),
        },
        Filter::Text {
            name: "Tags".to_owned(),
            default: String::new(),
        },
    ]
}

fn search_terms(changes: &[FilterChange]) -> SearchTerms {
    let mut terms = SearchTerms::default();
    for change in changes {
        match change.position {
            0 => {
                if let Some(index) = change
                    .select_state
                    .and_then(|value| usize::try_from(value).ok())
                    .filter(|index| *index < SORTS.len())
                {
                    terms.sort = index;
                }
            }
            1 => {
                if let Some(index) = change
                    .select_state
                    .and_then(|value| usize::try_from(value).ok())
                    .filter(|index| *index < TYPES.len())
                {
                    terms.kind = index;
                }
            }
            5 => {
                if let Some(text) = &change.text_state {
                    text.clone_into(&mut terms.tags);
                }
            }
            _ => {}
        }
    }
    terms
}

fn parse_listing(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cards = parse_selector("a[href^='/manga/']")?;
    let mut mangas = Vec::new();
    for element in doc.select(&cards) {
        let heading = element
            .select(&parse_selector("h2")?)
            .next()
            .ok_or_else(|| missing("h2"))?;
        let image = element
            .select(&parse_selector("img")?)
            .next()
            .ok_or_else(|| missing("img"))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, element, "href")),
            title: Some(own_text(heading)),
            thumbnail_url: Some(abs_url(base, image, "src")),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        });
    }
    let page_links = parse_selector("a[href*='page']")?;
    let has_next_page = doc
        .select(&page_links)
        .any(|element| jsoup_text(element).is_empty());
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn split_titles(text: &str) -> Vec<String> {
    text.split(" | ").map(str::to_owned).collect()
}

fn chapter_title(doc: &Html) -> Result<String, SourceError> {
    let heading = doc
        .select(&parse_selector("h1.font-semibold")?)
        .next()
        .ok_or_else(|| missing("h1.font-semibold"))?;
    let titles = split_titles(&jsoup_text(heading));
    titles
        .first()
        .cloned()
        .ok_or_else(|| missing("h1.font-semibold"))
}

fn chapter_name(number: f32, title: &str) -> String {
    format!("{number} - {title}")
}

fn chapter_element(element: ElementRef<'_>, doc: &Html) -> Result<SChapter, SourceError> {
    let link = element
        .select(&parse_selector("a")?)
        .next()
        .ok_or_else(|| missing("a"))?;
    let text = jsoup_text(link);
    let (number, title) = match CHAPTER_INFO_RE.as_ref().and_then(|re| re.captures(&text)) {
        Some(captures) => {
            let number = captures
                .get(1)
                .map_or("", |group| group.as_str())
                .parse::<f32>()
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let title = captures
                .get(2)
                .map_or_else(String::new, |group| group.as_str().to_owned());
            (number, title)
        }
        None => (1.0, chapter_title(doc)?),
    };
    Ok(SChapter {
        url: strip_domain(link.attr("href").unwrap_or_default()),
        name: chapter_name(number, &title),
        number: Some(number.to_string()),
        chapter_number: number,
        ..SChapter::default()
    })
}

fn thumbnail(doc: &Html, base: &Url) -> Result<Option<String>, SourceError> {
    let thumbnail_url = doc
        .select(&parse_selector("img[src*='thumbnail'].w-96")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    Ok(thumbnail_url)
}

fn manga_details(
    manga: &SManga,
    doc: &Html,
    base: &Url,
    show_all: bool,
) -> Result<SManga, SourceError> {
    let heading = doc
        .select(&parse_selector("h1.font-semibold")?)
        .next()
        .ok_or_else(|| missing("h1.font-semibold"))?;
    let titles = split_titles(&jsoup_text(heading));
    let title = titles
        .first()
        .cloned()
        .ok_or_else(|| missing("h1.font-semibold"))?;
    let authors = elements_each_text(doc.select(&parse_selector("a[href*='/circles/']")?));
    let artists = elements_each_text(doc.select(&parse_selector("a[href*='/authors/']")?));
    let altit = doc
        .select(&parse_selector("h2.text-lg.font-medium")?)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(" ");
    let main_series = doc
        .select(&parse_selector("h2.text-primary")?)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(" ");
    let genre = elements_each_text(doc.select(&parse_selector("a[href*='/tags/']")?));
    let author = if authors.is_empty() {
        artists.clone()
    } else {
        authors
    };
    let categories = elements_text(doc.select(&parse_selector("a[href*='/categories/']")?));
    let parodies = elements_text(doc.select(&parse_selector("a[href*='/parodies/']")?));
    let circles = elements_text(doc.select(&parse_selector("a[href*='/circles/']")?));
    let page_rows = elements_text(rows_containing(doc, "page")?.into_iter());
    let view_rows = elements_text(rows_containing(doc, "view")?.into_iter());
    let description = build_description(&DescriptionParts {
        alternatives: titles.get(1).map(String::as_str),
        altit: &altit,
        categories: &categories,
        parodies: &parodies,
        circles: &circles,
        page_rows: &page_rows,
        view_rows: &view_rows,
        main_series: &main_series,
        show_all,
    });
    let thumbnail_url = thumbnail(doc, base)?;
    Ok(SManga {
        url: manga.url.clone(),
        title: Some(title),
        thumbnail_url,
        artist: Some(artists),
        author: Some(author),
        alt_titles: titles
            .get(1)
            .cloned()
            .into_iter()
            .chain(Some(altit).filter(|v| !v.is_empty()))
            .collect(),
        stats: ext_common::api::MangaStats {
            views: view_rows
                .split_whitespace()
                .next_back()
                .and_then(parse_count),
            ..Default::default()
        },
        extra_info: [
            (
                "Categories",
                Some(elements_each_text(
                    doc.select(&parse_selector("a[href*='/categories/']")?),
                )),
            ),
            (
                "Parodies",
                Some(elements_each_text(
                    doc.select(&parse_selector("a[href*='/parodies/']")?),
                )),
            ),
            (
                "Circles",
                Some(elements_each_text(
                    doc.select(&parse_selector("a[href*='/circles/']")?),
                )),
            ),
            ("Main Series", show_all.then_some(main_series)),
        ]
        .into_iter()
        .filter_map(|(label, value)| {
            Some(ext_common::api::ExtraInfo {
                label: label.to_owned(),
                value: value.filter(|v| !v.is_empty())?,
            })
        })
        .collect(),
        description: Some(description),
        genre: Some(genre),
        status: COMPLETED,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        ..SManga::default()
    })
}

struct DescriptionParts<'a> {
    alternatives: Option<&'a str>,
    altit: &'a str,
    categories: &'a str,
    parodies: &'a str,
    circles: &'a str,
    page_rows: &'a str,
    view_rows: &'a str,
    main_series: &'a str,
    show_all: bool,
}

fn build_description(parts: &DescriptionParts<'_>) -> String {
    let mut description = String::new();
    if let Some(alternative) = parts.alternatives {
        description.push_str("Alternative Titles: \n");
        description.push_str("- ");
        description.push_str(alternative);
        description.push('\n');
        if !parts.altit.trim().is_empty() {
            description.push_str("- ");
            description.push_str(parts.altit);
            description.push('\n');
        }
        description.push('\n');
    }
    description.push_str("Categories: ");
    description.push_str(parts.categories);
    description.push('\n');
    description.push_str("Parodies: ");
    description.push_str(parts.parodies);
    description.push('\n');
    description.push_str("Circles: ");
    description.push_str(parts.circles);
    description.push_str("\n\n");
    description.push_str(parts.page_rows);
    description.push('\n');
    description.push_str(parts.view_rows);
    description.push('\n');
    if !parts.main_series.trim().is_empty() && parts.show_all {
        description.push_str("\nMain Series: ");
        description.push_str(parts.main_series);
        description.push('\n');
    }
    description
}

fn rows_containing<'a>(doc: &'a Html, needle: &str) -> Result<Vec<ElementRef<'a>>, SourceError> {
    Ok(doc
        .select(&parse_selector("tr")?)
        .filter(|row| jsoup_text(*row).to_lowercase().contains(needle))
        .collect())
}

impl Mangahen {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Gensura".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Gensura ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            show_all_chapters: Mutex::new(true),
            tags: Mutex::new(None),
        }
    }

    fn show_all_chapters(&self) -> bool {
        self.show_all_chapters.lock().is_ok_and(|guard| *guard)
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn tags_list(&self) -> Result<HashMap<String, String>, SourceError> {
        if let Ok(guard) = self.tags.lock()
            && let Some(tags) = guard.as_ref()
        {
            return Ok(tags.clone());
        }
        let (doc, _base) = self.get_doc(&format!("{ADV_SEARCH}/")).await?;
        let selector = parse_selector("li[onclick='updateTag(this)']")?;
        let tags: HashMap<String, String> = doc
            .select(&selector)
            .filter_map(|element| {
                let value = element.attr("data-value").map(str::to_owned)?;
                Some((own_text(element).to_lowercase(), value))
            })
            .collect();
        if let Ok(mut guard) = self.tags.lock() {
            *guard = Some(tags.clone());
        }
        Ok(tags)
    }
}

#[async_trait]
impl Source for Mangahen {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::SwitchPreference {
            key: Some(PREF_SHOW_ALL_CHAPTERS.to_owned()),
            title: Some("Show All Chapters".to_owned()),
            summary: Some("Display every chapter shown in a manga's page".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.show_all_chapters()),
            default: true,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(enabled) = value
            && let Ok(mut guard) = self.show_all_chapters.lock()
        {
            *guard = enabled;
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_doc(&format!("{ADV_SEARCH}/?search=1&type=0&sort=1&page={page}"))
            .await?;
        parse_listing(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_doc(&format!("{ADV_SEARCH}/?search=1&type=0&sort=2&page={page}"))
            .await?;
        parse_listing(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let terms = search_terms(filters);
        let tags = self.tags_list().await?;
        let mut include_tags = Vec::new();
        let mut exclude_tags = Vec::new();
        for raw in terms.tags.split(',').filter(|tag| !tag.trim().is_empty()) {
            let trimmed = raw.trim().to_lowercase();
            if let Some(name) = trimmed.strip_prefix('-') {
                if let Some(value) = tags.get(name.trim()) {
                    exclude_tags.push(value.clone());
                }
            } else if let Some(value) = tags.get(&trimmed) {
                include_tags.push(value.clone());
            }
        }
        let mut query_pairs = vec![
            format!(
                "sort={}",
                SORTS
                    .get(terms.sort)
                    .ok_or_else(|| SourceError::Other("invalid SORTS index".to_owned()))?
                    .1
            ),
            format!(
                "type={}",
                TYPES
                    .get(terms.kind)
                    .ok_or_else(|| SourceError::Other("invalid TYPES index".to_owned()))?
                    .1
            ),
            format!("name={}", okhttp_encode(query)),
            "search=1".to_owned(),
        ];
        if !include_tags.is_empty() {
            query_pairs.push(format!("include_tags={}", include_tags.join(",")));
        }
        if !exclude_tags.is_empty() {
            query_pairs.push(format!("exclude_tags={}", exclude_tags.join(",")));
        }
        if page > 1 {
            query_pairs.push(format!("page={page}"));
        }
        let url = format!("{ADV_SEARCH}/?{}", query_pairs.join("&"));
        let (doc, base) = self.get_doc(&url).await?;
        parse_listing(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let show_all = self.show_all_chapters();
        let (doc, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        let available = doc.select(&parse_selector("div.gap-1 > ul")?).next();
        let details = if fetch_details {
            manga_details(&manga, &doc, &base, show_all)?
        } else {
            manga.clone()
        };
        if available.is_none() || !show_all {
            let title = chapter_title(&doc)?;
            return Ok(MangaUpdate {
                manga: details,
                chapters: vec![SChapter {
                    url: strip_domain(&manga.url),
                    name: chapter_name(1.0, &title),
                    number: Some("1".to_owned()),
                    chapter_number: 1.0,
                    ..SChapter::default()
                }],
                related: None,
            });
        }
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: details,
                chapters,
                related: None,
            });
        }
        let available = available.ok_or_else(|| missing("div.gap-1 > ul"))?;
        let mut all_chapters = Vec::new();
        for element in available.select(&parse_selector("li")?) {
            all_chapters.push(chapter_element(element, &doc)?);
        }
        all_chapters.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
        Ok(MangaUpdate {
            manga: details,
            chapters: all_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&Self::chapter_url(chapter)).await?;
        let selector = parse_selector(
            "img[src*='images']:not(img[src*='thumbnail']).w-full, img[data-src*='images']",
        )?;
        Ok(doc
            .select(&selector)
            .enumerate()
            .map(|(index, element)| {
                let image = {
                    let src = abs_url(&base, element, "src");
                    if src.is_empty() {
                        abs_url(&base, element, "data-src")
                    } else {
                        src
                    }
                };
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image.replace("-t.", ".")),
                    music_key: None,
                }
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

fn parse_count(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let raw = text.get(start..)?;
    let end = raw
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, ',' | '.'))
        .unwrap_or(raw.len());
    let digits = raw.get(..end)?;
    let scale = match raw
        .get(end..)?
        .trim_start()
        .chars()
        .next()
        .unwrap_or(' ')
        .to_ascii_lowercase()
    {
        'k' => 3,
        'm' => 6,
        'b' => 9,
        _ => 0,
    };
    if scale == 0 {
        return digits.replace([',', '.'], "").parse().ok();
    }
    let (whole, fraction) = digits.split_once([',', '.']).unwrap_or((digits, ""));
    let padded = format!("{fraction:0<scale$}");
    format!("{whole}{}", padded.get(..scale)?).parse().ok()
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_names_pair_number_and_title() {
        assert_eq!(chapter_name(2.0, "Karakaix 2"), "2 - Karakaix 2");
        assert_eq!(chapter_name(2.5, "Bonus"), "2.5 - Bonus");
    }

    #[test]
    fn tag_queries_only_encode_what_the_client_encodes() {
        assert_eq!(okhttp_encode("a b"), "a%20b");
        assert_eq!(okhttp_encode("1,2"), "1,2");
        assert_eq!(okhttp_encode("ä"), "%C3%A4");
    }

    #[test]
    fn filter_urls_follow_the_declaration_order() {
        let changes = [FilterChange {
            position: 0,
            select_state: Some(2),
            ..FilterChange::default()
        }];
        let terms = search_terms(&changes);
        assert_eq!(SORTS.get(terms.sort).unwrap().1, "0");
        assert_eq!(TYPES.get(terms.kind).unwrap().1, "0");
        assert_eq!(terms.tags, "");
    }
}
