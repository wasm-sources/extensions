mod date;
mod markdown;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;
use url::form_urlencoded;

use crate::date::parse_date;
use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const NAME: &str = "Niadd";
const PAGES_NOT_FOUND: &str = "Chapter pages not found on the site";

const SORTS: &[&str] = &["updated", "views", "rating"];
const COMPLETED: &[&str] = &["", "YES", "NO"];
const ONGOING_STATUSES: &[&str] = &[
    "ongoing",
    "en marcha",
    "em progresso",
    "in corso",
    "laufend",
    "en cours",
    "постоянный",
];
const COMPLETED_STATUSES: &[&str] = &[
    "completed",
    "terminado",
    "concluído",
    "completato",
    "abgeschlossen",
    "complété",
    "завершенный",
];

const LANGS: &[(&str, &str, i64, &str); 7] = &[
    (
        "de",
        "https://de.niadd.com",
        3_358_885_026_101_433_827,
        "Tippe auf „Zurücksetzen“, um die Filter zu laden",
    ),
    (
        "en",
        "https://www.niadd.com",
        6_237_269_852_978_906_906,
        "Tap 'Reset' to load filters",
    ),
    (
        "es",
        "https://es.niadd.com",
        1_369_970_040_009_723_082,
        "Pulse 'Restablecer' para cargar los filtros",
    ),
    (
        "fr",
        "https://fr.niadd.com",
        2_892_666_872_128_744_723,
        "Tap 'Reset' to load filters",
    ),
    (
        "it",
        "https://it.niadd.com",
        8_223_107_200_339_513_324,
        "Tap 'Reset' to load filters",
    ),
    (
        "pt-BR",
        "https://br.niadd.com",
        7_623_485_147_777_438_032,
        "Toque em 'Redefinir' para carregar os filtros",
    ),
    (
        "ru",
        "https://ru.niadd.com",
        1_044_418_267_385_230_402,
        "Нажмите «Сбросить», чтобы загрузить фильтры",
    ),
];

static JUMP_URL_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"document\.location\s*=\s*'([^']+)'").ok());
static ALL_IMGS_URL_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?s)all_imgs_url\s*:\s*\[([\s\S]*?)\]").ok());
static IMAGE_URL_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#""(https?://[^"]+)""#).ok());

pub struct Niadd {
    info: SourceInfo,
    base: &'static str,
    filter_hint: &'static str,
    net: Net,
    now: Clock,
    jump_urls: Mutex<HashMap<bool, Option<String>>>,
    refreshed_urls: Mutex<HashMap<String, Vec<String>>>,
}

impl Niadd {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        let (lang, base, id, filter_hint) = LANGS
            .iter()
            .find(|(code, _, _, _)| *code == lang)
            .copied()
            .unwrap_or(LANGS[1]);
        Self {
            info: SourceInfo {
                id,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(base.to_owned()),
                home_url: Some(base.to_owned()),
            },
            base,
            filter_hint,
            net,
            now,
            jump_urls: Mutex::new(HashMap::new()),
            refreshed_urls: Mutex::new(HashMap::new()),
        }
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.base, manga.url)
    }

    fn request_url(&self, path: &str) -> Result<String, SourceError> {
        Url::parse(&format!("{}{path}", self.base))
            .map(Into::into)
            .map_err(|error| SourceError::Other(format!("invalid url {path}: {error}")))
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.base, chapter.url)
    }

    async fn fetch_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    async fn fetch_text(&self, url: String) -> Result<String, SourceError> {
        Ok(self.net.send(Request::get(url)).await?.success()?.text())
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn manga_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.fetch_doc(url).await?;
        parse_manga_list(&doc, &base)
    }

    async fn details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let (doc, base) = self.fetch_doc(self.request_url(&manga.url)?).await?;
        let mut details = parse_details(&doc, &base)?;
        manga.url.clone_into(&mut details.url);
        Ok(details)
    }

    async fn chapters(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let manga_url = self.manga_url(manga);
        let chapters_url = format!(
            "{}/chapters.html",
            manga_url.strip_suffix(".html").unwrap_or(&manga_url)
        );
        let chapters_url = Url::parse(&chapters_url)
            .map(Into::into)
            .map_err(|error| SourceError::Other(format!("invalid url {chapters_url}: {error}")))?;
        let (doc, base) = self.fetch_doc(chapters_url).await?;
        let is_original = manga.url.starts_with("/original/");
        parse_chapters(&doc, &base, is_original, (self.now)())
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(self.base)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let host = url
            .host_str()
            .unwrap_or_default()
            .trim_start_matches("www.");
        let base_host = base
            .host_str()
            .unwrap_or_default()
            .trim_start_matches("www.");
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if host != base_host
            || segments.len() != 2
            || !matches!(
                *segments.first().ok_or(SourceError::NotFound)?,
                "manga" | "original"
            )
            || segments
                .get(1)
                .ok_or(SourceError::NotFound)?
                .strip_suffix(".html")
                .is_none()
        {
            return Ok(None);
        }
        let mut clean = url.clone();
        clean.set_query(None);
        clean.set_fragment(None);
        let manga = SManga {
            url: clean.path().to_owned(),
            ..SManga::default()
        };
        Ok(Some(self.details(&manga).await?))
    }

    async fn image_urls(
        &self,
        chapter_url: &str,
        is_original: bool,
    ) -> Result<Vec<String>, SourceError> {
        let parsed = Url::parse(chapter_url)
            .map_err(|error| SourceError::Other(format!("invalid chapter url: {error}")))?;
        let chapter_id = parsed
            .path_segments()
            .and_then(|mut segments| segments.nth(2))
            .map(|segment| segment.trim_end_matches(".html").to_owned())
            .ok_or_else(|| SourceError::Other("invalid chapter url".to_owned()))?;
        let jump_url = self.reader_jump_url(is_original).await?;
        let result = match jump_url {
            None => self.site_reader_image_urls(&parsed, &chapter_id).await,
            Some(jump_url) => self.jump_reader_image_urls(&jump_url, &chapter_id).await,
        };
        if result.is_err()
            && let Ok(mut jump_urls) = self.jump_urls.lock()
        {
            jump_urls.remove(&is_original);
        }
        result
    }

    async fn site_reader_image_urls(
        &self,
        chapter_url: &Url,
        chapter_id: &str,
    ) -> Result<Vec<String>, SourceError> {
        let series = chapter_url
            .path_segments()
            .and_then(|mut segments| segments.nth(1))
            .map(str::to_owned)
            .ok_or_else(|| SourceError::Other("invalid chapter url".to_owned()))?;
        let view_url = |view: usize| -> Result<String, SourceError> {
            let raw = format!("{}/chapter/{series}/{chapter_id}-10-{view}.html", self.base);
            Url::parse(&raw)
                .map(Into::into)
                .map_err(|error| SourceError::Other(format!("invalid url {raw}: {error}")))
        };
        let marker = format!("/{chapter_id}-10-");
        let (views, mut urls) = {
            let (first_view, first_base) = self.fetch_doc(view_url(1)?).await?;
            let option_selector = selector("option")?;
            let views = first_view
                .select(&option_selector)
                .filter(|option| {
                    option
                        .attr("value")
                        .is_some_and(|value| value.contains(&marker))
                })
                .count();
            (views, collect_images(&first_view, &first_base)?)
        };
        for view in 2..=views {
            let images = {
                let (view_doc, view_base) = self.fetch_doc(view_url(view)?).await?;
                collect_images(&view_doc, &view_base)?
            };
            urls.extend(images);
        }
        Ok(urls)
    }

    async fn jump_reader_image_urls(
        &self,
        jump_url: &str,
        chapter_id: &str,
    ) -> Result<Vec<String>, SourceError> {
        let url = with_chapter_id(jump_url, chapter_id)?;
        let html = self.fetch_text(url).await?;
        let Some(regex) = ALL_IMGS_URL_RE.as_ref() else {
            return Err(SourceError::Other(PAGES_NOT_FOUND.to_owned()));
        };
        let list = regex
            .captures(&html)
            .and_then(|captures| captures.get(1))
            .map(|found| found.as_str().to_owned())
            .ok_or_else(|| SourceError::Other(PAGES_NOT_FOUND.to_owned()))?;
        let image_regex = IMAGE_URL_RE
            .as_ref()
            .ok_or_else(|| SourceError::Other(PAGES_NOT_FOUND.to_owned()))?;
        Ok(image_regex
            .captures_iter(&list)
            .filter_map(|captures| captures.get(1).map(|found| found.as_str().to_owned()))
            .collect())
    }

    async fn reader_jump_url(&self, is_original: bool) -> Result<Option<String>, SourceError> {
        if let Ok(jump_urls) = self.jump_urls.lock()
            && let Some(cached) = jump_urls.get(&is_original)
        {
            return Ok(cached.clone());
        }
        let list_url = if is_original {
            format!("{}/category/original/", self.base)
        } else {
            format!("{}/list/New-Update.html", self.base)
        };
        let entry_url = {
            let (list_doc, list_base) = self.fetch_doc(list_url).await?;
            let entry = parse_manga_list(&list_doc, &list_base)?
                .mangas
                .first()
                .map(|manga| format!("{}{}", self.base, manga.url))
                .ok_or_else(|| SourceError::Other("no entries in the list".to_owned()))?;
            Url::parse(&entry)
                .map(Into::into)
                .map_err(|error| SourceError::Other(format!("invalid url {entry}: {error}")))?
        };
        let redirect = {
            let (entry_doc, entry_base) = self.fetch_doc(entry_url).await?;
            entry_doc
                .select(&selector(r#"a[href*="/go/rds/"]"#)?)
                .next()
                .map(|anchor| abs_url(&entry_base, anchor, "href"))
                .filter(|url| !url.is_empty())
        };
        let jump_url = match redirect {
            None => None,
            Some(redirect) => {
                let script = self.fetch_text(redirect).await?;
                let found = JUMP_URL_RE
                    .as_ref()
                    .and_then(|regex| regex.captures(&script))
                    .and_then(|captures| captures.get(1))
                    .map(|found| found.as_str().to_owned())
                    .ok_or_else(|| SourceError::Other(PAGES_NOT_FOUND.to_owned()))?;
                Some(
                    Url::parse(&found)
                        .map_err(|error| SourceError::Other(error.to_string()))?
                        .to_string(),
                )
            }
        };
        if let Ok(mut jump_urls) = self.jump_urls.lock() {
            jump_urls.insert(is_original, jump_url.clone());
        }
        Ok(jump_url)
    }

    async fn refreshed_image_url(
        &self,
        chapter_url: &str,
        is_original: bool,
        index: usize,
        expired_url: &str,
    ) -> Result<String, SourceError> {
        let cached = self
            .refreshed_urls
            .lock()
            .ok()
            .and_then(|urls| urls.get(chapter_url).cloned());
        let urls = match cached {
            Some(urls) if !urls.iter().any(|url| url == expired_url) => urls,
            _ => {
                let urls = self.image_urls(chapter_url, is_original).await?;
                if let Ok(mut cache) = self.refreshed_urls.lock() {
                    cache.insert(chapter_url.to_owned(), urls.clone());
                }
                urls
            }
        };
        urls.get(index)
            .cloned()
            .ok_or_else(|| SourceError::Other(PAGES_NOT_FOUND.to_owned()))
    }
}

#[async_trait]
impl Source for Niadd {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Type".to_owned(),
                values: vec!["Manga".to_owned(), "Original".to_owned()],
                default: 0,
            },
            Filter::Select {
                name: "Sort (Original)".to_owned(),
                values: vec![
                    "Updated".to_owned(),
                    "Views".to_owned(),
                    "Rating".to_owned(),
                ],
                default: 0,
            },
            Filter::Header {
                name: "Original: only with an empty search, the filters below don't apply"
                    .to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Text {
                name: "Author".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "Artist".to_owned(),
                default: String::new(),
            },
            Filter::Select {
                name: "Completed".to_owned(),
                values: vec!["Either".to_owned(), "Yes".to_owned(), "No".to_owned()],
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: self.filter_hint.to_owned(),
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(format!("{}/list/Hot-Manga.html", self.base))
            .await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(format!("{}/list/New-Update.html", self.base))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return Ok(MangasPage {
                mangas: self.manga_by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        if query.trim().is_empty() && select_state(filters, 0) == Some(1) {
            let sort = SORTS
                .get(selected_state(filters, 1))
                .copied()
                .unwrap_or_default();
            return self
                .manga_list(format!(
                    "{}/category/original_{page}.html?sort={sort}",
                    self.base
                ))
                .await;
        }
        let name = encode(query);
        let author = encode(&text_state(filters, 4));
        let artist = encode(&text_state(filters, 5));
        let completed = COMPLETED
            .get(selected_state(filters, 6))
            .copied()
            .unwrap_or_default();
        self.manga_list(format!(
            "{}/search/?name={name}&author={author}&artist={artist}&completed_series={completed}&rate_star=0&released=0&category_id=&out_category_id=&page={page}.html",
            self.base
        ))
        .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut updated = if fetch_details {
            self.details(&manga).await?
        } else {
            manga.clone()
        };
        updated.initialized = true;
        let updated_chapters = if fetch_chapters {
            self.chapters(&manga).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| self.manga_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = self.chapter_url(chapter);
        let is_original = chapter
            .memo
            .get("original")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let urls = self.image_urls(&chapter_url, is_original).await?;
        Ok(urls
            .iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{url}#{chapter_url}|{is_original}|{index}")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let raw = self.image_url(page).await?;
        let mut url = strip_fragment(&raw);
        let fragment = parse_fragment(&raw);
        let mut response = self.net.send(Request::get(url.clone())).await?;
        if let Some((chapter_url, is_original, index)) = fragment {
            for _ in 0..2 {
                if response.code != 410 {
                    break;
                }
                url = self
                    .refreshed_image_url(&chapter_url, is_original, index, &url)
                    .await?;
                response = self.net.send(Request::get(url.clone())).await?;
            }
        }
        let fetched = response.success()?.into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn text_of(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn text_or_null(element: ElementRef<'_>) -> Option<String> {
    let text = text_of(element);
    (!text.is_empty()).then_some(text)
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(child) if child.name() == "br" => Some(" "),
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

fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    element
        .attr(attribute)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| base.join(value).ok())
        .map_or_default(|url| url.to_string())
}

fn path_only(url: &str) -> String {
    Url::parse(url).map_or_else(
        |_| url.to_owned(),
        |parsed| {
            percent_encoding::percent_decode_str(parsed.path())
                .decode_utf8_lossy()
                .into_owned()
        },
    )
}

fn encode(value: &str) -> String {
    form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

fn select_state(filters: &[FilterChange], position: i32) -> Option<i32> {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
}

fn selected_state(filters: &[FilterChange], position: i32) -> usize {
    select_state(filters, position)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or_default()
}

fn text_state(filters: &[FilterChange], position: i32) -> String {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.text_state.clone())
        .unwrap_or_default()
}

fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_selector = selector("div.manga-item")?;
    let mut mangas = Vec::new();
    for element in doc.select(&item_selector) {
        if let Some(manga) = manga_from_element(element, base)? {
            mangas.push(manga);
        }
    }
    let has_next_page = doc.select(&selector("a.next")?).next().is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn manga_from_element(element: ElementRef<'_>, base: &Url) -> Result<Option<SManga>, SourceError> {
    let name = element
        .select(&selector("div.manga-name")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga name".to_owned()))?;
    let Some(title) = text_or_null(name) else {
        return Ok(None);
    };
    let anchor = element
        .select(&selector("a")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
    let thumbnail = element
        .select(&selector("div.manga-img img")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    Ok(Some(SManga {
        url: path_only(&abs_url(base, anchor, "href")),
        title: Some(title),
        thumbnail_url: thumbnail,
        ..SManga::default()
    }))
}

fn join_texts<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> Option<String> {
    let texts: Vec<String> = elements
        .map(text_of)
        .filter(|text| !text.is_empty())
        .collect();
    (!texts.is_empty()).then(|| texts.join(", "))
}

fn parse_status(doc: &Html) -> Result<i32, SourceError> {
    let Some(status) = doc.select(&selector("span.book-status")?).next() else {
        return Ok(0);
    };
    let mut text = text_of(status).to_lowercase();
    if text.starts_with('(') && text.ends_with(')') && text.len() >= 2 {
        text = text[1..text.len() - 1].to_owned();
    }
    if ONGOING_STATUSES.contains(&text.as_str()) {
        Ok(1)
    } else if COMPLETED_STATUSES.contains(&text.as_str()) {
        Ok(2)
    } else {
        Ok(0)
    }
}

fn released_cell(doc: &Html) -> Result<Option<ElementRef<'_>>, SourceError> {
    let cell_selector = selector("div.bookside-general-cell")?;
    let date_selector = selector("[itemprop=datePublished]")?;
    Ok(doc
        .select(&cell_selector)
        .find(|cell| cell.select(&date_selector).next().is_some()))
}

fn synopsis(doc: &Html) -> Result<Option<ElementRef<'_>>, SourceError> {
    let section_selector = selector("section.detail-synopsis")?;
    let anchor_selector = selector("a")?;
    Ok(doc.select(&section_selector).find(|section| {
        section.select(&anchor_selector).next().is_none() && !own_text(*section).trim().is_empty()
    }))
}

fn alt_cell(doc: &Html) -> Result<Option<ElementRef<'_>>, SourceError> {
    let cell_selector = selector("div.bookside-general-cell")?;
    let anchor_selector = selector("a, [itemprop]")?;
    Ok(doc
        .select(&cell_selector)
        .find(|cell| cell.select(&anchor_selector).next().is_none()))
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = doc
        .select(&selector("h1.book-headline-name")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let info = doc.select(&selector("div.bookside-bookinfo")?).next();
    let author = match info {
        Some(info) => join_texts(info.select(&selector(r#"a[href*="author="]"#)?)),
        None => None,
    };
    let artist = match info {
        Some(info) => join_texts(info.select(&selector(r#"a[href*="artist="]"#)?)),
        None => None,
    };
    let genre = join_texts(doc.select(&selector("div.bookside-general-cell [itemprop=genre]")?));
    let rating = doc
        .select(&selector("div.bookside-big-rate")?)
        .next()
        .map(text_of)
        .and_then(|text| text.parse::<f64>().ok());
    let votes = doc
        .select(&selector("div.bookside-rate-vote span")?)
        .next()
        .map(text_of)
        .and_then(|text| text.parse::<i64>().ok());
    let released = released_cell(doc)?;
    let span_selector = selector("span")?;
    let date_selector = selector("[itemprop=datePublished]")?;
    let label = released
        .and_then(|cell| cell.select(&span_selector).next())
        .map(text_of)
        .map_or_default(|text| text.strip_suffix(':').unwrap_or(&text).to_owned());
    let released_value = released
        .and_then(|cell| cell.select(&date_selector).next())
        .map(text_of);
    let alt_titles: Vec<String> = alt_cell(doc)?
        .map_or_default(|cell| own_text(cell).split(';').map(str::to_owned).collect());
    let thumbnail = doc
        .select(&selector("div.bookside-img img")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    let mut description = MarkdownDescription::default();
    description.rating(rating, 5, votes);
    description.field(&label, released_value.as_deref());
    description.description(synopsis(doc)?, base);
    description.alt_titles(&alt_titles);
    let description = description.build();
    Ok(SManga {
        url: String::new(),
        title: Some(text_of(title)),
        artist,
        author,
        description,
        alt_titles,
        rating: rating.and_then(|score| {
            ext_common::metadata::rating_from_scale(
                score,
                5.0,
                votes.and_then(|v| i32::try_from(v).ok()),
            )
        }),
        extra_info: released_value
            .map(|value| ext_common::api::ExtraInfo { label, value })
            .into_iter()
            .collect(),
        genres: genre
            .as_deref()
            .unwrap_or_default()
            .split(", ")
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        genre,
        status: parse_status(doc)?,
        thumbnail_url: thumbnail,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn parse_chapters(
    doc: &Html,
    base: &Url,
    is_original: bool,
    now_ms: i64,
) -> Result<Vec<SChapter>, SourceError> {
    if doc.select(&selector("ul.chapter-list")?).next().is_none() {
        return Err(SourceError::Other("missing chapter list".to_owned()));
    }
    let link_selector = selector(r#"ul.chapter-list a.hover-underline[href*="/chapter/"]"#)?;
    let mut chapters = Vec::new();
    for element in doc.select(&link_selector) {
        let name = element
            .select(&selector("span.chp-title")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter title".to_owned()))?;
        let date = element
            .select(&selector("span.chp-time")?)
            .next()
            .map(text_of);
        let mut memo = Map::new();
        if is_original {
            memo.insert("original".to_owned(), Value::Bool(true));
        }
        chapters.push(SChapter {
            url: path_only(&abs_url(base, element, "href")),
            name: text_of(name),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: parse_date(date.as_deref(), now_ms),
            memo,
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn with_chapter_id(jump_url: &str, chapter_id: &str) -> Result<String, SourceError> {
    let mut url = Url::parse(jump_url)
        .map_err(|error| SourceError::Other(format!("invalid jump url: {error}")))?;
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| key != "cid")
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    url.set_query(None);
    {
        let mut query = url.query_pairs_mut();
        for (key, value) in &pairs {
            query.append_pair(key, value);
        }
        query.append_pair("cid", chapter_id);
    }
    Ok(url.to_string())
}

fn collect_images(doc: &Html, base: &Url) -> Result<Vec<String>, SourceError> {
    let images: Vec<String> = doc
        .select(&selector("img.manga_pic")?)
        .map(|image| abs_url(base, image, "src"))
        .collect();
    if images.is_empty() {
        return Err(SourceError::Other(PAGES_NOT_FOUND.to_owned()));
    }
    Ok(images)
}

fn strip_fragment(url: &str) -> String {
    url.split_once('#')
        .map_or_else(|| url.to_owned(), |(without, _)| without.to_owned())
}

fn parse_fragment(url: &str) -> Option<(String, bool, usize)> {
    let (_, fragment) = url.split_once('#')?;
    let parts: Vec<&str> = fragment.split('|').collect();
    let [chapter_url, is_original, index] = parts.as_slice() else {
        return None;
    };
    Some((
        (*chapter_url).to_owned(),
        is_original.eq_ignore_ascii_case("true"),
        index.parse::<usize>().ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_ids_land_at_the_end_of_the_jump_url() {
        let url = with_chapter_id(
            "https://2182889.wereviewaitools.com/go/jump/?type=enniadd&cid=160684&utm_source=google&utm_medium=organic",
            "11436151",
        )
        .unwrap();
        assert_eq!(
            url,
            "https://2182889.wereviewaitools.com/go/jump/?type=enniadd&utm_source=google&utm_medium=organic&cid=11436151"
        );
    }

    #[test]
    fn page_fragments_carry_the_refresh_material() {
        assert_eq!(
            parse_fragment("https://img/x.jpg?exp=1#https://a/chapter/b/2/|false|3"),
            Some(("https://a/chapter/b/2/".to_owned(), false, 3))
        );
        assert_eq!(parse_fragment("https://img/x.jpg"), None);
    }

    #[test]
    fn selects_read_the_filter_changes() {
        let changes = [FilterChange {
            position: 6,
            select_state: Some(2),
            ..FilterChange::default()
        }];
        assert_eq!(selected_state(&changes, 6), 2);
        assert_eq!(selected_state(&changes, 0), 0);
        assert_eq!(*COMPLETED.get(2).unwrap(), "NO");
    }

    #[test]
    fn infos_use_the_site_hosts() {
        let en = Niadd::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(en.info().base_url.as_deref(), Some("https://www.niadd.com"));
        assert_eq!(en.info().display_name, "Niadd (EN)");
        let br = Niadd::new("pt-BR", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(br.info().base_url.as_deref(), Some("https://br.niadd.com"));
        assert_eq!(br.info().id, 7_623_485_147_777_438_032);
    }
}
