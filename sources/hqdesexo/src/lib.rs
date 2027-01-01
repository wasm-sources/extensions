#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.hqdesexo.com";
const SOURCE_ID: i64 = 856_181_348_034_023_716;
const SOURCE_NAME: &str = "HQ de Sexo";
const PAGE_SELECTOR: &str = "article.post img.full";
const DATE_FORMAT: &str = "%d %b %Y";
const ZONE_OFFSET_SECS: i32 = 7 * 3600;
const HTML_SUFFIX: &str = ".html";
const FILTER_FETCH_HINT: &str = "Toque em 'Redefinir' para carregar os filtros";

const CATEGORIES: &[(&str, &str)] = &[
    ("Cartoons", "cartoons"),
    ("Comics porno 3D", "comics-porno-3d"),
    ("Eroticos", "eroticos"),
    ("Hentai", "hentai"),
    ("Incesto", "incesto"),
    ("Interraciales", "interraciales"),
    ("Otros estilos", "otros-estilos"),
];

pub struct HqDeSexo {
    info: SourceInfo,
    net: Net,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if !(0x20..0x7f).contains(&byte) || b" \"'<>#&=".contains(&byte) {
            use std::fmt::Write as _;
            let _formatted = write!(out, "%{byte:02X}");
        } else {
            out.push(char::from(byte));
        }
    }
    out
}

fn parse_date(raw: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(raw.trim(), DATE_FORMAT) else {
        return 0;
    };
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    let Some(zone) = FixedOffset::east_opt(ZONE_OFFSET_SECS) else {
        return 0;
    };
    zone.from_local_datetime(&naive)
        .single()
        .map_or(0, |dt| dt.timestamp_millis())
}

fn card_to_manga(card: ElementRef<'_>, base: &Url) -> Result<Option<SManga>, SourceError> {
    let links = selector("h3.titulo a")?;
    let candidates: Vec<ElementRef<'_>> = card.select(&links).collect();
    if !candidates.iter().any(|link| {
        link.attr("href")
            .is_some_and(|href| href.trim().ends_with(HTML_SUFFIX))
    }) {
        return Ok(None);
    }
    let Some(link) = candidates.first().copied() else {
        return Ok(None);
    };
    let thumbnails = selector(".img img")?;
    Ok(Some(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(jsoup_text(link)),
        thumbnail_url: card
            .select(&thumbnails)
            .next()
            .map(|image| abs_url(base, image, "src"))
            .filter(|url| !url.is_empty()),
        ..SManga::default()
    }))
}

fn parse_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let thumbs = selector(".listamaster .thumb")?;
    let next = selector(".paginacao li.current + li > a")?;
    let mangas = doc
        .select(&thumbs)
        .map(|card| card_to_manga(card, base))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten()
        .collect();
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next).next().is_some(),
    })
}

fn keywords(doc: &Html) -> Result<Vec<String>, SourceError> {
    let metas = selector("meta")?;
    Ok(doc
        .select(&metas)
        .find(|meta| {
            meta.attr("name")
                .is_some_and(|name| name.trim().eq_ignore_ascii_case("keywords"))
        })
        .and_then(|meta| meta.attr("content"))
        .map_or_default(|content| content.split(',').map(str::to_owned).collect()))
}

fn parse_details(doc: &Html, url: &str) -> Result<SManga, SourceError> {
    let titles = selector(".descpost h2")?;
    let title = doc
        .select(&titles)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other(format!("missing title for {url}")))?;
    let paragraphs = selector(".descpost > p")?;
    let description = doc
        .select(&paragraphs)
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    let crumbs = selector("#breadcrumbs a[href*=\"/categoria/\"]")?;
    let mut parts: Vec<String> = doc
        .select(&crumbs)
        .map(jsoup_text)
        .map(|text| {
            text.strip_prefix('/')
                .map_or_else(|| text.clone(), str::to_owned)
        })
        .collect();
    parts.extend(keywords(doc)?);
    let mut seen: Vec<String> = Vec::new();
    let mut tags: Vec<String> = Vec::new();
    for part in parts {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let key = part.to_lowercase();
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        tags.push(part.to_owned());
    }
    let genre = (!tags.is_empty()).then(|| tags.join(", "));
    Ok(SManga {
        url: url.to_owned(),
        title: Some(title),
        author: None,
        artist: None,
        description: (!description.is_empty()).then_some(description),
        genre,
        status: 0,
        thumbnail_url: None,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

fn is_preview(doc: &Html) -> Result<bool, SourceError> {
    let anchors = selector("article.post a")?;
    let images = selector("img[src*=\"continuar\"]")?;
    Ok(doc
        .select(&anchors)
        .any(|anchor| anchor.select(&images).next().is_some()))
}

impl HqDeSexo {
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

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    async fn fetch_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        parse_list(&doc, &base)
    }

    fn latest_url(page: i32) -> String {
        if page == 1 {
            format!("{BASE_URL}/")
        } else {
            format!("{BASE_URL}/{page}/")
        }
    }
}

#[async_trait]
impl Source for HqDeSexo {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: FILTER_FETCH_HINT.to_owned(),
        }])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list(&format!("{BASE_URL}/topviews/")).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list(&Self::latest_url(page)).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let category = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .and_then(|state| state.checked_sub(1))
            .and_then(|index| CATEGORIES.get(index))
            .map(|(_, value)| *value);
        let url = if !query.trim().is_empty() {
            format!(
                "{BASE_URL}/pesquisa/?q={}&pg={page}",
                encode_query(query.trim())
            )
        } else if let Some(category) = category {
            if page == 1 {
                format!("{BASE_URL}/categoria/{category}/")
            } else {
                format!("{BASE_URL}/categoria/{category}/{page}/")
            }
        } else {
            Self::latest_url(page)
        };
        self.fetch_list(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, _) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        let has_pages = doc.select(&selector(PAGE_SELECTOR)?).next().is_some();
        let chapters = if has_pages {
            let date_upload = doc
                .select(&selector(".datapost")?)
                .next()
                .map(jsoup_text)
                .map_or(0, |text| parse_date(&text));
            let name = if is_preview(&doc)? {
                "Prévia".to_owned()
            } else {
                "Capítulo Único".to_owned()
            };
            vec![SChapter {
                url: manga.url.clone(),
                name,
                chapter_number: -1.0,
                scanlator: None,
                date_upload,
                memo: Map::new(),
                ..Default::default()
            }]
        } else {
            Vec::new()
        };
        let mut updated = parse_details(&doc, &manga.url)?;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let sel = selector(PAGE_SELECTOR)?;
        Ok(doc
            .select(&sel)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "src")),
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
    fn date_is_midnight_in_the_recording_zone() {
        assert_eq!(parse_date("06 Aug 2021"), 1_628_182_800_000);
        assert_eq!(parse_date("  06 Aug 2021 "), 1_628_182_800_000);
        assert_eq!(parse_date("garbage"), 0);
    }

    #[test]
    fn query_encoding_matches_okhttp() {
        assert_eq!(encode_query("love"), "love");
        assert_eq!(encode_query("a b"), "a%20b");
        assert_eq!(encode_query("ção"), "%C3%A7%C3%A3o");
    }

    #[test]
    fn latest_url_pages() {
        assert_eq!(HqDeSexo::latest_url(1), "https://www.hqdesexo.com/");
        assert_eq!(HqDeSexo::latest_url(3), "https://www.hqdesexo.com/3/");
    }
}
