#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod filters;
mod html;
mod markdown;
mod nextjs;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_time_ago;
use crate::filters::{RATING_OPTIONS, SearchState, filter_list};
use crate::html::{
    abs_url, doc_base_url, jsoup_text, merge_streamed_chunks, own_text, parse_selector,
};
use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://webnex.cc";
const SOURCE_ID: i64 = 319_678_837_350_572_744;

const PREF_RATING: &str = "pref_rating";
const PREF_CHAPTER_LIST: &str = "pref_chapter_list";
const PREF_PREFERRED_GROUPS: &str = "pref_preferred_groups";
const PREF_HIDDEN_GROUPS: &str = "pref_hidden_groups";

const ONE_PER_GROUP: &str = "group";
const ONE_PER_CHAPTER: &str = "chapter";

const QUERY_ENCODE_SET: &[char] = &[' ', '"', '\'', '<', '>', '#', '&', '=', '%'];

#[derive(Default)]
struct Prefs {
    rating: String,
    chapter_list: String,
    preferred_groups: String,
    hidden_groups: String,
}

impl Prefs {
    fn new() -> Self {
        Self {
            chapter_list: ONE_PER_GROUP.to_owned(),
            ..Self::default()
        }
    }

    fn one_per_chapter(&self) -> bool {
        self.chapter_list == ONE_PER_CHAPTER
    }

    fn groups(raw: &str) -> Vec<String> {
        raw.split(',')
            .map(str::trim)
            .filter(|group| !group.is_empty())
            .map(str::to_owned)
            .collect()
    }
}

pub struct Webnex {
    info: SourceInfo,
    net: Net,
    now: Clock,
    prefs: Mutex<Prefs>,
}

#[derive(Deserialize)]
struct TagsDto {
    genres: Vec<String>,
    tags: Vec<String>,
}

#[derive(Deserialize)]
struct ReaderDto {
    pages: Vec<String>,
}

#[derive(Deserialize)]
struct ReaderPropsDto {
    #[expect(
        dead_code,
        reason = "the site sends it; only pagesUrl is used by the port"
    )]
    series: SeriesRefDto,
    #[serde(rename = "pagesUrl")]
    pages_url: String,
}

#[derive(Deserialize)]
struct SeriesRefDto {
    #[expect(dead_code, reason = "only the manga page uses the href")]
    href: String,
}

struct Upload {
    chapter: SChapter,
    warning: bool,
}

impl Webnex {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Webnex".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Webnex ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            prefs: Mutex::new(Prefs::new()),
        }
    }

    fn rating(&self) -> String {
        self.prefs
            .lock()
            .map_or_else(|_| String::new(), |prefs| prefs.rating.clone())
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let merged = merge_streamed_chunks(&response.text());
        let doc = Html::parse_document(&merged);
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn get_cards(&self, url: &str, section: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let items = parse_selector(&format!("{section} li.card-item a.card-link"))?;
        let mut mangas = Vec::new();
        for element in doc.select(&items) {
            mangas.push(card(&base, element)?);
        }
        let next = parse_selector("a[aria-label=\"Next page\"]")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next).next().is_some(),
        })
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/manga/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/read/{}", chapter.url)
    }

    fn parse_details(doc: &Html, base: &Url, url: &str) -> Result<SManga, SourceError> {
        let missing = || SourceError::Other("missing series title".to_owned());
        let title_selector = parse_selector("h1.series-title")?;
        let title = doc
            .select(&title_selector)
            .next()
            .map(jsoup_text)
            .ok_or_else(missing)?;

        let cover_selector = parse_selector(".series-top-cover img")?;
        let thumbnail_url = doc
            .select(&cover_selector)
            .next()
            .map(|element| abs_url(base, element, "src"));

        let author_selector = parse_selector(".series-credits a[href*=\"author=\"]")?;
        let author = join_text(doc.select(&author_selector));
        let artist_selector = parse_selector(".series-credits a[href*=\"artist=\"]")?;
        let artist = join_text(doc.select(&artist_selector));

        let tags: TagsDto = nextjs::from_html(doc)
            .find(&|value| {
                value
                    .as_object()
                    .is_some_and(|map| map.contains_key("genres") && map.contains_key("tags"))
            })
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| SourceError::Other(error.to_string()))?
            .ok_or_else(missing)?;

        let badge_selector = parse_selector(
            ".series-badges a[href*=\"kind=\"], .series-badges a[href*=\"demographic=\"]",
        )?;
        let mut genre_texts: Vec<String> = doc
            .select(&badge_selector)
            .map(jsoup_text)
            .filter(|text| !text.is_empty())
            .collect();
        genre_texts.extend(tags.genres);
        genre_texts.extend(tags.tags);
        let genre = distinct(genre_texts).join(", ");
        let genre = if genre.is_empty() { None } else { Some(genre) };

        let dot_selector = parse_selector(".series-badges li")?;
        let dot = parse_selector(".dot")?;
        let status = doc
            .select(&dot_selector)
            .find(|element| element.select(&dot).next().is_some())
            .map(|element| jsoup_text(element).to_lowercase())
            .map_or(0, |text| match text.as_str() {
                "ongoing" => 1,
                "completed" => 2,
                "hiatus" => 6,
                "dropped" => 5,
                _ => 0,
            });

        let facts = badge_facts(doc)?;

        let mut description = MarkdownDescription::default();
        let score_selector = parse_selector(".cover-score strong")?;
        description.rating(
            doc.select(&score_selector)
                .next()
                .map(jsoup_text)
                .and_then(|text| text.parse::<f64>().ok()),
        );
        description.info(&facts);
        let paragraph_selector = parse_selector(".series-desc p")?;
        for paragraph in doc.select(&paragraph_selector) {
            description.description_html(Some(paragraph), base);
        }
        let alt_selector = parse_selector(".series-alt-name")?;
        let alt_titles: Vec<String> = doc
            .select(&alt_selector)
            .map(jsoup_text)
            .filter(|alt| *alt != title)
            .collect();
        description.alt_titles(&alt_titles);
        let tracker_selector = parse_selector(".tracker-row a")?;
        let links: Vec<(String, String)> = doc
            .select(&tracker_selector)
            .map(|element| {
                (
                    element.attr("title").unwrap_or_default().to_owned(),
                    abs_url(base, element, "href"),
                )
            })
            .collect();
        description.links(&links, "Links");

        Ok(SManga {
            url: url.to_owned(),
            title: Some(title),
            thumbnail_url,
            author,
            artist,
            description: description.build(),
            genre,
            status,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        })
    }

    fn parse_chapters(
        &self,
        doc: &Html,
        known_dates: &std::collections::HashMap<String, i64>,
    ) -> Result<Vec<SChapter>, SourceError> {
        let (hidden_groups, preferred_groups, one_per_chapter) = {
            let prefs = self
                .prefs
                .lock()
                .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))?;
            (
                Prefs::groups(&prefs.hidden_groups),
                Prefs::groups(&prefs.preferred_groups),
                prefs.one_per_chapter(),
            )
        };
        let rows =
            parse_selector("li.ch-row:not([aria-hidden=\"true\"]):not([style*=\"display:none\"])")?;
        let mut chapters = Vec::new();
        for row in doc.select(&rows) {
            let uploads = self.row_uploads(row, known_dates)?;
            let uploads: Vec<Upload> = uploads
                .into_iter()
                .filter(|upload| {
                    !hidden_groups.iter().any(|group| {
                        upload
                            .chapter
                            .scanlator
                            .as_deref()
                            .is_some_and(|scanlator| group.eq_ignore_ascii_case(scanlator))
                    })
                })
                .collect();
            if !one_per_chapter {
                chapters.extend(uploads.into_iter().map(|upload| upload.chapter));
                continue;
            }
            let preferred = preferred_groups.iter().find_map(|group| {
                uploads.iter().find(|upload| {
                    !upload.warning
                        && upload
                            .chapter
                            .scanlator
                            .as_deref()
                            .is_some_and(|scanlator| group.eq_ignore_ascii_case(scanlator))
                })
            });
            let chosen = preferred
                .or_else(|| uploads.iter().find(|upload| !upload.warning))
                .or_else(|| uploads.first());
            if let Some(upload) = chosen {
                chapters.push(upload.chapter.clone());
            }
        }
        Ok(chapters)
    }

    fn row_uploads(
        &self,
        row: ElementRef<'_>,
        known_dates: &std::collections::HashMap<String, i64>,
    ) -> Result<Vec<Upload>, SourceError> {
        let missing = || SourceError::Other("missing chapter row".to_owned());
        let link_selector = parse_selector("a.ch-link")?;
        let link = row.select(&link_selector).next().ok_or_else(missing)?;
        let number_selector = parse_selector(".ch-num")?;
        let number = link
            .select(&number_selector)
            .next()
            .map(own_text)
            .ok_or_else(missing)?;
        let name_selector = parse_selector(".ch-title")?;
        let chapter_name = link.select(&name_selector).next().map_or_else(
            || format!("Chapter {number}"),
            |title| format!("Chapter {number}: {}", jsoup_text(title)),
        );
        let chapter_number = number.parse::<f32>().ok();
        let source_selector = parse_selector(".ch-source, .ch-source-name")?;
        let time_selector = parse_selector("time.ch-time")?;
        let picked = SChapter {
            url: href_path(link, "href")?,
            name: chapter_name.clone(),
            chapter_number: chapter_number.unwrap_or(-1.0),
            scanlator: optional_text(&row, &source_selector),
            date_upload: row
                .select(&time_selector)
                .next()
                .and_then(|time| time.attr("datetime"))
                .map_or(0, parse_instant),
            memo: Map::new(),
            ..Default::default()
        };
        let mut uploads = vec![Upload {
            chapter: picked,
            warning: false,
        }];

        let item_selector = parse_selector(".ch-sources-menu a.ch-sources-item")?;
        let item_name_selector = parse_selector(".ch-sources-name")?;
        let item_time_selector = parse_selector(".ch-sources-time")?;
        let warning_selector = parse_selector(".dot-warn")?;
        for item in row.select(&item_selector) {
            let url = href_path(item, "href")?;
            let date_upload = known_dates
                .get(&url)
                .copied()
                .filter(|date| *date != 0)
                .or_else(|| {
                    item.select(&item_time_selector)
                        .next()
                        .map(jsoup_text)
                        .map(|text| parse_time_ago(&text, (self.now)()))
                })
                .unwrap_or(0);
            uploads.push(Upload {
                chapter: SChapter {
                    url,
                    name: chapter_name.clone(),
                    chapter_number: chapter_number.unwrap_or(-1.0),
                    scanlator: optional_text(&item, &item_name_selector),
                    date_upload,
                    memo: Map::new(),
                    ..Default::default()
                },
                warning: item.select(&warning_selector).next().is_some(),
            });
        }
        Ok(uploads)
    }

    fn reader_props(html: &str) -> Result<ReaderPropsDto, SourceError> {
        let doc = Html::parse_document(html);
        nextjs::from_html(&doc)
            .find(&|value| {
                value
                    .as_object()
                    .is_some_and(|map| map.contains_key("chapter") && map.contains_key("series"))
            })
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| SourceError::Other(error.to_string()))?
            .ok_or_else(|| SourceError::Other("missing reader props".to_owned()))
    }
}

fn badge_facts(doc: &Html) -> Result<Vec<Option<String>>, SourceError> {
    let dot = parse_selector(".dot")?;
    let kind = parse_selector("a[href*=\"kind=\"]")?;
    let demographic = parse_selector("a[href*=\"demographic=\"]")?;
    let badge = parse_selector(".series-badges > li")?;
    Ok(doc
        .select(&badge)
        .filter(|item| {
            item.select(&dot).next().is_none()
                && item.select(&kind).next().is_none()
                && item.select(&demographic).next().is_none()
        })
        .map(|item| Some(jsoup_text(item)))
        .collect())
}

fn join_text<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> Option<String> {
    let joined = elements
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

fn optional_text(element: &ElementRef<'_>, selector: &scraper::Selector) -> Option<String> {
    element
        .select(selector)
        .next()
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
}

fn distinct(items: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    items
        .into_iter()
        .filter(|item| seen.insert(item.clone()))
        .collect()
}

fn href_path(link: ElementRef<'_>, attr: &str) -> Result<String, SourceError> {
    let href = link
        .attr(attr)
        .ok_or_else(|| SourceError::Other("missing href".to_owned()))?;
    let parsed = Url::parse(href)
        .or_else(|_| Url::parse(&format!("{BASE_URL}{href}")))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    parsed
        .path_segments()
        .and_then(|mut segments| segments.nth(1))
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other("missing path segment".to_owned()))
}

fn parse_instant(raw: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(raw).map_or(0, |instant| instant.timestamp_millis())
}

fn card(base: &Url, element: ElementRef<'_>) -> Result<SManga, SourceError> {
    let href = abs_url(base, element, "href");
    let parsed = Url::parse(&href).map_err(|error| SourceError::Other(error.to_string()))?;
    let url = parsed
        .path_segments()
        .and_then(|mut segments| segments.nth(1))
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other("missing manga path".to_owned()))?;
    let title_selector = parse_selector(".card-title")?;
    let title = element
        .select(&title_selector)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
    let cover_selector = parse_selector("img.cover-img")?;
    let thumbnail_url = element
        .select(&cover_selector)
        .next()
        .map(|cover| abs_url(base, cover, "src"));
    let kind_selector = parse_selector(".card-kind")?;
    let genre = element
        .select(&kind_selector)
        .next()
        .map(jsoup_text)
        .filter(|text| !text.is_empty());
    Ok(SManga {
        url,
        title: Some(title),
        thumbnail_url,
        author: None,
        artist: None,
        description: None,
        genre,
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let ch = char::from(byte);
        if (0x20..0x7f).contains(&byte) && !QUERY_ENCODE_SET.contains(&ch) {
            out.push(ch);
        } else {
            out.push('%');
            let _formatted = write!(out, "{byte:02X}");
        }
    }
    out
}

fn append_param(url: &mut String, first: &mut bool, name: &str, value: &str) {
    url.push(if *first { '?' } else { '&' });
    *first = false;
    url.push_str(name);
    url.push('=');
    url.push_str(&encode_query(value));
}

fn browse_url(query: &str, params: &[(String, String)], page: i32) -> String {
    let mut url = format!("{BASE_URL}/browse");
    let mut first = true;
    if !query.trim().is_empty() {
        append_param(&mut url, &mut first, "q", query.trim());
    }
    for (name, value) in params {
        append_param(&mut url, &mut first, name, value);
    }
    if page > 1 {
        append_param(&mut url, &mut first, "page", &page.to_string());
    }
    url
}

fn preferences(prefs: &Prefs) -> Vec<Preference> {
    let rating_default = RATING_OPTIONS
        .iter()
        .position(|(_, value)| *value == prefs.rating)
        .unwrap_or(0);
    vec![
        Preference::ListPreference {
            key: Some(PREF_RATING.to_owned()),
            title: Some("Content rating".to_owned()),
            summary: Some(
                "Used for popular and search. The Content rating filter overrides it.\nCurrent: %s"
                    .to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(prefs.rating.clone()),
            default: Some(RATING_OPTIONS.get(rating_default).unwrap_or(&RATING_OPTIONS[0]).1.to_owned()),
            entries: RATING_OPTIONS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            entry_values: RATING_OPTIONS
                .iter()
                .map(|(_, value)| (*value).to_owned())
                .collect(),
        },
        Preference::ListPreference {
            key: Some(PREF_CHAPTER_LIST.to_owned()),
            title: Some("Chapter list".to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(prefs.chapter_list.clone()),
            default: Some(ONE_PER_GROUP.to_owned()),
            entries: vec![
                "One per group, like the site's list".to_owned(),
                "One per chapter, the site's Best source".to_owned(),
            ],
            entry_values: vec![ONE_PER_GROUP.to_owned(), ONE_PER_CHAPTER.to_owned()],
        },
        Preference::EditTextPreference {
            key: Some(PREF_PREFERRED_GROUPS.to_owned()),
            title: Some("Preferred groups".to_owned()),
            summary: Some(
                "Group names, comma-separated. One per chapter shows the first listed group that has an upload without the site's warning mark, otherwise the site's Best source"
                    .to_owned(),
            ),
            visible: true,
            enabled: prefs.one_per_chapter(),
            current_value: Some(prefs.preferred_groups.clone()),
            default: Some(String::new()),
            dialog_title: Some("Preferred groups".to_owned()),
            dialog_message: None,
            text: None,
        },
        Preference::EditTextPreference {
            key: Some(PREF_HIDDEN_GROUPS.to_owned()),
            title: Some("Hidden groups".to_owned()),
            summary: Some(
                "Group names, comma-separated. Their uploads are left out of the chapter list"
                    .to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(prefs.hidden_groups.clone()),
            default: Some(String::new()),
            dialog_title: Some("Hidden groups".to_owned()),
            dialog_message: None,
            text: None,
        },
    ]
}

#[async_trait]
impl Source for Webnex {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list(&self.rating()))
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let prefs = self
            .prefs
            .lock()
            .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))?;
        Ok(preferences(&prefs))
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        {
            let mut prefs = self
                .prefs
                .lock()
                .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))?;
            if let PrefValue::Text(text) = value {
                match position {
                    0 => prefs.rating = text,
                    1 => prefs.chapter_list = text,
                    2 => prefs.preferred_groups = text,
                    3 => prefs.hidden_groups = text,
                    _ => {}
                }
            }
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let state = SearchState::new(&self.rating());
        self.get_cards(&browse_url("", &state.params(), page), "")
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_cards(
            &format!("{BASE_URL}/?latest={page}"),
            "section.latest-section",
        )
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut state = SearchState::new(&self.rating());
        for change in filters {
            state.apply(change);
        }
        self.get_cards(&browse_url(query, &state.params(), page), "")
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let pagination = parse_selector(".pagination-page a[href$=\"#chapters\"]")?;
        let known_dates: std::collections::HashMap<String, i64> = chapters
            .iter()
            .map(|chapter| (chapter.url.clone(), chapter.date_upload))
            .collect();

        let (details, last_page, mut all_chapters) = {
            let (doc, base) = self.get_doc(&Self::manga_url(&manga)).await?;
            let details = Self::parse_details(&doc, &base, &manga.url)?;
            if !fetch_chapters {
                return Ok(MangaUpdate {
                    manga: details,
                    chapters,
                    related: None,
                });
            }
            let last_page = doc
                .select(&pagination)
                .filter_map(|element| jsoup_text(element).parse::<i32>().ok())
                .max()
                .unwrap_or(1);
            let parsed = self.parse_chapters(&doc, &known_dates)?;
            (details, last_page, parsed)
        };

        let manga_url = Url::parse(&Self::manga_url(&manga))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        for page in 2..=last_page {
            let mut url = manga_url.clone();
            url.query_pairs_mut().append_pair("page", &page.to_string());
            let (page_doc, _) = self.get_doc(url.as_str()).await?;
            all_chapters.extend(self.parse_chapters(&page_doc, &known_dates)?);
        }

        Ok(MangaUpdate {
            manga: details,
            chapters: all_chapters,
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
        let reader_url =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        let html = response.text();
        let props = Self::reader_props(&html)?;
        let pages_url = reader_url
            .join(&props.pages_url)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let reader = self
            .net
            .send(
                Request::get(pages_url.as_str())
                    .header("X-Requested-With", "XMLHttpRequest")
                    .header("Referer", reader_url.as_str()),
            )
            .await?
            .success()?;
        let reader: ReaderDto = serde_json::from_slice(&reader.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(reader
            .pages
            .iter()
            .enumerate()
            .filter_map(|(index, url)| {
                let image_url = reader_url.join(url).ok()?;
                Some(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url.to_string()),
                    music_key: None,
                })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browse_urls_append_the_query_then_the_filters() {
        let params = vec![("sort".to_owned(), "coverage".to_owned())];
        assert_eq!(
            browse_url("", &params, 1),
            "https://webnex.cc/browse?sort=coverage"
        );
        assert_eq!(
            browse_url("a b", &params, 2),
            "https://webnex.cc/browse?q=a%20b&sort=coverage&page=2"
        );
    }

    #[test]
    fn query_values_use_okhttp_encoding() {
        assert_eq!(encode_query("a b"), "a%20b");
        assert_eq!(encode_query("Boys' Love"), "Boys%27%20Love");
        assert_eq!(encode_query("x&y=z"), "x%26y%3Dz");
    }
}
