#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod dto;
mod filters;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use scraper::{ElementRef, Html, Selector};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_chapter_date;
use crate::dto::{MangaEntry, MangaListDto};
use crate::filters::{filters, selected_chapters, selected_genres, selected_type};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangalect.org";
const IMAGE_BASE_URL: &str = "https://images.mangalect.org/file/leermangaesp";
const SOURCE_ID: i64 = 8_196_066_207_928_937_350;
const PAGE_SIZE: i32 = 20;
const MANGA_PATH_PREFIX: &str = "/info/";

const QUERY_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'<')
    .add(b'>')
    .add(b'@')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

pub struct LeerMangaEsp {
    info: SourceInfo,
    net: Net,
}

impl LeerMangaEsp {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "LeerMangaEsp".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("LeerMangaEsp ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = parse_url(&response.url)?;
        Ok((doc, base))
    }

    async fn read<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if !is_supported_deeplink(url) {
            return Ok(None);
        }
        let Some(slug) = url
            .path_segments()
            .and_then(|mut segments| segments.nth(1))
            .filter(|slug| !slug.trim().is_empty())
        else {
            return Ok(None);
        };
        let (doc, base) = self.get_doc(&manga_url_from_slug(slug)?).await?;
        parse_manga_details(&doc, &base).map(Some)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn chapter_page(&self, url: &str) -> Result<ChapterPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let details = parse_manga_details(&doc, &base)?;
        let chapters = parse_chapters(&doc, &base)?;
        let next = match next_chapter_page(&doc)? {
            Some(href) => Some(
                base.join(&href)
                    .map_err(|error| {
                        SourceError::Other(format!("invalid next chapter page {href}: {error}"))
                    })?
                    .to_string(),
            ),
            None => None,
        };
        Ok(ChapterPage {
            details,
            chapters,
            next,
        })
    }
}

struct ChapterPage {
    details: SManga,
    chapters: Vec<SChapter>,
    next: Option<String>,
}

fn collect_chapters(
    seen: &mut std::collections::HashSet<String>,
    out: &mut Vec<SChapter>,
    chapters: Vec<SChapter>,
) {
    for chapter in chapters {
        if seen.insert(chapter.url.clone()) {
            out.push(chapter);
        }
    }
}

fn parse_url(url: &str) -> Result<Url, SourceError> {
    Url::parse(url).map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))
}

fn base_url() -> Result<Url, SourceError> {
    parse_url(BASE_URL)
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    let mut out = String::new();
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch.is_ascii_whitespace() {
            pending_space = true;
            continue;
        }
        if pending_space && !out.is_empty() {
            out.push(' ');
        }
        pending_space = false;
        out.push(ch);
    }
    out
}

fn element_text(doc: &Html, css: &str) -> Result<Option<String>, SourceError> {
    let sel = selector(css)?;
    Ok(doc.select(&sel).next().map(jsoup_text))
}

fn attr(el: ElementRef<'_>, name: &str) -> String {
    el.attr(name).unwrap_or("").to_owned()
}

fn abs_attr(base: &Url, el: ElementRef<'_>, name: &str) -> String {
    match el.attr(name).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn manga_url_from_slug(slug: &str) -> Result<String, SourceError> {
    let normalized = slug.trim();
    let normalized = normalized.strip_prefix("/info/").unwrap_or(normalized);
    let normalized = normalized.trim_matches('/');
    let slug = normalized.split('/').next().unwrap_or("");
    let mut url = base_url()?;
    url.set_path(&format!("{MANGA_PATH_PREFIX}{slug}/"));
    Ok(url.to_string())
}

fn is_supported_deeplink(url: &Url) -> bool {
    if !url
        .host_str()
        .is_some_and(|host| host.contains("mangalect"))
    {
        return false;
    }
    let first = url
        .path_segments()
        .and_then(|mut segments| segments.next())
        .map(str::to_lowercase);
    match first.as_deref() {
        Some("info" | "manga" | "leer-m") => url
            .path_segments()
            .and_then(|mut segments| segments.nth(1))
            .is_some_and(|slug| !slug.trim().is_empty()),
        _ => false,
    }
}

fn chapter_page_url(chapter: &SChapter) -> String {
    let path = if let Ok(url) = Url::parse(chapter.url.trim()) {
        url.path().to_owned()
    } else {
        let trimmed = chapter.url.trim();
        if trimmed.is_empty() {
            return BASE_URL.to_owned();
        }
        if trimmed.starts_with('/') {
            trimmed.to_owned()
        } else {
            format!("/{trimmed}")
        }
    };
    format!("{BASE_URL}{path}")
}

fn chapter_path(base: &Url, href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() {
        return None;
    }
    base.join(href).ok().map(|url| url.path().to_owned())
}

fn thumbnail_url(portada: Option<&str>) -> Option<String> {
    let portada = portada?;
    let relative = portada.strip_prefix('/').unwrap_or(portada);
    if relative.trim().is_empty() {
        return None;
    }
    let mut url = Url::parse(IMAGE_BASE_URL).ok()?;
    let mut segments = url.path_segments_mut().ok()?;
    for segment in relative.split('/') {
        segments.push(segment);
    }
    drop(segments);
    Some(url.to_string())
}

fn to_smanga(entry: &MangaEntry) -> Option<SManga> {
    if entry.slug.trim().is_empty() {
        return None;
    }
    let mut genres = Vec::new();
    if let Some(t) = &entry.tipo {
        genres.push(t.clone());
    }
    if let Some(d) = &entry.demografia {
        genres.push(d.clone());
    }
    if let Some(gs) = &entry.generos {
        genres.extend(gs.iter().cloned());
    }
    Some(SManga {
        url: entry.slug.clone(),
        title: Some(entry.titulo.clone()),
        thumbnail_url: thumbnail_url(entry.portada.as_deref()),
        original_language: entry
            .tipo
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned),
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        ..SManga::default()
    })
}

fn to_mangas(entries: &[MangaEntry]) -> Vec<SManga> {
    entries.iter().filter_map(to_smanga).collect()
}

fn parse_status(text: &str) -> i32 {
    let lower = text.to_lowercase();
    if lower.contains("en curso") {
        1
    } else if lower.contains("finalizado") || lower.contains("completo") {
        2
    } else {
        0
    }
}

fn format_rating(score: f32) -> String {
    let clamped = f64::from(score).clamp(0.0, 5.0);
    let mut stars = String::new();
    for i in 0..5u8 {
        let rem = clamped - f64::from(i);
        if rem >= 0.75 {
            stars.push('★');
        } else if rem >= 0.25 {
            stars.push('✬');
        } else {
            stars.push('☆');
        }
    }
    let num = format!("{score:.2}");
    let num = num.trim_end_matches('0').trim_end_matches('.');
    format!("{stars} {num}")
}

fn parse_manga_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let slug = base
        .path_segments()
        .and_then(|mut segments| segments.nth(1))
        .unwrap_or_default()
        .to_owned();
    let title = element_text(doc, "h1.manga-title, .manga-title, h1")?
        .unwrap_or_default()
        .trim()
        .to_owned();
    if title.is_empty() {
        return Err(SourceError::Other(
            "Unable to parse manga details title".to_owned(),
        ));
    }
    let cover_sel = selector("img.manga-cover")?;
    let thumbnail_url = doc
        .select(&cover_sel)
        .next()
        .and_then(|el| el.value().attr("src"))
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .and_then(|u| base.join(u).ok())
        .map(String::from);
    let rating = element_text(doc, "#rating-avg")?
        .and_then(|t| t.trim().parse::<f32>().ok())
        .filter(|v| *v > 0.0);
    let mut md = ext_common::markdown::MarkdownDescription::default();
    if let Some(score) = rating {
        md.info(&format_rating(score));
    }
    if let Some(synopsis) = element_text(doc, "#synopsis-text")? {
        let trimmed = synopsis.trim();
        if !trimmed.is_empty() {
            md.description_text(trimmed);
        }
    }
    let alt_sel = selector(".alternate-titles li")?;
    let alts: Vec<String> = doc
        .select(&alt_sel)
        .map(jsoup_text)
        .filter(|t| !t.is_empty())
        .collect();
    if !alts.is_empty() {
        md.alt_titles(&alts, "Títulos alternativos");
    }
    let mut genres = Vec::new();
    let body_sel = selector("body")?;
    let mut original_language = None;
    if let Some(body) = doc.select(&body_sel).next() {
        if let Some(tipo) = body
            .value()
            .attr("data-manga-tipo")
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            original_language = ext_common::metadata::comic_type_language(tipo).map(str::to_owned);
        }
        for attr_name in ["data-manga-tipo", "data-manga-demografia"] {
            if let Some(val) = body
                .value()
                .attr(attr_name)
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                genres.push(val.to_owned());
            }
        }
    }
    let genre_sel = selector("#info-generos .genero-item")?;
    for el in doc.select(&genre_sel) {
        let g = jsoup_text(el);
        if !g.is_empty() {
            genres.push(g);
        }
    }
    let status = parse_status(&element_text(doc, "#info-block .status-text")?.unwrap_or_default());
    Ok(SManga {
        url: slug,
        title: Some(title),
        thumbnail_url,
        description: md.build(),
        alt_titles: alts,
        rating: rating
            .and_then(|score| ext_common::metadata::rating_from_scale(f64::from(score), 5.0, None)),
        original_language,
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        status,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = selector("#chapter-list a.chapter-link")?;
    let title_sel = selector(".chapter-title")?;
    let date_sel = selector(".chapter-date")?;
    let mut chapters = Vec::new();
    for element in doc.select(&link_sel) {
        let number = attr(element, "data-chapter").trim().to_owned();
        if attr(element, "id") == "continue-link" || number.is_empty() {
            continue;
        }
        let Some(path) = chapter_path(base, &attr(element, "href")) else {
            continue;
        };
        let title = element
            .select(&title_sel)
            .next()
            .map_or_default(jsoup_text)
            .trim()
            .to_owned();
        let name = if title.is_empty() {
            jsoup_text(element).trim().to_owned()
        } else {
            title
        };
        if name.is_empty() {
            continue;
        }
        let date = element.select(&date_sel).next().map_or_default(jsoup_text);
        chapters.push(SChapter {
            url: path,
            name,
            chapter_number: number.parse::<f32>().unwrap_or(-1.0),
            number: number
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
                .map(ext_common::metadata::chapter_number_string),
            date_upload: parse_chapter_date(&date),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn next_chapter_page(doc: &Html) -> Result<Option<String>, SourceError> {
    let sel = selector("#more-link")?;
    Ok(doc
        .select(&sel)
        .next()
        .map(|el| attr(el, "href"))
        .map(|href| href.trim().to_owned())
        .filter(|href| !href.is_empty()))
}

fn search_api_url(
    page: i32,
    query: Option<&str>,
    manga_type: Option<&str>,
    genres: &[&str],
    min_chapters: Option<&str>,
) -> Result<String, SourceError> {
    let mut url = base_url()?;
    url.set_path("/api/buscar_mangas/");
    let mut pairs: Vec<(&str, String)> = vec![
        ("page", page.to_string()),
        ("page_size", PAGE_SIZE.to_string()),
    ];
    if let Some(query) = query.filter(|query| !query.trim().is_empty()) {
        pairs.push(("query", query.to_owned()));
    }
    if let Some(manga_type) = manga_type.filter(|value| !value.trim().is_empty()) {
        pairs.push(("tipo", manga_type.to_owned()));
    }
    if !genres.is_empty() {
        pairs.push(("generos", genres.join(",")));
    }
    if let Some(caps) = min_chapters.filter(|v| !v.is_empty()) {
        pairs.push(("capitulos", caps.to_owned()));
    }
    let query_string = pairs
        .iter()
        .map(|(key, value)| format!("{key}={}", utf8_percent_encode(value, QUERY_ENCODE_SET)))
        .collect::<Vec<_>>()
        .join("&");
    url.set_query(Some(&query_string));
    Ok(url.to_string())
}

fn latest_manga(entries: Vec<MangaEntry>) -> Vec<MangaEntry> {
    let mut entries = entries;
    entries.sort_by(|a, b| {
        let left = a.fecha_publicacion.as_deref().unwrap_or_default();
        let right = b.fecha_publicacion.as_deref().unwrap_or_default();
        right.cmp(left)
    });
    entries
}

#[async_trait]
impl Source for LeerMangaEsp {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters())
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
        let (doc, _base) = self.get_doc(&format!("{BASE_URL}/")).await?;
        let sel = selector("script#ssr-trends-data")?;
        let data = doc
            .select(&sel)
            .next()
            .map_or_default(|el| el.text().collect::<String>());
        let entries: Vec<MangaEntry> = serde_json::from_str(&data)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        Ok(MangasPage {
            mangas: to_mangas(&entries),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let entries: Vec<MangaEntry> = self
            .read(&format!("{BASE_URL}/api/latest_chapters_with_dates/"))
            .await?;
        Ok(MangasPage {
            mangas: to_mangas(&latest_manga(entries)),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filter_changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            return Ok(MangasPage {
                mangas: self.manga_by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        let genres = selected_genres(filter_changes);
        let manga_type = selected_type(filter_changes);
        let query = query.trim();
        let url = search_api_url(
            page,
            (!query.is_empty()).then_some(query),
            manga_type,
            &genres,
            selected_chapters(filter_changes),
        )?;
        let dto: MangaListDto = self.read(&url).await?;
        Ok(MangasPage {
            mangas: to_mangas(&dto.resultados),
            has_next_page: dto.page < dto.total_pages,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let first = self
            .chapter_page(&format!("{BASE_URL}/info/{}/", manga.url))
            .await?;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: first.details,
                chapters,
                related: None,
            });
        }
        let mut seen = std::collections::HashSet::new();
        let mut chapter_list = Vec::new();
        collect_chapters(&mut seen, &mut chapter_list, first.chapters);
        let mut next = first.next;
        while let Some(url) = next {
            let page = self.chapter_page(&url).await?;
            collect_chapters(&mut seen, &mut chapter_list, page.chapters);
            next = page.next;
        }
        Ok(MangaUpdate {
            manga: first.details,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = match manga {
            Some(manga) => Some(manga_url_from_slug(&manga.url)?),
            None => None,
        };
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_page_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&chapter_page_url(chapter)).await?;
        let sel = selector("#cascade-view img.manga-image")?;
        Ok(doc
            .select(&sel)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_attr(&base, img, "src")),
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

    fn chapter(url: &str) -> SChapter {
        SChapter {
            url: url.to_owned(),
            ..SChapter::default()
        }
    }

    #[test]
    fn slugs_normalize_into_info_urls() {
        assert_eq!(
            manga_url_from_slug("kanojo-okarishimasu").unwrap(),
            "https://mangalect.org/info/kanojo-okarishimasu/"
        );
        assert_eq!(
            manga_url_from_slug("/info/nano-machine/extra").unwrap(),
            "https://mangalect.org/info/nano-machine/"
        );
        assert_eq!(
            manga_url_from_slug("  /zzzz-missing  ").unwrap(),
            "https://mangalect.org/info/zzzz-missing/"
        );
    }

    #[test]
    fn chapter_urls_reuse_the_path_of_absolute_urls() {
        assert_eq!(
            chapter_page_url(&chapter("/lectura/serie/12.00/")),
            "https://mangalect.org/lectura/serie/12.00/"
        );
        assert_eq!(
            chapter_page_url(&chapter("lectura/serie/12.00/")),
            "https://mangalect.org/lectura/serie/12.00/"
        );
        assert_eq!(
            chapter_page_url(&chapter("https://mirror.example/lectura/serie/12.00/?x=1")),
            "https://mangalect.org/lectura/serie/12.00/"
        );
        assert_eq!(chapter_page_url(&chapter("")), BASE_URL);
    }

    #[test]
    fn search_urls_encode_the_query_pairs_in_order() {
        let url =
            search_api_url(3, Some("a b"), Some("Manga"), &["Ciencia Ficción"], None).unwrap();
        assert_eq!(
            url,
            "https://mangalect.org/api/buscar_mangas/?page=3&page_size=20&query=a%20b&tipo=Manga&generos=Ciencia%20Ficci%C3%B3n"
        );
        let bare = search_api_url(1, None, Some(""), &[], None).unwrap();
        assert_eq!(
            bare,
            "https://mangalect.org/api/buscar_mangas/?page=1&page_size=20"
        );
    }

    #[test]
    fn covers_are_resolved_against_the_image_host() {
        assert_eq!(
            thumbnail_url(Some("portadas/a.webp")).as_deref(),
            Some("https://images.mangalect.org/file/leermangaesp/portadas/a.webp")
        );
        assert_eq!(
            thumbnail_url(Some("/portadas/a.webp")).as_deref(),
            Some("https://images.mangalect.org/file/leermangaesp/portadas/a.webp")
        );
        assert_eq!(thumbnail_url(Some("   ")), None);
        assert_eq!(thumbnail_url(None), None);
    }

    #[test]
    fn status_text_maps_to_the_manga_constants() {
        assert_eq!(parse_status("En curso"), 1);
        assert_eq!(parse_status("Finalizado"), 2);
        assert_eq!(parse_status("COMPLETO"), 2);
        assert_eq!(parse_status(""), 0);
    }

    #[test]
    fn deeplinks_accept_the_supported_paths() {
        let url = |raw| Url::parse(raw).unwrap();
        assert!(is_supported_deeplink(&url(
            "https://mangalect.org/manga/kanojo-okarishimasu"
        )));
        assert!(is_supported_deeplink(&url(
            "https://mangalect.org/leer-m/kanojo-okarishimasu/2"
        )));
        assert!(is_supported_deeplink(&url(
            "https://mangalect.org/info/kanojo-okarishimasu/"
        )));
        assert!(!is_supported_deeplink(&url("https://mangalect.org/manga/")));
        assert!(!is_supported_deeplink(&url(
            "https://mangalect.org/serie/abc"
        )));
        assert!(!is_supported_deeplink(&url(
            "https://example.com/manga/abc"
        )));
    }
}
