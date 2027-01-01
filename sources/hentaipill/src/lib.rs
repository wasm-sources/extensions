mod html;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDateTime, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentaipill.com";
const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Latest", ""),
    ("Popular", "popular"),
    ("Relevant", "relevant"),
];
const CATEGORY_OPTIONS: &[(&str, &str); 7] = &[
    ("Popular", "popular"),
    ("Rising", "rising"),
    ("Latest", "language/english"),
    ("Doujin", "category/doujin"),
    ("Manga", "category/manga"),
    ("Comic", "category/comic-hentai"),
    ("CG", "category/cg-hentai"),
];
const TAG_FILTERS: &[(&str, &str, &str); 4] = &[
    ("Genre", "genre", "drunk female"),
    ("Parody", "parody", "fate grand order"),
    ("Character", "character", "raiden shogun"),
    ("Artist", "artist", "panqlao"),
];

static SLUG_REGEX: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[^a-z0-9]+").ok());

pub struct HentaiPill {
    info: SourceInfo,
    net: Net,
}

impl HentaiPill {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 5_744_141_040_135_150_417,
                name: "HentaiPill".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("HentaiPill ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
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

    async fn get_manga_list(&self, path: &str, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?;
            for part in path.split('/') {
                if !part.is_empty() {
                    segments.push(part);
                }
            }
            if page > 1 {
                segments.push(&page.to_string());
            }
        }
        let (doc, base) = self.get_doc(url.as_str()).await?;
        parse_manga_list(&doc, &base)
    }

    async fn search_page(
        &self,
        query: &str,
        page: i32,
        sort: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/search"))
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("q", query.trim());
            pairs.append_pair("page", &page.to_string());
            if let Some(sort) = sort {
                pairs.append_pair("sort", sort);
            }
        }
        let (doc, base) = self.get_doc(url.as_str()).await?;
        parse_manga_list(&doc, &base)
    }

    async fn get_details_and_chapter(
        &self,
        manga: &SManga,
    ) -> Result<(SManga, SChapter), SourceError> {
        let (doc, base) = self.get_doc(&manga_url(manga)).await?;
        let title = doc
            .select(&parse_selector("div.reading-page-header h1")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let artist = table_row(&doc, "Artists")?;
        let description = {
            let mut text = String::new();
            if let Some(parodies) = table_row(&doc, "Parodies")? {
                text.push_str("Parodies: ");
                text.push_str(&parodies);
                text.push('\n');
            }
            if let Some(characters) = table_row(&doc, "Characters")? {
                text.push_str("Characters: ");
                text.push_str(&characters);
                text.push('\n');
            }
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_owned())
        };
        let date_text = doc
            .select(&parse_selector("div.reading-page-header-data span")?)
            .next()
            .map_or_default(own_text);
        let details = SManga {
            url: manga.url.clone(),
            title: Some(jsoup_text(title)),
            thumbnail_url: doc
                .select(&parse_selector("button.js-button-favorite")?)
                .next()
                .map(|button| abs_url(&base, button, "data-cover")),
            artist: artist.clone(),
            author: artist,
            genre: table_row(&doc, "Tags")?,
            description,
            status: 2,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            ..SManga::default()
        };
        let chapter = SChapter {
            url: manga.url.clone(),
            name: "Chapter".to_owned(),
            date_upload: parse_date(&date_text),
            ..SChapter::default()
        };
        Ok((details, chapter))
    }
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}/gallery/{}", manga.url)
}

fn chapter_url(chapter: &SChapter) -> String {
    format!("{BASE_URL}/gallery/{}", chapter.url)
}

fn own_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    for child in element.children() {
        match child.value() {
            Node::Text(text) => raw.push_str(&text.text),
            Node::Element(tag) if tag.name() == "br" => raw.push(' '),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_date(text: &str) -> i64 {
    let Ok(date) = NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M") else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(0) else {
        return 0;
    };
    offset
        .from_local_datetime(&date)
        .single()
        .map_or(0, |value| value.timestamp_millis())
}

fn table_row(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let rows = parse_selector(".table-row")?;
    let labels = parse_selector(".table-label")?;
    let values = parse_selector(".table-value a")?;
    let wanted = label.to_lowercase();
    for row in doc.select(&rows) {
        let matches = row
            .select(&labels)
            .any(|element| own_text(element).to_lowercase().contains(&wanted));
        if matches {
            let joined = row
                .select(&values)
                .map(jsoup_text)
                .collect::<Vec<_>>()
                .join(", ");
            return Ok((!joined.is_empty()).then_some(joined));
        }
    }
    Ok(None)
}

fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cards = parse_selector("div.galleries-list > div.gallery-item")?;
    let link_selector = parse_selector("a[href*=\"/gallery/\"]")?;
    let span_selector = parse_selector("span")?;
    let image_selector = parse_selector("img.lazy")?;
    let next_selector = parse_selector("ul.pagination a[rel=next]")?;
    let mut mangas = Vec::new();
    for card in doc.select(&cards) {
        let Some(link) = card.select(&link_selector).next() else {
            continue;
        };
        let url = Url::parse(&abs_url(base, link, "href"))
            .ok()
            .and_then(|parsed| {
                parsed
                    .path_segments()
                    .and_then(|mut segments| segments.nth(1).map(str::to_owned))
            })
            .unwrap_or_default();
        let title = link.select(&span_selector).next().map(jsoup_text);
        mangas.push(SManga {
            url,
            title,
            thumbnail_url: link
                .select(&image_selector)
                .next()
                .map(|image| abs_url(base, image, "data-src")),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_selector).next().is_some(),
    })
}

fn to_slug(text: &str) -> String {
    let lowered = text.to_lowercase();
    SLUG_REGEX.as_ref().map_or_else(
        || lowered.trim_matches('-').to_owned(),
        |regex| {
            regex
                .replace_all(&lowered, "-")
                .trim_matches('-')
                .to_owned()
        },
    )
}

#[async_trait]
impl Source for HentaiPill {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut filters = vec![
            Filter::Header {
                name: "Sort only applies to text search".to_owned(),
            },
            Filter::Select {
                name: "Sort by".to_owned(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Ignored with text search; the first filled-in tag is used".to_owned(),
            },
        ];
        for (name, _, example) in TAG_FILTERS {
            filters.push(Filter::Text {
                name: format!("{name} (e.g. {example})"),
                default: String::new(),
            });
        }
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Select {
            name: "Category".to_owned(),
            values: CATEGORY_OPTIONS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        });
        Ok(filters)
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
        self.get_manga_list("popular", page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_manga_list("language/english", page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            let sort = filters
                .iter()
                .find(|change| change.position == 1)
                .and_then(|change| change.select_state)
                .and_then(|value| usize::try_from(value).ok())
                .and_then(|state| SORT_OPTIONS.get(state).map(|(_, value)| *value))
                .filter(|value| !value.is_empty());
            return self.search_page(query, page, sort).await;
        }
        let tag = filters
            .iter()
            .filter(|change| (4..8).contains(&change.position))
            .find_map(|change| {
                change
                    .text_state
                    .as_deref()
                    .filter(|state| !state.trim().is_empty())
                    .map(|state| (change.position, state))
            });
        let path = if let Some((position, state)) = tag {
            let index = usize::try_from(position - 4).unwrap_or_default();
            let (_, name, _) = TAG_FILTERS.get(index).copied().unwrap_or(TAG_FILTERS[0]);
            format!("{name}/{}", to_slug(state))
        } else {
            let state = filters
                .iter()
                .find(|change| change.position == 9)
                .and_then(|change| change.select_state)
                .and_then(|value| usize::try_from(value).ok())
                .unwrap_or(0);
            CATEGORY_OPTIONS
                .get(state)
                .map_or(CATEGORY_OPTIONS[0].1, |(_, value)| *value)
                .to_owned()
        };
        self.get_manga_list(&path, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (mut details, chapter) = self.get_details_and_chapter(&manga).await?;
        details.initialized = true;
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
            manga.map(manga_url),
            chapters
                .iter()
                .map(|chapter| Some(chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&chapter_url(chapter)).await?;
        Ok(doc
            .select(&parse_selector("div.reading-pages-content img.lazy")?)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "data-src")),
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
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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
    fn tag_slugs_replace_punctuation() {
        assert_eq!(to_slug("Drunk Female"), "drunk-female");
        assert_eq!(to_slug("  FATE grand order! "), "fate-grand-order");
        assert_eq!(to_slug("a_b"), "a-b");
    }

    #[test]
    fn dates_are_utc() {
        assert_eq!(parse_date("2021-06-05 09:06"), 1_622_883_960_000);
        assert_eq!(parse_date(""), 0);
    }

    #[test]
    fn filter_options_match_the_site() {
        assert_eq!(SORT_OPTIONS.first().unwrap().1, "");
        assert_eq!(CATEGORY_OPTIONS.first().unwrap().1, "popular");
        assert_eq!(CATEGORY_OPTIONS.get(2).unwrap().1, "language/english");
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
