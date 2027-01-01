#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://horahentai.com";
const SOURCE_ID: i64 = 542_325_806_354_392_983;

const STATUS_COMPLETED: i32 = 2;

const CATEGORIES: &[(&str, &str)] = &[
    ("Todas", ""),
    ("Doujinshi", "doujinshi"),
    ("Mangá Hentai", "manga-hentai"),
    ("Comics", "comics"),
    ("Sem Censura", "hentai-sem-censura"),
];

const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

static CHAPTER_NUMBER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\d+(?:\.\d+)?)").ok());
static GALLERY_ID_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^galeria-\d+$").ok());

pub struct HoraHentai {
    info: SourceInfo,
    net: Net,
}

impl HoraHentai {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Hora Hentai".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Hora Hentai ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn fetch_listing(&self, listing_url: &str, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{listing_url}{}", page_path(page));
        let response = self.net.send(Request::get(url)).await?.success()?;
        parse_listing(&response)
    }

    async fn fetch_document(&self, url: String) -> Result<(Url, Html), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((base, Html::parse_document(&response.text())))
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let Some(slug) = url
            .path_segments()
            .and_then(|mut segments| segments.next())
            .filter(|slug| !slug.is_empty())
            .map(str::to_owned)
        else {
            return Ok(None);
        };
        let manga_url = format!("/{slug}/");
        let (base, doc) = self
            .fetch_document(format!("{BASE_URL}{manga_url}"))
            .await?;
        Ok(Some(parse_details(&doc, &base, &manga_url)?))
    }
}

fn web_url(query: &str) -> Option<Url> {
    Url::parse(query)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

fn page_path(page: i32) -> String {
    if page > 1 {
        format!("page/{page}/")
    } else {
        String::new()
    }
}

fn encode_query(value: &str) -> String {
    utf8_percent_encode(value, OKHTTP_QUERY_SET).to_string()
}

fn parse_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|text| DateTime::parse_from_rfc3339(text).ok())
        .map_or(0, |date| date.timestamp_millis())
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn select<'a>(doc: &'a Html, css: &str) -> Result<Vec<ElementRef<'a>>, SourceError> {
    Ok(doc.select(&parse_selector(css)?).collect())
}

fn first<'a>(doc: &'a Html, css: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    Ok(doc.select(&parse_selector(css)?).next())
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base
            .join(value)
            .map_or_else(|_| String::new(), String::from),
        _ => String::new(),
    }
}

fn parse_listing(response: &Response) -> Result<MangasPage, SourceError> {
    let base = Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
    let doc = Html::parse_document(&response.text());
    let mut mangas = Vec::new();
    for element in select(&doc, ".lista li.novo-card-item a.novo-card-link-img")? {
        let href = abs_url(&base, element, "href");
        let url = Url::parse(&href)
            .map(|url| url.path().to_owned())
            .map_err(|error| SourceError::Other(format!("invalid manga url {href}: {error}")))?;
        let thumbnail_url = element
            .select(&parse_selector("img")?)
            .next()
            .map(|img| abs_url(&base, img, "src"));
        mangas.push(SManga {
            url,
            title: Some(element.attr("title").unwrap_or_default().to_owned()),
            thumbnail_url,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: first(&doc, "ul.paginacao li.next a")?.is_some(),
    })
}

fn published_time(doc: &Html) -> Result<i64, SourceError> {
    Ok(first(doc, "meta[property=\"article:published_time\"]")?
        .and_then(|meta| meta.attr("content"))
        .map_or(0, |content| parse_instant(Some(content))))
}

fn parse_details(doc: &Html, base: &Url, manga_url: &str) -> Result<SManga, SourceError> {
    let galleries = select(doc, "div.galeriaTabItem")?;
    let title = first(doc, "h1.post-titulo")?
        .ok_or_else(|| SourceError::Other(format!("missing title for {manga_url}")))?;
    let tags = select(
        doc,
        "ul.post-itens a[href*='/category/'] .postTagNome, ul.post-itens a[href*='/tag/'] .postTagNome",
    )?;
    Ok(SManga {
        url: manga_url.to_owned(),
        title: Some(jsoup_text(title)),
        thumbnail_url: first(doc, ".post-capa img")?.map(|img| abs_url(base, img, "src")),
        description: first(doc, "h1.post-titulo + .form-group")?.map(jsoup_text),
        genre: if tags.is_empty() {
            None
        } else {
            Some(
                tags.into_iter()
                    .map(jsoup_text)
                    .collect::<Vec<_>>()
                    .join(", "),
            )
        },
        status: STATUS_COMPLETED,
        update_strategy: if galleries.is_empty() {
            UpdateStrategy::OnlyFetchOnce
        } else {
            UpdateStrategy::AlwaysUpdate
        },
        initialized: true,
        memo: Map::new(),
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html, manga_url: &str) -> Result<Vec<SChapter>, SourceError> {
    let galleries = select(doc, "div.galeriaTabItem")?;
    if galleries.is_empty() {
        return Ok(vec![SChapter {
            url: manga_url.to_owned(),
            name: "Capítulo".to_owned(),
            chapter_number: 1.0,
            scanlator: None,
            date_upload: published_time(doc)?,
            memo: Map::new(),
            ..Default::default()
        }]);
    }
    let date = published_time(doc)?;
    let mut chapters: Vec<SChapter> = galleries
        .into_iter()
        .filter_map(|gallery| gallery_chapter(gallery, manga_url, date).transpose())
        .collect::<Result<Vec<_>, _>>()?;
    chapters.reverse();
    Ok(chapters)
}

fn gallery_chapter(
    element: ElementRef<'_>,
    manga_url: &str,
    date: i64,
) -> Result<Option<SChapter>, SourceError> {
    let gallery_id = element
        .select(&parse_selector("div.galeriaConteudo")?)
        .find(|gallery| {
            gallery
                .attr("id")
                .is_some_and(|id| GALLERY_ID_RE.as_ref().is_some_and(|re| re.is_match(id)))
        })
        .and_then(|gallery| gallery.attr("id"))
        .map(str::to_owned);
    let Some(gallery_id) = gallery_id else {
        return Ok(None);
    };
    let label = element
        .select(&parse_selector(".galeriaTabCapitulo")?)
        .next()
        .map_or_else(String::new, jsoup_text);
    let chapter_title = element
        .select(&parse_selector(".galeriaTabTitulo")?)
        .next()
        .map_or_else(String::new, jsoup_text);
    let name = if label.is_empty() {
        if chapter_title.is_empty() {
            "Capítulo".to_owned()
        } else {
            chapter_title
        }
    } else if chapter_title.is_empty() {
        label.clone()
    } else {
        format!("{label}: {chapter_title}")
    };
    let chapter_number = CHAPTER_NUMBER_RE
        .as_ref()
        .and_then(|re| re.find(&label))
        .and_then(|matched| matched.as_str().parse::<f32>().ok())
        .unwrap_or(-1.0);
    Ok(Some(SChapter {
        url: format!("{manga_url}#{gallery_id}"),
        name,
        chapter_number,
        scanlator: None,
        date_upload: date,
        memo: Map::new(),
        ..Default::default()
    }))
}

#[async_trait]
impl Source for HoraHentai {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let hint = if self.info.lang == "pt-BR" {
            "Toque em 'Redefinir' para carregar os filtros"
        } else {
            "Tap 'Reset' to load filters"
        };
        Ok(vec![
            Filter::Header {
                name: "Filtros são ignorados na busca por texto".to_owned(),
            },
            Filter::Select {
                name: "Categoria".to_owned(),
                values: CATEGORIES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: hint.to_owned(),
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
        self.fetch_listing(&format!("{BASE_URL}/popular/"), page)
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_listing(&format!("{BASE_URL}/"), page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = web_url(query) {
            let mangas = self.get_manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        if !query.trim().is_empty() {
            let url = format!(
                "{BASE_URL}/{}?s={}",
                page_path(page),
                encode_query(query.trim())
            );
            let response = self.net.send(Request::get(url)).await?.success()?;
            return parse_listing(&response);
        }
        let category = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .and_then(|state| CATEGORIES.get(state))
            .map_or_else(String::new, |(_, slug)| (*slug).to_owned());
        if category.is_empty() {
            return self.latest(page).await;
        }
        self.fetch_listing(&format!("{BASE_URL}/category/{category}/"), page)
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (base, doc) = self
            .fetch_document(format!("{BASE_URL}{}", manga.url))
            .await?;
        Ok(MangaUpdate {
            manga: parse_details(&doc, &base, &manga.url)?,
            chapters: parse_chapters(&doc, &manga.url)?,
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
        let gallery_id = chapter
            .url
            .split_once('#')
            .map_or("", |(_, fragment)| fragment);
        let page_url = chapter.url.split('#').next().unwrap_or("");
        let (base, doc) = self.fetch_document(format!("{BASE_URL}{page_url}")).await?;
        let images = if gallery_id.is_empty() {
            select(&doc, "ul.post-fotos li img")?
        } else {
            select(&doc, &format!("div.galeriaConteudo#{gallery_id} img"))?
        };
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, img)| {
                let image_url = abs_url(&base, img, "data-src");
                let image_url = if image_url.is_empty() {
                    abs_url(&base, img, "src")
                } else {
                    image_url
                };
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                }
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

    #[test]
    fn page_paths_start_at_page_two() {
        assert_eq!(page_path(1), "");
        assert_eq!(page_path(2), "page/2/");
        assert_eq!(page_path(140), "page/140/");
    }

    #[test]
    fn chapter_numbers_come_from_the_label() {
        let number = |label: &str| {
            CHAPTER_NUMBER_RE
                .as_ref()
                .unwrap()
                .find(label)
                .and_then(|matched| matched.as_str().parse::<f32>().ok())
                .unwrap_or(-1.0)
        };
        assert_eq!(number("Capítulo 12"), 12.0);
        assert_eq!(number("Cap. 3.5 - Fim"), 3.5);
        assert_eq!(number("Extra"), -1.0);
    }

    #[test]
    fn gallery_ids_must_be_galeria_dash_number() {
        let matches = |id: &str| GALLERY_ID_RE.as_ref().unwrap().is_match(id);
        assert!(matches("galeria-93024"));
        assert!(!matches("galeria-"));
        assert!(!matches("xgaleria-1"));
        assert!(!matches("galeria-12a"));
    }

    #[test]
    fn search_urls_encode_the_term() {
        assert_eq!(
            format!("{BASE_URL}/{}?s={}", page_path(1), encode_query("a b")),
            "https://horahentai.com/?s=a%20b"
        );
        assert_eq!(
            format!("{BASE_URL}/{}?s={}", page_path(2), encode_query("love")),
            "https://horahentai.com/page/2/?s=love"
        );
    }

    #[test]
    fn published_times_are_parsed() {
        assert_eq!(
            parse_instant(Some("2026-09-06T01:00:54+00:00")),
            1_788_656_454_000
        );
        assert_eq!(parse_instant(None), 0);
    }
}
