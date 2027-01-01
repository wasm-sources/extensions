#[cfg(target_arch = "wasm32")]
mod wasm;

use std::cmp::Ordering;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use unicode_general_category::{GeneralCategory, get_general_category};
use unicode_normalization::UnicodeNormalization;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://bdplus.cc";
const SOURCE_ID: i64 = 316_968_276_877_762_203;
const PAGE_SIZE: usize = 24;

const SORT_NAMES: &[&str] = &["Popularité", "Note", "Titre", "Année", "Nombre de tomes"];
const GENRES: &[(&str, Option<&str>)] = &[
    ("Tous", None),
    ("Science-Fiction", Some("Science-Fiction")),
    ("Fantasy", Some("Fantasy")),
    ("Aventure", Some("Aventure")),
    ("Humour", Some("Humour")),
    ("Historique", Some("Historique")),
    ("Thriller / Policier", Some("Thriller")),
    ("Horreur / Mystique", Some("Horreur")),
    ("Western", Some("Western")),
    ("Sport", Some("Sport")),
    ("Tranche de vie", Some("Tranche de vie")),
    ("Autre", Some("Autre")),
];

#[derive(Deserialize)]
struct Corpus {
    docs: Vec<CorpusEntry>,
}

#[derive(Clone, Deserialize)]
struct CorpusEntry {
    id: String,
    title: String,
    #[serde(default)]
    alias: Vec<String>,
    #[serde(default)]
    authors: Vec<String>,
    #[serde(default)]
    genres: Vec<String>,
    year: Option<i32>,
    rating: Option<f32>,
    #[serde(rename = "nb_tomes")]
    nb_tomes: Option<i32>,
    popularity: Option<f32>,
    cover: Option<String>,
}

#[derive(Deserialize)]
struct HomeConfig {
    upd: String,
}

#[derive(Deserialize)]
struct Updates {
    g: Vec<UpdateEntry>,
}

#[derive(Deserialize)]
struct UpdateEntry {
    s: String,
    t: String,
    c: Option<String>,
}

#[derive(Deserialize)]
struct Pages {
    pages: Vec<PageEntry>,
}

#[derive(Deserialize)]
struct PageEntry {
    url: String,
}

impl CorpusEntry {
    fn search_terms(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.title.as_str())
            .chain(self.alias.iter().map(String::as_str))
            .chain(self.authors.iter().map(String::as_str))
    }

    fn to_manga(&self) -> SManga {
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self
                .cover
                .as_ref()
                .map(|cover| format!("{BASE_URL}{cover}")),
            ..SManga::default()
        }
    }
}

impl UpdateEntry {
    fn to_manga(&self) -> SManga {
        SManga {
            url: self.s.clone(),
            title: Some(self.t.clone()),
            thumbnail_url: self.c.as_ref().map(|cover| format!("{BASE_URL}{cover}")),
            ..SManga::default()
        }
    }
}

pub struct BDplus {
    info: SourceInfo,
    net: Net,
}

impl BDplus {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "BDplus".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("BDplus ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn series_url(slug: &str) -> String {
        format!("{BASE_URL}/serie_static/{slug}.html")
    }

    async fn fetch_json<T: for<'de> Deserialize<'de>>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn fetch_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid response url: {error}")))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    fn sort_selection(filters: &[FilterChange]) -> SortSelection {
        filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.sort_state)
            .unwrap_or(SortSelection {
                index: 0,
                ascending: false,
            })
    }

    fn selected_genre(filters: &[FilterChange]) -> Option<&'static str> {
        filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .and_then(|state| GENRES.get(state).copied())
            .and_then(|(_, genre)| genre)
    }

    fn paged<T>(entries: &[T], page: i32, transform: impl Fn(&T) -> SManga) -> MangasPage {
        let page = usize::try_from(page).unwrap_or(1).max(1);
        let offset = (page - 1) * PAGE_SIZE;
        let total = entries.len();
        let mangas = entries
            .iter()
            .skip(offset)
            .take(PAGE_SIZE)
            .map(transform)
            .collect();
        MangasPage {
            mangas,
            has_next_page: total > page * PAGE_SIZE,
        }
    }

    async fn search_corpus(&self) -> Result<Vec<CorpusEntry>, SourceError> {
        let corpus: Corpus = self
            .fetch_json(&format!("{BASE_URL}/data/search_corpus.json"))
            .await?;
        Ok(corpus.docs)
    }
}

fn fold_diacritics(text: &str) -> String {
    let lowered = text.to_lowercase();
    let mut out = String::with_capacity(lowered.len());
    for ch in lowered.chars() {
        match ch {
            'œ' => out.push_str("oe"),
            'æ' => out.push_str("ae"),
            'ß' => out.push_str("ss"),
            _ => out.push(ch),
        }
    }
    out
}

fn normalize(text: &str) -> String {
    fold_diacritics(text)
        .nfd()
        .filter(|ch| get_general_category(*ch) != GeneralCategory::NonspacingMark)
        .collect()
}

fn collate_key(text: &str) -> String {
    normalize(text)
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .collect()
}

fn compare(index: usize, left: &CorpusEntry, right: &CorpusEntry) -> Ordering {
    match index {
        1 => left
            .rating
            .unwrap_or(0.0)
            .total_cmp(&right.rating.unwrap_or(0.0)),
        2 => collate_key(&left.title).cmp(&collate_key(&right.title)),
        3 => left.year.unwrap_or(0).cmp(&right.year.unwrap_or(0)),
        4 => left.nb_tomes.unwrap_or(0).cmp(&right.nb_tomes.unwrap_or(0)),
        _ => left
            .popularity
            .unwrap_or(0.0)
            .total_cmp(&right.popularity.unwrap_or(0.0)),
    }
}

fn parse_details(doc: &Html, base: &Url, slug: &str) -> Result<SManga, SourceError> {
    let title = doc
        .select(&selector("h1#fhT")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing series title".to_owned()))?;
    let authors = doc
        .select(&selector(".fh-au b")?)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    let genres = doc
        .select(&selector(".fh-meta a.pill.pg")?)
        .map(own_text)
        .collect::<Vec<_>>()
        .join(", ");
    Ok(SManga {
        url: slug.to_owned(),
        title: Some(jsoup_text(title)),
        author: (!authors.is_empty()).then_some(authors),
        genre: (!genres.is_empty()).then_some(genres),
        description: doc.select(&selector("p.fh-lead")?).next().map(jsoup_text),
        thumbnail_url: doc
            .select(&selector(".fh-cov img")?)
            .next()
            .map(|image| abs_url(base, image, "src")),
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let rows = selector("#tl a.tr")?;
    let number = selector(".tn")?;
    let title = selector(".tt")?;
    let mut chapters: Vec<SChapter> = doc
        .select(&rows)
        .map(|row| {
            let name = [row.select(&number).next(), row.select(&title).next()]
                .into_iter()
                .flatten()
                .map(jsoup_text)
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join(" : ");
            SChapter {
                url: row.attr("data-k").unwrap_or_default().to_owned(),
                name,
                ..SChapter::default()
            }
        })
        .collect();
    chapters.reverse();
    Ok(chapters)
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            scraper::Node::Text(text) => Some(text.text.as_ref()),
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Element(_)
            | scraper::Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    match element.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

#[async_trait]
impl Source for BDplus {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Sort {
                name: "Trier par".to_owned(),
                values: SORT_NAMES.iter().map(|name| (*name).to_owned()).collect(),
                default: Some(SortSelection {
                    index: 0,
                    ascending: false,
                }),
            },
            Filter::Select {
                name: "Genre".to_owned(),
                values: GENRES.iter().map(|(name, _)| (*name).to_owned()).collect(),
                default: 0,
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
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let corpus = self.search_corpus().await?;
        let mut entries: Vec<&CorpusEntry> = corpus.iter().collect();
        entries.sort_by(|left, right| compare(0, right, left));
        Ok(Self::paged(&entries, page, |entry| entry.to_manga()))
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let config_text = {
            let (doc, _) = self.fetch_document(&format!("{BASE_URL}/")).await?;
            let config_selector = selector("script#homeCfg")?;
            doc.select(&config_selector)
                .next()
                .map(|script| script.text().collect::<String>())
                .ok_or_else(|| SourceError::Other("missing home config".to_owned()))?
        };
        let config: HomeConfig = serde_json::from_str(&config_text)
            .map_err(|error| SourceError::Other(format!("home config json: {error}")))?;
        let updates: Updates = self
            .fetch_json(&format!("{BASE_URL}{}", config.upd))
            .await?;
        Ok(Self::paged(&updates.g, page, UpdateEntry::to_manga))
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let search_term = normalize(query.trim());
        let genre = Self::selected_genre(filters);
        let selection = Self::sort_selection(filters);
        let index = usize::try_from(selection.index).unwrap_or(0);
        let corpus = self.search_corpus().await?;
        let mut entries: Vec<&CorpusEntry> = corpus
            .iter()
            .filter(|entry| genre.is_none_or(|genre| entry.genres.iter().any(|it| it == genre)))
            .filter(|entry| {
                search_term.is_empty()
                    || entry
                        .search_terms()
                        .any(|term| normalize(term).contains(&search_term))
            })
            .collect();
        if selection.ascending {
            entries.sort_by(|left, right| compare(index, left, right));
        } else {
            entries.sort_by(|left, right| compare(index, right, left));
        }
        Ok(Self::paged(&entries, page, |entry| entry.to_manga()))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.fetch_document(&Self::series_url(&manga.url)).await?;
        let mut details = parse_details(&doc, &base, &manga.url)?;
        details.initialized = true;
        let chapters = parse_chapters(&doc)?;
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| Self::series_url(&manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/lecture.html?path={}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let tome_url = format!("{BASE_URL}/_converted/{}", chapter.url);
        let pages: Pages = self.fetch_json(&format!("{tome_url}/pages.json")).await?;
        Ok(pages
            .pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(if page.url.starts_with('/') {
                    format!("{BASE_URL}{}", page.url)
                } else {
                    format!("{tome_url}/{}", page.url)
                }),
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

    fn entry(id: &str, title: &str) -> CorpusEntry {
        serde_json::from_str(&format!(
            r#"{{"id":"{id}","title":"{title}","genres":["Humour"]}}"#
        ))
        .unwrap()
    }

    #[test]
    fn normalizes_queries_like_java_nfd() {
        assert_eq!(normalize("  Écarlate "), "  ecarlate ");
        assert_eq!(normalize("Love"), "love");
        assert_eq!(normalize("l'œuf"), "l'oeuf");
    }

    #[test]
    fn collates_punctuation_as_a_secondary_difference() {
        assert_eq!(collate_key("Z comme Zombies"), "zcommezombies");
        assert!(collate_key("Z comme Zombies") > collate_key("Zaya"));
        assert_eq!(collate_key("Zouk"), "zouk");
    }

    #[test]
    fn pages_entries_with_a_24_item_window() {
        let entries: Vec<CorpusEntry> = (0..30).map(|i| entry(&i.to_string(), "t")).collect();
        let first = BDplus::paged(&entries, 1, CorpusEntry::to_manga);
        assert_eq!(first.mangas.len(), 24);
        assert!(first.has_next_page);
        let second = BDplus::paged(&entries, 2, CorpusEntry::to_manga);
        assert_eq!(second.mangas.len(), 6);
        assert!(!second.has_next_page);
    }

    #[test]
    fn reads_sort_states_from_filter_changes() {
        let filters = vec![FilterChange {
            position: 0,
            sort_state: Some(SortSelection {
                index: 3,
                ascending: true,
            }),
            ..FilterChange::default()
        }];
        let selection = BDplus::sort_selection(&filters);
        assert_eq!(selection.index, 3);
        assert!(selection.ascending);
        assert_eq!(BDplus::sort_selection(&[]).index, 0);
        assert_eq!(BDplus::selected_genre(&[]), None);
    }

    #[test]
    fn orders_entries_by_the_selected_sort() {
        let older = entry("a", "B");
        let newer = entry("b", "A");
        assert_eq!(compare(2, &newer, &older), Ordering::Less);
        assert_eq!(compare(0, &newer, &older), Ordering::Equal);
    }
}
