#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod nextjs;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{LatestDto, ReaderDto, SeriesPageDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://swordmangas.com";

const SORTS: &[(&str, &str); 4] = &[
    ("Most popular", "popular"),
    ("Newest", "newest"),
    ("Oldest", "oldest"),
    ("A-Z", "az"),
];

const GENRES: &[&str] = &[
    "academia",
    "accion",
    "acción",
    "apasionado",
    "apocaliptico",
    "artes marciales",
    "aventura",
    "batalla",
    "comedia",
    "comida",
    "deporte",
    "deportes",
    "drama",
    "drama historico",
    "exorcismo",
    "fantasia",
    "Fantasia",
    "Fantasía",
    "guerra",
    "medicina",
    "murim",
    "musica",
    "ocultismo",
    "oficina",
    "reencarnacion",
    "rival",
    "romance",
    "school life",
    "sistema",
    "superheroe",
    "venganza",
    "vida escolar",
];

pub struct SwordMangas {
    info: SourceInfo,
    english: bool,
    lang_path: &'static str,
    net: Net,
}

impl SwordMangas {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let (id, lang_path) = if lang == "en" {
            (6_517_303_589_557_585_080, "en")
        } else {
            (1_932_567_923_574_648_765, "esp")
        };
        Self {
            info: SourceInfo {
                id,
                name: "SwordMangas".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("SwordMangas ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            english: lang == "en",
            lang_path,
            net,
        }
    }

    fn library_url(&self, sort: &str, genre: Option<&str>) -> Result<Url, SourceError> {
        let mut pairs = vec![("sort", sort.to_owned())];
        if let Some(genre) = genre {
            pairs.push(("genre", genre.to_owned()));
        }
        let query = pairs
            .iter()
            .map(|(key, value)| format!("{key}={}", encode_query_value(value)))
            .collect::<Vec<_>>()
            .join("&");
        Url::parse(&format!("{BASE_URL}/{}/library?{query}", self.lang_path))
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    fn with_page(url: &Url, page: i32) -> Url {
        let mut out = url.clone();
        let query = format!("{}&page={page}", url.query().unwrap_or_default());
        out.set_query(Some(&query));
        out
    }

    fn esp_fallback(url: &Url) -> Option<Url> {
        let segments: Vec<String> = url.path_segments()?.map(str::to_owned).collect::<Vec<_>>();
        let mut out = url.clone();
        let mut updated = segments;
        "esp".clone_into(updated.first_mut()?);
        out.set_path(&format!("/{}", updated.join("/")));
        Some(out)
    }

    async fn library_response(&self, url: &Url) -> Result<ext_common::Response, SourceError> {
        match self.net.send(Request::get(url.as_str())).await?.success() {
            Ok(response) => Ok(response),
            Err(SourceError::Http { code: 451 }) if self.english => {
                let fallback = Self::esp_fallback(url).ok_or(SourceError::Http { code: 451 })?;
                self.net
                    .send(Request::get(fallback.as_str()))
                    .await?
                    .success()
            }
            Err(error) => Err(error),
        }
    }

    async fn library_page(&self, library: &Url, page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::with_page(library, page);
        let response = self.library_response(&url).await?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        parse_library(&response.text(), &base, page)
    }

    fn series_url(&self, slug: &str) -> String {
        format!("{BASE_URL}/{}/series/{slug}", self.lang_path)
    }

    async fn series_page(&self, slug: &str) -> Result<SeriesPageDto, SourceError> {
        let body = self
            .net
            .send(Request::get(self.series_url(slug)))
            .await?
            .success()?
            .text();
        nextjs::extract(&body, &is_series_page)?
            .ok_or_else(|| SourceError::Other("No series data in the page".to_owned()))
    }
}

fn is_series_page(map: &Map<String, Value>) -> bool {
    map.contains_key("serie") && map.contains_key("sortedChapters")
}

fn is_latest(map: &Map<String, Value>) -> bool {
    map.contains_key("items") && map.contains_key("currentPage") && map.contains_key("totalPages")
}

fn is_reader(map: &Map<String, Value>) -> bool {
    map.contains_key("initialChapterData")
}

fn encode_query_value(value: &str) -> String {
    let encoded = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("v", value)
        .finish();
    encoded.get(2..).unwrap_or_default().replace('+', "%20")
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn parse_library(body: &str, base: &Url, page: i32) -> Result<MangasPage, SourceError> {
    let doc = Html::parse_document(body);
    let cards = parse_selector("a[href*='/series/']")?;
    let with_image = parse_selector("img[alt]")?;
    let image = parse_selector("img")?;
    let next = parse_selector(&format!("a[href*='page={}']", page + 1))?;
    let mut mangas = Vec::new();
    for card in doc.select(&cards) {
        if card.select(&with_image).next().is_none() {
            continue;
        }
        let img = card
            .select(&image)
            .next()
            .ok_or_else(|| SourceError::Other("Series card without an image".to_owned()))?;
        let href = card.attr("href").unwrap_or_default();
        let absolute = base
            .join(href)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let url = absolute
            .path_segments()
            .and_then(|mut segments| segments.next_back())
            .unwrap_or_default()
            .to_owned();
        let title = img.attr("alt").unwrap_or_default().to_owned();
        let thumbnail_url = base
            .join(img.attr("src").unwrap_or_default())
            .ok()
            .and_then(|src| {
                src.query_pairs()
                    .find(|(key, _)| key == "url")
                    .map(|(_, value)| value.into_owned())
            });
        mangas.push(SManga {
            url,
            title: Some(title),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            thumbnail_url,
            update_strategy: ext_common::api::UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next).next().is_some(),
    })
}

#[async_trait]
impl Source for SwordMangas {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sort".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Genre".to_owned(),
                values: std::iter::once("All".to_owned())
                    .chain(GENRES.iter().map(|genre| (*genre).to_owned()))
                    .collect(),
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
        let library = self.library_url(SORTS[0].1, None)?;
        self.library_page(&library, page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/{}?page={page}", self.lang_path);
        let body = self.net.send(Request::get(url)).await?.success()?.text();
        let latest = nextjs::extract::<LatestDto>(&body, &is_latest)?
            .ok_or_else(|| SourceError::Other("No latest updates in the page".to_owned()))?;
        let mangas = latest
            .items
            .iter()
            .map(|item| item.to_smanga(self.english))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: latest.current_page < latest.total_pages,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort_state = select_state(filters, 0);
        let genre_state = select_state(filters, 1);
        let sort = SORTS
            .get(sort_state)
            .map_or(SORTS[0].1, |(_, value)| *value);
        let genre = genre_state
            .checked_sub(1)
            .and_then(|index| GENRES.get(index))
            .copied();
        let library = self.library_url(sort, genre)?;
        let needle = query.trim();
        if needle.is_empty() {
            return self.library_page(&library, page).await;
        }
        let mut mangas = Vec::new();
        let mut library_page = 1;
        loop {
            let result = self.library_page(&library, library_page).await?;
            library_page += 1;
            mangas.extend(result.mangas);
            if !result.has_next_page {
                break;
            }
        }
        let needle = needle.to_lowercase();
        mangas.retain(|manga| {
            manga
                .title
                .as_deref()
                .unwrap_or_default()
                .to_lowercase()
                .contains(&needle)
        });
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let series = self.series_page(&manga.url).await?;
        let chapters = series
            .sorted_chapters
            .iter()
            .map(|chapter| chapter.to_schapter(&series.serie.slug))
            .collect();
        let mut details = series.serie.to_smanga(self.english);
        details.initialized = true;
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
        let manga_url = manga.map(|manga| self.series_url(&manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                Some(format!(
                    "{BASE_URL}/{}/read/{}",
                    self.lang_path, chapter.url
                ))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{BASE_URL}/{}/read/{}", self.lang_path, chapter.url);
        let body = self.net.send(Request::get(url)).await?.success()?.text();
        let Some(reader) = nextjs::extract::<ReaderDto>(&body, &is_reader)? else {
            return Ok(Vec::new());
        };
        let language = if self.english { "ENG" } else { "ESP" };
        let urls = reader
            .initial_chapter_data
            .get(language)
            .cloned()
            .unwrap_or_default();
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => return Err(SourceError::Unsupported),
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

fn select_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_urls_follow_the_original_parameter_order() {
        let source = SwordMangas::new("es", Net::Tape(std::path::PathBuf::new()), Arc::new(|| 0));
        assert_eq!(
            source.library_url("popular", None).unwrap().as_str(),
            "https://swordmangas.com/esp/library?sort=popular"
        );
        assert_eq!(
            source
                .library_url("az", Some("artes marciales"))
                .unwrap()
                .as_str(),
            "https://swordmangas.com/esp/library?sort=az&genre=artes%20marciales"
        );
        assert_eq!(
            SwordMangas::with_page(&source.library_url("newest", None).unwrap(), 3).as_str(),
            "https://swordmangas.com/esp/library?sort=newest&page=3"
        );
    }

    #[test]
    fn english_pages_fall_back_to_the_spanish_catalogue() {
        let url = Url::parse("https://swordmangas.com/en/library?sort=az&page=2").unwrap();
        assert_eq!(
            SwordMangas::esp_fallback(&url).unwrap().as_str(),
            "https://swordmangas.com/esp/library?sort=az&page=2"
        );
    }

    #[test]
    fn series_and_chapter_urls_use_the_language_path() {
        let source = SwordMangas::new("en", Net::Tape(std::path::PathBuf::new()), Arc::new(|| 0));
        assert_eq!(
            source.series_url("academia-arruinada"),
            "https://swordmangas.com/en/series/academia-arruinada"
        );
    }
}
