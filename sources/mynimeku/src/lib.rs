mod date;
mod html;
mod markdown;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, Preference, SChapter, SManga,
    Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_date;
use crate::html::{abs_url, canonical_path, strip_domain};
use crate::markdown::MarkdownDescription;

#[cfg(target_arch = "wasm32")]
mod wasm;

pub const BASE_URL: &str = "https://www.mynimeku.com";
const SOURCE_ID: i64 = 6_284_366_006_264_742_121;
const SOURCE_NAME: &str = "MyNimeku";
const COMIC_TYPES: &str = "DOUJINSHI,MANGA,MANHUA,MANHWA,ONE-SHOT";
const FETCH_HINT: &str = "Tap 'Reset' to load filters";

const STATUSES: &[(&str, &str)] = &[
    ("All", ""),
    ("On-Going", "on-going"),
    ("Completed", "completed"),
];
const ORDERS: &[(&str, &str)] = &[
    ("Popular", "popular"),
    ("A-Z", "az"),
    ("Z-A", "za"),
    ("Modified", "modified"),
    ("Date", "date"),
];
const TYPES: &[(&str, &str)] = &[
    ("Manga", "MANGA"),
    ("Manhua", "MANHUA"),
    ("Manhwa", "MANHWA"),
    ("Doujinshi", "DOUJINSHI"),
    ("One-Shot", "ONE-SHOT"),
];
const ALT_TITLE_LABELS: &[&str] = &["Japanese", "English", "Synonyms"];

struct Selectors {
    items: Selector,
    title_links: Selector,
    covers: Selector,
    next_links: Selector,
    details_title: Selector,
    details_cover: Selector,
    taxonomy_terms: Selector,
    entry: Selector,
    table_rows: Selector,
    table_headers: Selector,
    table_cells: Selector,
    chapter_rows: Selector,
    chapter_links: Selector,
    chapter_titles: Selector,
    chapter_dates: Selector,
    reader_images: Selector,
}

impl Selectors {
    fn parse(css: &str) -> Result<Selector, SourceError> {
        Selector::parse(css)
            .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
    }

    fn new() -> Result<Self, SourceError> {
        Ok(Self {
            items: Self::parse(
                "article.mynimeku-update-feed__item, article.mynimeku-mix-feed__item",
            )?,
            title_links: Self::parse(r#"a[class$="__series-title"]"#)?,
            covers: Self::parse(r#"a[class$="__cover"] img"#)?,
            next_links: Self::parse("a.is-arrow")?,
            details_title: Self::parse("h1.komik-series-hero__title")?,
            details_cover: Self::parse(".komik-series-hero__cover img")?,
            taxonomy_terms: Self::parse(".komik-series-taxonomy__terms a")?,
            entry: Self::parse(".komik-series-entry")?,
            table_rows: Self::parse("table.komik-series-table tr")?,
            table_headers: Self::parse("th")?,
            table_cells: Self::parse("td")?,
            chapter_rows: Self::parse("div.komik-series-chapter-row")?,
            chapter_links: Self::parse("a.komik-series-chapter-item")?,
            chapter_titles: Self::parse(".komik-series-chapter-item__title")?,
            chapter_dates: Self::parse(".komik-series-chapter-item__date")?,
            reader_images: Self::parse("div.komik-reader-content[data-reader-content] img[src]")?,
        })
    }
}

pub struct MyNimeku {
    info: SourceInfo,
    net: Net,
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn image_url(base: &Url, img: ElementRef<'_>) -> String {
    let lazy = abs_url(base, img, "data-lazy-src");
    if lazy.is_empty() {
        abs_url(base, img, "src")
    } else {
        lazy
    }
}

fn select_state(filters: &[FilterChange], position: i32) -> Option<i32> {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
}

fn checkbox_group(filters: &[FilterChange], position: i32, len: usize) -> Vec<bool> {
    let mut states = vec![false; len];
    for change in filters.iter().filter(|change| change.position == position) {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        let Some(checked) = inner.check_box_state else {
            continue;
        };
        if let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = states.get_mut(index)
        {
            *slot = checked;
        }
    }
    states
}

fn uri_part(options: &'static [(&'static str, &'static str)], state: i32) -> &'static str {
    options
        .get(usize::try_from(state).unwrap_or(0))
        .map_or("", |(_, value)| *value)
}

fn push_page_segments(url: &mut String, page: i32) {
    if page > 1 {
        url.push_str("/page/");
        url.push_str(&page.to_string());
    }
    url.push('/');
}

fn full_list_url(page: i32, segments: &[String]) -> String {
    let mut url = format!(
        "{BASE_URL}/full-list/mix/{}",
        canonical_path(&segments.join("~"))
    );
    push_page_segments(&mut url, page);
    url
}

fn latest_url(page: i32) -> String {
    let mut url = format!("{BASE_URL}/latest-komik");
    push_page_segments(&mut url, page);
    url
}

impl MyNimeku {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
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

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    fn to_mangas_page(
        doc: &Html,
        base: &Url,
        selectors: &Selectors,
    ) -> Result<MangasPage, SourceError> {
        let mut mangas = Vec::new();
        for item in doc.select(&selectors.items) {
            let link = item.select(&selectors.title_links).next().ok_or_else(|| {
                SourceError::Other("Missing series title link in list item".to_owned())
            })?;
            mangas.push(SManga {
                url: strip_domain(&abs_url(base, link, "href")),
                title: Some(jsoup_text(link)),
                thumbnail_url: item
                    .select(&selectors.covers)
                    .next()
                    .map(|img| image_url(base, img)),
                ..SManga::default()
            });
        }
        let has_next_page = doc
            .select(&selectors.next_links)
            .any(|link| own_text(link).to_lowercase().contains("next"));
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn full_list(&self, page: i32, segments: &[String]) -> Result<MangasPage, SourceError> {
        let selectors = Selectors::new()?;
        let (doc, base) = self.get_doc(full_list_url(page, segments)).await?;
        Self::to_mangas_page(&doc, &base, &selectors)
    }

    fn parse_details(doc: &Html, manga: &mut SManga, base: &Url) -> Result<(), SourceError> {
        let selectors = Selectors::new()?;
        let title = doc
            .select(&selectors.details_title)
            .next()
            .ok_or_else(|| SourceError::Other("Missing manga title".to_owned()))?;
        manga.title = Some(jsoup_text(title));
        manga.thumbnail_url = doc
            .select(&selectors.details_cover)
            .next()
            .map(|img| image_url(base, img));
        manga.author = table_value(doc, &selectors, "Author");
        let mut genres: Vec<String> = doc
            .select(&selectors.taxonomy_terms)
            .map(jsoup_text)
            .collect();
        if let Some(comic_type) = table_value(doc, &selectors, "Type") {
            genres.push(comic_type);
        }
        manga.original_language = table_value(doc, &selectors, "Type")
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned);
        manga.genre = join_genres(&genres);
        manga.genres = genres;
        manga.status = match table_value(doc, &selectors, "Status") {
            Some(status) if status.eq_ignore_ascii_case("on-going") => 1,
            Some(status) if status.eq_ignore_ascii_case("completed") => 2,
            _ => 0,
        };
        let title_text = manga.title.clone().unwrap_or_default();
        let alt_titles = alternative_titles(doc, &selectors, &title_text);
        let mut description = MarkdownDescription::new();
        description.description(doc.select(&selectors.entry).next(), base);
        description.alt_titles(&alt_titles);
        manga.alt_titles = alt_titles;
        manga.description = description.build();
        Ok(())
    }

    fn parse_chapters(
        doc: &Html,
        base: &Url,
        selectors: &Selectors,
    ) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = Vec::new();
        for row in doc.select(&selectors.chapter_rows) {
            let link = row
                .select(&selectors.chapter_links)
                .next()
                .ok_or_else(|| SourceError::Other("Missing chapter link".to_owned()))?;
            let title = link
                .select(&selectors.chapter_titles)
                .next()
                .ok_or_else(|| SourceError::Other("Missing chapter title".to_owned()))?;
            let date = link.select(&selectors.chapter_dates).next().map(jsoup_text);
            chapters.push(SChapter {
                url: strip_domain(&abs_url(base, link, "href")),
                name: strip_suffix(&jsoup_text(title), " Bahasa Indonesia"),
                number: Some(ext_common::metadata::chapter_number_string(
                    row.attr("data-chapter-number")
                        .unwrap_or_default()
                        .trim()
                        .parse::<f64>()
                        .unwrap_or(f64::NAN),
                )),
                chapter_number: row
                    .attr("data-chapter-number")
                    .and_then(|value| value.trim().parse::<f32>().ok())
                    .unwrap_or(-1.0),
                scanlator: None,
                date_upload: parse_date(date.as_deref()),
                memo: Map::new(),
                ..Default::default()
            });
        }
        Ok(chapters)
    }
}

fn join_genres(genres: &[String]) -> Option<String> {
    if genres.is_empty() {
        None
    } else {
        Some(genres.join(", "))
    }
}

fn strip_suffix(text: &str, suffix: &str) -> String {
    text.strip_suffix(suffix)
        .map_or_else(|| text.to_owned(), str::to_owned)
}

fn table_value(doc: &Html, selectors: &Selectors, label: &str) -> Option<String> {
    for row in doc.select(&selectors.table_rows) {
        let header = row.select(&selectors.table_headers).next().map(jsoup_text);
        if header.as_deref() != Some(label) {
            continue;
        }
        return row
            .select(&selectors.table_cells)
            .next()
            .map(jsoup_text)
            .filter(|text| !text.is_empty());
    }
    None
}

fn alternative_titles(doc: &Html, selectors: &Selectors, title: &str) -> Vec<String> {
    let mut titles: Vec<String> = Vec::new();
    for label in ALT_TITLE_LABELS {
        let Some(value) = table_value(doc, selectors, label) else {
            continue;
        };
        if titles.contains(&value) {
            continue;
        }
        titles.push(value);
    }
    titles.into_iter().filter(|value| value != title).collect()
}

#[async_trait]
impl Source for MyNimeku {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Order by".to_owned(),
                values: ORDERS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Group {
                name: "Type".to_owned(),
                filters: TYPES
                    .iter()
                    .map(|(label, _)| Filter::CheckBox {
                        name: (*label).to_owned(),
                        default: false,
                    })
                    .collect(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FETCH_HINT.to_owned(),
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
        self.full_list(page, &["o:popular".to_owned(), format!("t:{COMIC_TYPES}")])
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let selectors = Selectors::new()?;
        let (doc, base) = self.get_doc(latest_url(page)).await?;
        Self::to_mangas_page(&doc, &base, &selectors)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let status_state = select_state(filters, 0).unwrap_or(0);
        let order_state = select_state(filters, 1).unwrap_or(0);
        let types = checkbox_group(filters, 2, TYPES.len());
        let selected_types: Vec<&str> = TYPES
            .iter()
            .zip(types)
            .filter(|(_, checked)| *checked)
            .map(|((_, id), _)| *id)
            .collect();
        let comic_types = if selected_types.is_empty() {
            COMIC_TYPES.to_owned()
        } else {
            selected_types.join(",")
        };

        let mut segments = Vec::new();
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            segments.push(format!("j:{trimmed}"));
        }
        let status = uri_part(STATUSES, status_state);
        if !status.is_empty() {
            segments.push(format!("s:{status}"));
        }
        segments.push(format!("o:{}", uri_part(ORDERS, order_state)));
        segments.push(format!("t:{comic_types}"));
        self.full_list(page, &segments).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self
            .get_doc(format!("{BASE_URL}{}", canonical_path(&manga.url)))
            .await?;
        let mut updated = manga;
        Self::parse_details(&doc, &mut updated, &base)?;
        updated.initialized = true;
        let selectors = Selectors::new()?;
        let chapters = Self::parse_chapters(&doc, &base, &selectors)?;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let selectors = Selectors::new()?;
        let (doc, base) = self
            .get_doc(format!("{BASE_URL}{}", canonical_path(&chapter.url)))
            .await?;
        Ok(doc
            .select(&selectors.reader_images)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, img, "src")),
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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
