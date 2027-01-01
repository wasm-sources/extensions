mod dto;
mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ComicSeriesLd, SearchResultDto};
use crate::html::{abs_url, attr_blank_to_none, css_url, doc_base_url, jsoup_text, selector};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://fliptru.com.br";
const SOURCE_ID: i64 = 4_098_680_004_758_739_934;

const GENRE_LABELS: &[&str] = &[
    "Todos os gêneros",
    "Ação",
    "Adulto",
    "Aventura",
    "Comédia",
    "Drama",
    "Educação",
    "Esportes",
    "Fantasia",
    "Ficção Científica",
    "LGBTQIA+",
    "Mistério",
    "Não-ficção",
    "Policial",
    "Romance",
    "Slice of Life",
    "Suspense",
    "Terror",
    "Tirinhas",
];

const GENRE_SLUGS: &[&str] = &[
    "",
    "acao",
    "adulto",
    "aventura",
    "comedia",
    "drama",
    "educacao",
    "esportes",
    "fantasia",
    "ficcao-cientifica",
    "lgbtqia",
    "misterio",
    "nao-ficcao",
    "policial",
    "romance",
    "slice-life",
    "suspense",
    "terror",
    "tirinhas",
];

pub struct Fliptru {
    info: SourceInfo,
    net: Net,
}

fn parse_cards(doc: &Html) -> Result<Vec<SManga>, SourceError> {
    let cards = selector("a.comic-card[href^='/comic/']")?;
    let headings = selector("h3")?;
    let mut mangas = Vec::new();
    let mut seen = HashSet::new();
    for card in doc.select(&cards) {
        let Some(href) = card.attr("href") else {
            continue;
        };
        let url = href.split('?').next().unwrap_or(href).to_owned();
        let title = attr_blank_to_none(card, "data-title").unwrap_or_else(|| {
            card.select(&headings)
                .next()
                .map_or_else(String::new, jsoup_text)
        });
        if title.trim().is_empty() {
            continue;
        }
        if !seen.insert(url.clone()) {
            continue;
        }
        mangas.push(SManga {
            url,
            title: Some(title),
            thumbnail_url: card.attr("style").and_then(css_url),
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn find_series_ld(doc: &Html) -> Result<Option<ComicSeriesLd>, SourceError> {
    let scripts = selector("script[type='application/ld+json']")?;
    for script in doc.select(&scripts) {
        let data: String = script.text().collect();
        let Ok(parsed) = serde_json::from_str::<ComicSeriesLd>(&data) else {
            continue;
        };
        if parsed.node_type == "ComicSeries" {
            return Ok(Some(parsed));
        }
    }
    Ok(None)
}

fn meta_content(doc: &Html, property: &str) -> Result<Option<String>, SourceError> {
    let css = format!("meta[property='{property}']");
    Ok(doc
        .select(&selector(&css)?)
        .next()
        .and_then(|meta| meta.attr("content"))
        .map(str::to_owned))
}

fn parse_details(doc: &Html, manga_url: &str) -> Result<SManga, SourceError> {
    let ld = find_series_ld(doc)?;
    let title = ld
        .as_ref()
        .map(|ld| ld.name.trim())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .or_else(|| doc.select(&selector("h1").ok()?).next().map(jsoup_text))
        .ok_or_else(|| SourceError::Other(format!("Empty title for {manga_url}")))?;
    let thumbnail_url = ld
        .as_ref()
        .map(|ld| ld.image.trim())
        .filter(|image| !image.is_empty())
        .map(str::to_owned)
        .or(meta_content(doc, "og:image")?);
    let description_text = ld
        .as_ref()
        .map(|ld| ld.description.trim())
        .filter(|description| !description.is_empty())
        .map(str::to_owned)
        .or(meta_content(doc, "og:description")?);
    let mut sections = Vec::new();
    if let Some(text) = description_text.filter(|text| !text.trim().is_empty()) {
        sections.push(text.trim().to_owned());
    }
    if let Some(genre) = ld
        .as_ref()
        .map(|ld| ld.genre.as_str())
        .filter(|genre| !genre.is_empty())
    {
        sections.push(format!("Gênero: {genre}"));
    }
    if let Some(author) = ld
        .as_ref()
        .and_then(|ld| ld.author.as_ref())
        .map(|author| author.name.as_str())
        .filter(|name| !name.is_empty())
    {
        sections.push(format!("Autor: @{author}"));
    }
    let description = sections.join("\n\n");
    Ok(SManga {
        url: manga_url.to_owned(),
        title: Some(title),
        thumbnail_url,
        description: if description.is_empty() {
            None
        } else {
            Some(description)
        },
        author: ld
            .as_ref()
            .and_then(|ld| ld.author.as_ref())
            .map(|author| author.name.trim())
            .filter(|name| !name.is_empty())
            .map(str::to_owned),
        genre: ld
            .as_ref()
            .map(|ld| ld.genre.trim())
            .filter(|genre| !genre.is_empty())
            .map(str::to_owned),
        ..SManga::default()
    })
}

fn chapter_slug(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("/comic/")?;
    let (_, rest) = rest.split_once('/')?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    if end == 0 { None } else { Some(&rest[..end]) }
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let links = selector("#chapterListContainer .chapter-list-item a[href]")?;
    let mut chapters: Vec<SChapter> = Vec::new();
    let mut seen = HashSet::new();
    for link in doc.select(&links) {
        let href = abs_url(base, link, "href");
        let Ok(parsed) = Url::parse(&href) else {
            continue;
        };
        let path = parsed.path().to_owned();
        let Some(slug) = chapter_slug(&path).map(str::to_owned) else {
            continue;
        };
        let name = {
            let text = jsoup_text(link);
            if text.trim().is_empty() {
                format!("Capítulo {slug}")
            } else {
                text
            }
        };
        if !seen.insert(path.clone()) {
            continue;
        }
        chapters.push(SChapter {
            url: path,
            name,
            chapter_number: slug.parse::<f32>().unwrap_or(0.0),
            ..SChapter::default()
        });
    }
    chapters.sort_by(|left, right| {
        right
            .chapter_number
            .partial_cmp(&left.chapter_number)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(chapters)
}

impl Fliptru {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Fliptru".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Fliptru ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url, Response), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base, response))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn browse_page(&self, base: &str, page: i32) -> Result<MangasPage, SourceError> {
        let url = if page > 1 {
            format!("{base}?page={page}")
        } else {
            base.to_owned()
        };
        let (doc, _, _) = self.get_document(url).await?;
        Ok(MangasPage {
            mangas: parse_cards(&doc)?,
            has_next_page: doc.select(&selector("#loadMoreComics a")?).next().is_some(),
        })
    }

    async fn search_comics(&self, query: &str) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/search/"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut().append_pair("term", query);
        let request = Request::get(url.to_string()).header("X-Requested-With", "XMLHttpRequest");
        let body = self.net.send(request).await?.success()?.text();
        let results: Vec<SearchResultDto> = serde_json::from_str(&body)
            .map_err(|error| SourceError::Other(format!("search: {error}")))?;
        let mut mangas = Vec::new();
        for result in results {
            let trimmed = result.url.split('?').next().unwrap_or(&result.url);
            let path = trimmed.strip_suffix("/info").unwrap_or(trimmed).to_owned();
            if !path.starts_with("/comic/") {
                continue;
            }
            let candidate = result
                .label
                .split_once(" - @")
                .map_or(result.label.as_str(), |(name, _)| name);
            let title = if candidate.trim().is_empty() {
                result.label.as_str()
            } else {
                candidate
            };
            if title.trim().is_empty() {
                continue;
            }
            mangas.push(SManga {
                url: path,
                title: Some(title.to_owned()),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }
}

#[async_trait]
impl Source for Fliptru {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Gênero".to_owned(),
            values: GENRE_LABELS
                .iter()
                .map(|label| (*label).to_owned())
                .collect(),
            default: 0,
        }])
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
        if page > 1 {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let (doc, _, _) = self
            .get_document(format!("{BASE_URL}/most_popular_list/"))
            .await?;
        Ok(MangasPage {
            mangas: parse_cards(&doc)?,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse_page(&format!("{BASE_URL}/comics/all"), page)
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            if page > 1 {
                return Ok(MangasPage {
                    mangas: Vec::new(),
                    has_next_page: false,
                });
            }
            return self.search_comics(query).await;
        }
        let mut genre = "";
        for change in filters {
            if change.position == 0
                && let Some(state) = change
                    .select_state
                    .and_then(|state| usize::try_from(state).ok())
            {
                genre = GENRE_SLUGS.get(state).copied().unwrap_or("");
            }
        }
        let base = if genre.is_empty() {
            format!("{BASE_URL}/comics/all")
        } else {
            format!("{BASE_URL}/category/{genre}")
        };
        self.browse_page(&base, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base, _) = self.get_document(Self::manga_url(&manga)).await?;
        let mut details = parse_details(&doc, &manga.url)?;
        details.initialized = true;
        let chapters = parse_chapters(&doc, &base)?;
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
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::chapter_url(chapter)))
            .await?
            .success()?;
        let path =
            Url::parse(&response.url).map_or_else(|_| String::new(), |url| url.path().to_owned());
        if path.starts_with("/users/") {
            return Err(SourceError::Io {
                host_unreachable: false,
            });
        }
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        let doc = Html::parse_document(&response.text());
        let images = selector("div.comic_page_image img")?;
        let mut urls: Vec<String> = Vec::new();
        for image in doc.select(&images) {
            let data_src = abs_url(&base, image, "data-src");
            let url = if data_src.is_empty() {
                abs_url(&base, image, "src")
            } else {
                data_src
            };
            if !url.starts_with("http") || urls.contains(&url) {
                continue;
            }
            urls.push(url);
        }
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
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
            .send(Request::get(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_slugs_come_from_the_path() {
        assert_eq!(
            chapter_slug("/comic/a-pervertida-e-o-virtuoso-eenb/010"),
            Some("010")
        );
        assert_eq!(chapter_slug("/comic/a/"), None);
        assert_eq!(chapter_slug("/other/a/010"), None);
    }

    #[test]
    fn genre_slugs_follow_the_filter_order() {
        assert_eq!(GENRE_LABELS.len(), GENRE_SLUGS.len());
        assert_eq!(*GENRE_SLUGS.get(14).unwrap(), "romance");
        assert_eq!(*GENRE_SLUGS.get(9).unwrap(), "ficcao-cientifica");
    }
}
