#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://visormanga.com";
const SOURCE_ID: i64 = 1_691_961_809_877_311_097;
const FILTER_HINT: &str = "Pulse 'Restablecer' para cargar los filtros";
const GENRE_FILTER_NAME: &str = "Género (se ignora al buscar por texto)";
const GENRE_ALL: &str = "Todos";

static CHAPTER_SLUG: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(.+)-([0-9]+(?:\.[0-9]+)?)$").ok());

#[derive(Clone)]
struct Genre {
    name: String,
    slug: String,
}

pub struct VisorMangaUnoriginal {
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<Genre>>>,
}

impl VisorMangaUnoriginal {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "VisorManga (unoriginal)".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("VisorManga (unoriginal) ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            genres: Mutex::new(None),
        }
    }

    fn cached_genres(&self) -> Option<Vec<Genre>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    fn genre_slug(&self, state: usize) -> Option<String> {
        let genres = self.cached_genres()?;
        genres
            .get(state.checked_sub(1)?)
            .map(|genre| genre.slug.clone())
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn load_genres(&self) -> Result<Vec<Genre>, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/biblioteca")).await?;
        let genres = parse_genres(&doc, &base)?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Ok(genres)
    }

    async fn get_manga_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let mangas = parse_manga_list(&doc, &base)?;
        let next = selector("a.page-link[rel=next]")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next).next().is_some(),
        })
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/manga/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/leer/{}", chapter.url)
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn last_segment(url: &str) -> String {
    url.rsplit('/').next().unwrap_or_default().to_owned()
}

fn parse_genres(doc: &Html, base: &Url) -> Result<Vec<Genre>, SourceError> {
    let links = selector("ul.genres a[href*='/genero/']")?;
    Ok(doc
        .select(&links)
        .map(|link| Genre {
            name: jsoup_text(link),
            slug: last_segment(&abs_url(base, link, "href")),
        })
        .collect())
}

fn parse_manga_list(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let links = selector(".manga_portada .image-post > a[href*='/manga/']")?;
    let title_sel = selector(".chapter-title-updated")?;
    let img_sel = selector("img")?;
    doc.select(&links)
        .map(|link| {
            let title = link
                .select(&title_sel)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
            Ok(SManga {
                url: last_segment(&abs_url(base, link, "href")),
                title: Some(title),
                thumbnail_url: link
                    .select(&img_sel)
                    .next()
                    .map(|img| abs_url(base, img, "src")),
                status: 0,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                ..SManga::default()
            })
        })
        .collect()
}

fn parse_latest(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let links = selector(".last-chapters-content .image-post > a[href*='/leer/']")?;
    let title_sel = selector(".chapter-title-updated")?;
    let img_sel = selector("img")?;
    let mut mangas: Vec<SManga> = Vec::new();
    for link in doc.select(&links) {
        let slug = last_segment(&abs_url(base, link, "href"));
        let url = series_slug(&slug)
            .ok_or_else(|| SourceError::Other(format!("unexpected chapter slug {slug}")))?;
        if mangas.iter().any(|manga| manga.url == url) {
            continue;
        }
        let title = link
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        mangas.push(SManga {
            url,
            title: Some(title),
            thumbnail_url: link
                .select(&img_sel)
                .next()
                .map(|img| abs_url(base, img, "src")),
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn series_slug(chapter_slug: &str) -> Option<String> {
    let regex = CHAPTER_SLUG.as_ref()?;
    regex
        .captures(chapter_slug)
        .and_then(|captures| captures.get(1))
        .map(|slug| slug.as_str().to_owned())
}

fn chapter_number(chapter_slug: &str) -> f32 {
    CHAPTER_SLUG
        .as_ref()
        .and_then(|regex| regex.captures(chapter_slug))
        .and_then(|captures| captures.get(2))
        .and_then(|number| number.as_str().parse::<f32>().ok())
        .unwrap_or(-1.0)
}

fn parse_details(doc: &Html, base: &Url, slug: &str) -> Result<SManga, SourceError> {
    let title_sel = selector(".breadcrumb li:last-child")?;
    let cover_sel = selector(".front-page-image img")?;
    let type_sel = selector(".front-page-image .type-manga")?;
    let genre_sel = selector(".genres-manga-content .genre-entrada")?;
    let synopsis_sel = selector(".sinopsis p.content")?;
    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let mut genres: Vec<String> = doc
        .select(&type_sel)
        .next()
        .map(jsoup_text)
        .into_iter()
        .collect();
    genres.extend(doc.select(&genre_sel).map(jsoup_text));
    let genre = (!genres.is_empty()).then(|| genres.join(", "));
    Ok(SManga {
        url: slug.to_owned(),
        title: Some(title),
        thumbnail_url: doc
            .select(&cover_sel)
            .next()
            .map(|img| abs_url(base, img, "src")),
        genre,
        description: doc
            .select(&synopsis_sel)
            .next()
            .map(|element| unescape_html_entities(&jsoup_text(element))),
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let links = selector(".ul-manga-chapter a[href*='/leer/']")?;
    let name_sel = selector(".chapter-li-a")?;
    doc.select(&links)
        .map(|link| {
            let url = last_segment(&abs_url(base, link, "href"));
            let name = link
                .select(&name_sel)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing chapter title".to_owned()))?;
            let number = chapter_number(&url);
            Ok(SChapter {
                url,
                name,
                chapter_number: number,
                scanlator: None,
                date_upload: 0,
                memo: Map::new(),
                ..Default::default()
            })
        })
        .collect()
}

fn unescape_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    Html::parse_fragment(input).root_element().text().collect()
}

#[async_trait]
impl Source for VisorMangaUnoriginal {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if self.cached_genres().is_none() {
            let _preload = self.load_genres().await;
            return Ok(vec![Filter::Header {
                name: FILTER_HINT.to_owned(),
            }]);
        }
        let mut values = vec![GENRE_ALL.to_owned()];
        values.extend(
            self.cached_genres()
                .unwrap_or_default()
                .into_iter()
                .map(|genre| genre.name),
        );
        Ok(vec![Filter::Select {
            name: GENRE_FILTER_NAME.to_owned(),
            values,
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
        self.get_manga_list(&format!("{BASE_URL}/biblioteca?page={page}"))
            .await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/")).await?;
        Ok(MangasPage {
            mangas: parse_latest(&doc, &base)?,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let state = filters.iter().find_map(|change| change.select_state);
        let genre = state
            .and_then(|state| usize::try_from(state).ok())
            .and_then(|state| self.genre_slug(state));
        let mut url = if !query.trim().is_empty() {
            let mut url = Url::parse(&format!("{BASE_URL}/biblioteca"))
                .map_err(|error| SourceError::Other(format!("invalid search url: {error}")))?;
            url.query_pairs_mut().append_pair("search", query.trim());
            url
        } else if let Some(genre) = genre {
            Url::parse(&format!("{BASE_URL}/genero/{genre}"))
                .map_err(|error| SourceError::Other(format!("invalid genre url: {error}")))?
        } else {
            Url::parse(&format!("{BASE_URL}/biblioteca"))
                .map_err(|error| SourceError::Other(format!("invalid search url: {error}")))?
        };
        url.query_pairs_mut().append_pair("page", &page.to_string());
        self.get_manga_list(url.as_str()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        let mut details = parse_details(&doc, &base, &manga.url)?;
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: parse_chapters(&doc, &base)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&Self::chapter_url(chapter)).await?;
        let images = selector("#image-alls img[data-src]")?;
        Ok(doc
            .select(&images)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, img, "data-src")),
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
    fn chapter_slugs_split_into_series_and_number() {
        assert_eq!(series_slug("jinx-103.00").as_deref(), Some("jinx"));
        assert_eq!(
            series_slug("no-caere-por-segunda-vez-38.00").as_deref(),
            Some("no-caere-por-segunda-vez")
        );
        assert_eq!(series_slug("no-number-here"), None);
        assert_eq!(chapter_number("no-caere-por-segunda-vez-38.00"), 38.0);
        assert_eq!(chapter_number("jinx-103"), 103.0);
        assert_eq!(chapter_number("no-number-here"), -1.0);
    }

    #[test]
    fn genres_come_from_the_library_links() {
        let base = Url::parse("https://visormanga.com/biblioteca").unwrap();
        let doc = Html::parse_document(
            r#"<ul class="genres">
                 <li><a href="https://visormanga.com/genero/accion">Acción</a></li>
                 <li><a href="/genero/recuentos-de-la-vida"> Recuentos de la vida </a></li>
               </ul>"#,
        );
        let genres = parse_genres(&doc, &base).unwrap();
        assert_eq!(genres.len(), 2);
        assert_eq!(genres.first().unwrap().name, "Acción");
        assert_eq!(genres.first().unwrap().slug, "accion");
        assert_eq!(genres.get(1).unwrap().name, "Recuentos de la vida");
        assert_eq!(genres.get(1).unwrap().slug, "recuentos-de-la-vida");
    }

    #[test]
    fn details_read_title_genres_and_synopsis() {
        let base = Url::parse("https://visormanga.com/manga/x").unwrap();
        let doc = Html::parse_document(
            r#"<ol class="breadcrumb"><li><a href="/">Inicio</a></li><li class="noselect"> Some Title </li></ol>
               <div class="front-page-image"><img src="https://thumbs.visormanga.com/cover/x.jpg">
                 <span class="type-manga noselect">Manhwa</span></div>
               <div class="genres-manga-content">
                 <a href="/genero/drama"><span class="genre-entrada">Drama</span></a>
                 <a href="/genero/ecchi"><span class="genre-entrada">Ecchi</span></a>
               </div>
               <div class="sinopsis"><p class="content noselect">Don&#8217;t &amp; Do</p></div>"#,
        );
        let manga = parse_details(&doc, &base, "x").unwrap();
        assert_eq!(manga.url, "x");
        assert_eq!(manga.title.as_deref(), Some("Some Title"));
        assert_eq!(manga.genre.as_deref(), Some("Manhwa, Drama, Ecchi"));
        assert_eq!(manga.description.as_deref(), Some("Don\u{2019}t & Do"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://thumbs.visormanga.com/cover/x.jpg")
        );
    }

    #[test]
    fn chapter_lists_keep_the_document_order() {
        let base = Url::parse("https://visormanga.com/manga/x").unwrap();
        let doc = Html::parse_document(
            r#"<ul class="ul-manga-chapter">
                 <li><a href="https://visormanga.com/leer/x-2.00"><span class="chapter-li-a"> Capítulo 2.00 </span></a></li>
                 <li><a href="https://visormanga.com/leer/x-1.00"><span class="chapter-li-a"> Capítulo 1.00 </span></a></li>
               </ul>"#,
        );
        let chapters = parse_chapters(&doc, &base).unwrap();
        assert_eq!(chapters.first().unwrap().url, "x-2.00");
        assert_eq!(chapters.first().unwrap().name, "Capítulo 2.00");
        assert_eq!(chapters.first().unwrap().chapter_number, 2.0);
        assert_eq!(chapters.get(1).unwrap().chapter_number, 1.0);
    }

    #[test]
    fn latest_dedupes_by_series_slug() {
        let base = Url::parse("https://visormanga.com/").unwrap();
        let doc = Html::parse_document(
            r#"<div class="last-chapters-content">
                 <div class="image-post"><a href="https://visormanga.com/leer/x-2.00">
                   <img src="https://thumbs.visormanga.com/cover/x.jpg">
                   <span class="chapter-title-updated">X</span></a></div>
                 <div class="image-post"><a href="https://visormanga.com/leer/x-1.00">
                   <span class="chapter-title-updated">X</span></a></div>
                 <div class="image-post"><a href="https://visormanga.com/leer/y-1.00">
                   <span class="chapter-title-updated">Y</span></a></div>
               </div>"#,
        );
        let mangas = parse_latest(&doc, &base).unwrap();
        let urls: Vec<&str> = mangas.iter().map(|manga| manga.url.as_str()).collect();
        assert_eq!(urls, vec!["x", "y"]);
        assert_eq!(
            mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://thumbs.visormanga.com/cover/x.jpg")
        );
    }
}
