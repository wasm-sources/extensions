use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, Preference, SChapter, SManga,
    Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{
    abs_url, attr_or_null, contains_text, jsoup_text, next_element_sibling, strip_domain,
    text_or_null,
};
use crate::reader::ReaderData;

mod html;
mod reader;

#[cfg(target_arch = "wasm32")]
mod wasm;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub const BASE_URL: &str = "https://hentaihere.com";
const SOURCE_ID: i64 = 7_266_624_490_370_375_187;
const SOURCE_NAME: &str = "HentaiHere";

const SORTS: &[(&str, &str)] = &[
    ("newest", "Newest"),
    ("most-viewed", "Most Read"),
    ("top-rated", "Highest Rated"),
    ("yesterday", "Top Yesterday"),
    ("last-week", "Top Last Week"),
    ("last-month", "Top Last Month"),
    ("alphabetical", "A to Z"),
];

const STATUSES: &[(&str, &str)] = &[
    ("", "All"),
    ("ongoing", "Ongoing"),
    ("completed", "Completed"),
];

const CATEGORIES: &[(&str, &str)] = &[
    ("t34", "Adult"),
    ("t7", "Anal"),
    ("t372", "Beastiality"),
    ("t20", "Big Breasts"),
    ("t43", "Comedy"),
    ("t46", "Compilation"),
    ("t42", "Doujinshi"),
    ("t40", "Ecchi"),
    ("t6", "Fantasy"),
    ("t14", "Futanari"),
    ("t302", "Guro"),
    ("t31", "Harem"),
    ("t15", "Incest"),
    ("t2650", "Isekai (Otherworld)"),
    ("t2158", "Korean Comic"),
    ("t50", "Licensed"),
    ("t17", "Lolicon"),
    ("t30", "Mecha"),
    ("t2503", "No Penetration"),
    ("t33", "Oneshot"),
    ("t23", "Rape"),
    ("t567", "Reverse Harem"),
    ("t41", "Romance"),
    ("t432", "Scat"),
    ("t48", "School Life"),
    ("t5", "Sci-fi"),
    ("t32", "Serialized"),
    ("t44", "Shotacon"),
    ("t49", "Tragedy"),
    ("t47", "Uncensored"),
    ("t27", "Yaoi"),
    ("t28", "Yuri"),
];

const ALPHABET_EXTRA: &[(&str, &str)] = &[("", "All"), ("0-9", "#")];

const CHAPTER_NUMBER_PREFIX: &str = "Chapter";

struct Selectors {
    cards: Selector,
    card_link: Selector,
    card_title: Selector,
    card_image: Selector,
    next_link: Selector,
    chapter_options: Selector,
    details: Selector,
    detail_terms: Selector,
    tags: Selector,
    title: Selector,
    image_meta: Selector,
    reader_script: Selector,
}

impl Selectors {
    fn parse(css: &str) -> Result<Selector, SourceError> {
        Selector::parse(css)
            .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
    }

    fn new() -> Result<Self, SourceError> {
        Ok(Self {
            cards: Self::parse("article.card[data-card]")?,
            card_link: Self::parse("a")?,
            card_title: Self::parse("h3")?,
            card_image: Self::parse("img")?,
            next_link: Self::parse("a[rel=next]")?,
            chapter_options: Self::parse("#preview-chapter option")?,
            details: Self::parse("dl[aria-label=Details]")?,
            detail_terms: Self::parse("dt")?,
            tags: Self::parse("ul[aria-label=Tags] a")?,
            title: Self::parse("h1#book-title")?,
            image_meta: Self::parse("meta[property=\"og:image\"]")?,
            reader_script: Self::parse("script[data-reader-data]")?,
        })
    }
}

pub struct HentaiHere {
    info: SourceInfo,
    net: Net,
}

fn alphabet_values() -> Vec<String> {
    ALPHABET_EXTRA
        .iter()
        .map(|(_, label)| (*label).to_owned())
        .chain(('a'..='z').map(|letter| letter.to_string().to_uppercase()))
        .collect()
}

fn select_state(filters: &[FilterChange], position: i32, fallback: usize) -> usize {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(fallback)
}

fn option_value(options: &'static [(&'static str, &'static str)], state: usize) -> &'static str {
    options.get(state).map_or("", |(value, _)| *value)
}

fn chapter_number(name: &str) -> f32 {
    let tail = name
        .strip_prefix(CHAPTER_NUMBER_PREFIX)
        .unwrap_or(name)
        .trim_start();
    let digits: String = tail
        .chars()
        .take_while(|ch| ch.is_ascii_digit() || *ch == '.')
        .collect();
    digits.parse::<f32>().unwrap_or(-1.0)
}

impl HentaiHere {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((document, base))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }
}

fn parse_manga_list(
    document: &Html,
    base: &Url,
    selectors: &Selectors,
) -> Result<MangasPage, SourceError> {
    let mut mangas = Vec::new();
    for card in document.select(&selectors.cards) {
        let link = card
            .select(&selectors.card_link)
            .next()
            .ok_or_else(|| SourceError::Other("Missing card link".to_owned()))?;
        let title = card
            .select(&selectors.card_title)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("Missing card title".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(title),
            thumbnail_url: card
                .select(&selectors.card_image)
                .next()
                .map(|image| abs_url(base, image, "src"))
                .filter(|url| !url.is_empty()),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: document.select(&selectors.next_link).next().is_some(),
    })
}

fn detail_value(details: ElementRef<'_>, selectors: &Selectors, label: &str) -> Option<String> {
    let term = details
        .select(&selectors.detail_terms)
        .find(|term| contains_text(*term, label))?;
    let value = next_element_sibling(term)?;
    text_or_null(value)
}

fn apply_details(
    document: &Html,
    manga: &mut SManga,
    selectors: &Selectors,
) -> Result<(), SourceError> {
    let title = document
        .select(&selectors.title)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("Missing manga title".to_owned()))?;
    manga.title = Some(title);
    if let Some(details) = document.select(&selectors.details).next() {
        manga.author = detail_value(details, selectors, "Artist")
            .or_else(|| detail_value(details, selectors, "Author"));
        manga.status = match detail_value(details, selectors, "Status")
            .map(|status| status.to_lowercase())
            .as_deref()
        {
            Some("completed") => 2,
            Some("ongoing") => 1,
            _ => 0,
        };
    }
    manga.genre = Some(
        document
            .select(&selectors.tags)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", "),
    );
    manga.thumbnail_url = document
        .select(&selectors.image_meta)
        .next()
        .and_then(|meta| attr_or_null(meta, "content"));
    Ok(())
}

#[async_trait]
impl Source for HentaiHere {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Filters below are ignored for text search.".to_owned(),
            },
            Filter::Select {
                name: "Sort".to_owned(),
                values: SORTS.iter().map(|(_, label)| (*label).to_owned()).collect(),
                default: 1,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Starts With".to_owned(),
                values: alphabet_values(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(_, label)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Category".to_owned(),
                values: CATEGORIES
                    .iter()
                    .map(|(_, label)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: ext_common::api::PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search(page, "", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let selectors = Selectors::new()?;
        let (document, base) = self
            .get_document(format!("{BASE_URL}/browse/newest/page-{page}"))
            .await?;
        parse_manga_list(&document, &base, &selectors)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = option_value(SORTS, select_state(filters, 1, 1));
        let alphabet = option_value(ALPHABET_EXTRA, select_state(filters, 3, 0));
        let status = option_value(STATUSES, select_state(filters, 5, 0));
        let category = option_value(CATEGORIES, select_state(filters, 7, 0));

        let url = if query.is_empty() {
            let mut path = String::from(if category.is_empty() {
                "/browse"
            } else {
                "/category/"
            });
            if !category.is_empty() {
                path.push_str(category.strip_prefix('t').unwrap_or(category));
            }
            if !status.is_empty() {
                path.push('/');
                path.push_str(status);
            }
            if !alphabet.is_empty() {
                path.push('/');
                path.push_str(alphabet);
            }
            path.push('/');
            path.push_str(sort);
            if page > 1 {
                path.push_str("/page-");
                path.push_str(&page.to_string());
            }
            format!("{BASE_URL}{path}")
        } else {
            format!("{BASE_URL}/search?q={}&page={page}", encode_query(query))
        };

        let selectors = Selectors::new()?;
        let (document, base) = self.get_document(url).await?;
        parse_manga_list(&document, &base, &selectors)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let selectors = Selectors::new()?;
        let (document, base) = self.get_document(Self::manga_url(&manga)).await?;

        let chapters = document
            .select(&selectors.chapter_options)
            .map(|option| {
                let text = jsoup_text(option);
                let name = text
                    .strip_suffix("(latest)")
                    .unwrap_or(&text)
                    .trim()
                    .to_owned();
                SChapter {
                    url: strip_domain(&abs_url(&base, option, "data-read")),
                    chapter_number: chapter_number(&name),
                    name,
                    ..SChapter::default()
                }
            })
            .collect();

        let mut updated = manga;
        apply_details(&document, &mut updated, &selectors)?;
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters,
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
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let selectors = Selectors::new()?;
        let (document, _) = self
            .get_document(format!("{BASE_URL}{}", chapter.url))
            .await?;
        let Some(script) = document.select(&selectors.reader_script).next() else {
            return Ok(Vec::new());
        };
        let data: ReaderData = serde_json::from_str(&script.text().collect::<String>())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(data.to_page_list())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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

fn encode_query(value: &str) -> String {
    use std::fmt::Write as _;

    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if !(0x20..0x7f).contains(&byte) || b" \"'<>#&=".contains(&byte) {
            let _formatted = write!(out, "%{byte:02X}");
        } else {
            out.push(char::from(byte));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_numbers_parse_from_the_option_text() {
        assert_eq!(chapter_number("Chapter 38 - Sweet Guy 75"), 38.0);
        assert_eq!(chapter_number("Chapter 5.5 - Extra"), 5.5);
        assert_eq!(chapter_number("Chapter"), -1.0);
        assert_eq!(chapter_number("Unknown"), -1.0);
    }

    #[test]
    fn alphabet_values_cover_digits_and_letters() {
        let values = alphabet_values();
        assert_eq!(values.len(), 28);
        assert_eq!(*values.first().unwrap(), "All");
        assert_eq!(*values.get(1).unwrap(), "#");
        assert_eq!(*values.get(2).unwrap(), "A");
        assert_eq!(*values.get(27).unwrap(), "Z");
    }

    #[test]
    fn select_states_fall_back_to_the_defaults() {
        assert_eq!(select_state(&[], 1, 1), 1);
        assert_eq!(select_state(&[], 7, 0), 0);
        assert_eq!(option_value(CATEGORIES, 0), "t34");
        assert_eq!(option_value(SORTS, 1), "most-viewed");
        assert_eq!(option_value(STATUSES, 0), "");
    }

    #[test]
    fn query_encoding_matches_okhttp() {
        assert_eq!(encode_query("love"), "love");
        assert_eq!(encode_query("a b"), "a%20b");
    }
}
