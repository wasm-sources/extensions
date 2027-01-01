mod html;
#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::Url;
use url::form_urlencoded;

use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector};

pub type Clock = std::sync::Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "http://www.agcscanlation.it";
const SOURCE_ID: i64 = 726_858_430_404_746_545;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const ON_HIATUS: i32 = 6;

const TYPES: &[&str] = &["Stato", "Genere"];
const STATUSES: &[(&str, &str)] = &[
    ("In corso", "progettiincorso"),
    ("Finito", "progetticonclusi-progettioneshot"),
    ("Interrotto", "progettiinterrotti"),
];
const GENRES: &[&str] = &[
    "Avventura",
    "Azione",
    "Comico",
    "Commedia",
    "Drammatico",
    "Ecchi",
    "Fantascienza",
    "Fantasy",
    "Guerra",
    "Harem",
    "Horror",
    "Isekai",
    "Mecha",
    "Mistero",
    "Musica",
    "Psicologico",
    "Scolastico",
    "Sentimentale",
    "Slice of Life",
    "Sovrannaturale",
    "Sperimentale",
    "Storico",
    "Thriller",
];

pub struct AnimeGDRClub {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl AnimeGDRClub {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Anime GDR Club".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Anime GDR Club ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!(
            "{BASE_URL}/{}",
            manga.url.strip_prefix('/').unwrap_or(&manga.url)
        )
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_doc(&self, raw_url: String) -> Result<(Html, Url), SourceError> {
        let url = Url::parse(&raw_url)
            .map_err(|error| SourceError::Other(format!("invalid url {raw_url}: {error}")))?;
        let response = self
            .net
            .send(Request::get(url.to_string()))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_listing(
        &self,
        url: String,
        selector: &str,
        kind: ListingKind,
    ) -> Result<MangasPage, SourceError> {
        let (doc, _base) = self.get_doc(url.clone()).await?;
        mangas_parse(&doc, &url, selector, kind)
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum ListingKind {
    Popular,
    Latest,
    Search,
}

fn build_filters() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "La ricerca non accetta i filtri e viceversa".to_owned(),
        },
        Filter::Select {
            name: "Scegli quale usare".to_owned(),
            values: TYPES.iter().map(|value| (*value).to_owned()).collect(),
            default: 1,
        },
        Filter::Group {
            name: "Stato".to_owned(),
            filters: STATUSES
                .iter()
                .map(|(name, _)| Filter::CheckBox {
                    name: (*name).to_owned(),
                    default: true,
                })
                .collect(),
        },
        Filter::Select {
            name: "Genere".to_owned(),
            values: GENRES.iter().map(|value| (*value).to_owned()).collect(),
            default: 0,
        },
    ]
}

struct SearchState {
    type_index: usize,
    statuses: [bool; 3],
    genre_index: usize,
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            type_index: 1,
            statuses: [true, true, true],
            genre_index: 0,
        }
    }
}

fn search_state(changes: &[FilterChange]) -> SearchState {
    let mut state = SearchState::default();
    for change in changes {
        match change.position {
            1 => {
                if let Some(index) = change
                    .select_state
                    .and_then(|value| usize::try_from(value).ok())
                    .filter(|index| *index < TYPES.len())
                {
                    state.type_index = index;
                }
            }
            2 => {
                if let Some(inner) = change.group_change.as_deref()
                    && let Some(checked) = inner.check_box_state
                    && let Ok(position) = usize::try_from(inner.position)
                    && position < state.statuses.len()
                    && let Some(slot) = state.statuses.get_mut(position)
                {
                    *slot = checked;
                }
            }
            3 => {
                if let Some(index) = change
                    .select_state
                    .and_then(|value| usize::try_from(value).ok())
                    .filter(|index| *index < GENRES.len())
                {
                    state.genre_index = index;
                }
            }
            _ => {}
        }
    }
    state
}

fn search_url(state: &SearchState) -> String {
    if TYPES.get(state.type_index) == Some(&"Genere") {
        let genre = GENRES.get(state.genre_index).copied().unwrap_or_default();
        let query = form_urlencoded::Serializer::new(String::new())
            .append_pair("genere", genre)
            .finish();
        return format!("{BASE_URL}/listone.php?{query}");
    }
    let mut status = String::new();
    let mut checked = 0;
    for (index, (_, id)) in STATUSES.iter().enumerate() {
        if state.statuses.get(index).copied().unwrap_or(false) {
            if checked != 0 {
                status.push('-');
            }
            status.push_str(id);
            checked += 1;
        }
    }
    if status.is_empty() {
        format!("{BASE_URL}/listone.php")
    } else {
        format!("{BASE_URL}/serie.php#stati={status}")
    }
}

fn mangas_parse(
    doc: &Html,
    request_url: &str,
    selector: &str,
    kind: ListingKind,
) -> Result<MangasPage, SourceError> {
    let fragment = Url::parse(request_url)
        .ok()
        .and_then(|url| url.fragment().map(str::to_owned))
        .unwrap_or_else(|| "null".to_owned());
    let fragments: Vec<&str> = fragment.split('-').collect();
    let first = fragments.first().copied().unwrap_or("");
    let (elements, effective) = if first.is_empty() || first == "null" {
        (doc.select(&parse_selector(selector)?).collect(), kind)
    } else if first.starts_with("stati=") {
        let css = fragments
            .iter()
            .map(|fragment| format!(".{} > .manga", fragment.replace("stati=", "")))
            .collect::<Vec<_>>()
            .join(", ");
        (
            doc.select(&parse_selector(&css)?).collect(),
            ListingKind::Popular,
        )
    } else {
        let needle = fragments.join("-").to_lowercase();
        let matched: Vec<ElementRef> = doc
            .select(&parse_selector("div.manga")?)
            .filter(|element| jsoup_text(*element).to_lowercase().contains(&needle))
            .collect();
        (matched, ListingKind::Popular)
    };
    let mut mangas = Vec::new();
    for element in elements {
        let manga = if effective == ListingKind::Popular {
            popular_manga_from_element(element)?
        } else {
            latest_updates_from_element(element)?
        };
        mangas.push(manga);
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

fn required_selection<'a>(
    element: ElementRef<'a>,
    css: &str,
) -> Result<ElementRef<'a>, SourceError> {
    element
        .select(&parse_selector(css)?)
        .next()
        .ok_or_else(|| SourceError::Other(format!("missing element {css}")))
}

fn base_manga(url: String, title: String, thumbnail_url: String) -> SManga {
    SManga {
        url,
        title: Some(title),
        thumbnail_url: Some(thumbnail_url),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        ..SManga::default()
    }
}

fn popular_manga_from_element(element: ElementRef<'_>) -> Result<SManga, SourceError> {
    let image = required_selection(element, "img")?;
    let thumbnail_url = format!("{BASE_URL}/{}", image.attr("src").unwrap_or(""));
    let url = required_selection(element, "a.linkalmanga")?
        .attr("href")
        .unwrap_or("")
        .to_owned();
    let title = jsoup_text(required_selection(element, "div.nomeserie > span")?);
    Ok(base_manga(url, title, thumbnail_url))
}

fn latest_updates_from_element(element: ElementRef<'_>) -> Result<SManga, SourceError> {
    let href = element.attr("href").unwrap_or("");
    let parsed = Url::parse(href)
        .map_err(|error| SourceError::Other(format!("invalid href {href}: {error}")))?;
    let nome = parsed
        .query_pairs()
        .find(|(key, _)| key == "nome")
        .map_or_else(String::new, |(_, value)| value.into_owned());
    let url = format!("{BASE_URL}/progetto.php?nome={nome}")
        .strip_prefix(BASE_URL)
        .unwrap_or_default()
        .to_owned();
    let title = jsoup_text(required_selection(element, ".titolo")?);
    let image = required_selection(element, "img")?;
    let thumbnail_url = format!("{BASE_URL}/{}", image.attr("src").unwrap_or(""));
    Ok(base_manga(url, title, thumbnail_url))
}

fn parse_details(manga: &SManga, doc: &Html) -> Result<SManga, SourceError> {
    let info: Vec<ElementRef> = doc.select(&parse_selector(".tabellaalta")?).collect();
    let info_text = info
        .iter()
        .map(|element| jsoup_text(*element))
        .collect::<Vec<_>>()
        .join(" ");
    let status = if info_text.contains("In Corso") {
        ONGOING
    } else if info_text.contains("Concluso") {
        COMPLETED
    } else if info_text.contains("Interrotto") {
        ON_HIATUS
    } else {
        0
    };
    let genre_selector = parse_selector("span.generi > a")?;
    let genre = info
        .iter()
        .flat_map(|element| element.select(&genre_selector))
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    let description = doc
        .select(&parse_selector("span.trama")?)
        .next()
        .map(jsoup_text)
        .map(|text| {
            text.split_once("Trama: ")
                .map_or_else(|| text.clone(), |(_, rest)| rest.to_owned())
        });
    Ok(SManga {
        url: manga.url.clone(),
        title: manga.title.clone(),
        status,
        genre: Some(genre),
        description,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        ..SManga::default()
    })
}

fn chapter_number(name: &str) -> f32 {
    name.strip_prefix("Capitolo ")
        .map(str::trim)
        .and_then(|value| value.parse::<f32>().ok())
        .unwrap_or(0.0)
}

fn parse_chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters: Vec<SChapter> = doc
        .select(&parse_selector(".capitoli_cont > a")?)
        .map(|element| {
            let href = element
                .attr("href")
                .unwrap_or("")
                .replace("reader", "readerr");
            let url = href
                .strip_prefix(BASE_URL)
                .map_or_else(|| href.clone(), str::to_owned);
            let name = jsoup_text(element);
            let number = chapter_number(&name);
            SChapter {
                url,
                name,
                chapter_number: number,
                date_upload: 0,
                ..SChapter::default()
            }
        })
        .collect();
    chapters.reverse();
    Ok(chapters)
}

#[async_trait]
impl Source for AnimeGDRClub {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters())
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
        self.fetch_listing(
            format!("{BASE_URL}/serie.php"),
            "div.manga",
            ListingKind::Popular,
        )
        .await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_listing(
            format!("{BASE_URL}/"),
            ".containernews > a",
            ListingKind::Latest,
        )
        .await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let (url, selector) = if query.is_empty() {
            (search_url(&search_state(filters)), ".listonegen > a")
        } else {
            (format!("{BASE_URL}/serie.php#{query}"), "div.manga")
        };
        self.fetch_listing(url, selector, ListingKind::Search).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, _base) = self.get_doc(Self::manga_url(&manga)).await?;
        Ok(MangaUpdate {
            manga: parse_details(&manga, &doc)?,
            chapters: parse_chapters(&doc)?,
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
        let (doc, base) = self.get_doc(Self::chapter_url(chapter)).await?;
        let nomemanga = doc
            .select(&parse_selector("#nomemanga")?)
            .next()
            .and_then(|element| element.attr("class").map(str::to_owned));
        let numcap = doc
            .select(&parse_selector(".numcap")?)
            .next()
            .map(jsoup_text);
        let maxpag = doc
            .select(&parse_selector(".maxpag")?)
            .next()
            .map(jsoup_text)
            .and_then(|text| text.parse::<i32>().ok());
        if let (Some(nomemanga), Some(numcap), Some(maxpag)) = (nomemanga, numcap, maxpag)
            && maxpag > 0
        {
            return Ok((1..=maxpag)
                .map(|page| Page {
                    index: page - 1,
                    url: String::new(),
                    image_url: Some(format!("{BASE_URL}/{nomemanga}/cap.{numcap}/{page}.jpg")),
                    music_key: None,
                })
                .collect());
        }
        Ok(doc
            .select(&parse_selector("img.corrente")?)
            .enumerate()
            .map(|(index, element)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, element, "src")),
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
    fn genre_url_uses_the_selected_genre() {
        let state = SearchState {
            type_index: 1,
            statuses: [true, true, true],
            genre_index: 0,
        };
        assert_eq!(
            search_url(&state),
            "http://www.agcscanlation.it/listone.php?genere=Avventura"
        );
    }

    #[test]
    fn status_url_joins_only_checked_statuses() {
        let state = SearchState {
            type_index: 0,
            statuses: [true, false, true],
            genre_index: 0,
        };
        assert_eq!(
            search_url(&state),
            "http://www.agcscanlation.it/serie.php#stati=progettiincorso-progettiinterrotti"
        );
    }

    #[test]
    fn chapter_numbers_come_from_the_name_suffix() {
        assert_eq!(chapter_number("Capitolo 22"), 22.0);
        assert_eq!(chapter_number("Capitolo 22.5"), 22.5);
        assert_eq!(chapter_number("Extra"), 0.0);
    }
}
