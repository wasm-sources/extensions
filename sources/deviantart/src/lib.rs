mod date;
mod html;
mod rss;
mod state;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::{parse_iso_offset, parse_rfc1123};
use crate::html::{
    abs_url, encode_query_component, first_named, jsoup_text, parse_selector, strip_domain,
    whole_text,
};
use crate::state::{
    DeviationState, InitialState, StateContent, StateEntities, script_json, unescape_json_string,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.deviantart.com";
const BACKEND_BASE_URL: &str = "https://backend.deviantart.com";
const DESCRIPTION_GUIDE: &str = "Click tag to show artist's gallery";
const SEARCH_FORMAT_MSG: &str = "Browse user's gallery by searching for `gallery:{username}` or `gallery:{username}/{folderId}`\nOr search for an artist's individual arts with `by:{username}`";
const CATALOG_FORMAT_MSG: &str = "Show Popular with:";
const CATALOG_SEARCH_QUERY: &str = "search query of: ";
const PREF_ARTIST_IN_TITLE: &str = "artistInTitlePref";
const PREF_ART_ID: &str = "includeArtIdAsChapterNamePref";
const PREF_CATALOG_QUERY: &str = "catalog_search_query_pref";
const ARTIST_IN_TITLE_ALWAYS: &str = "ALWAYS";
const ARTIST_IN_TITLE_ONLY_ALL: &str = "ONLY_ALL_GALLERIES";
const DEFAULT_ARTIST_IN_TITLE: &str = ARTIST_IN_TITLE_ALWAYS;
const PAGE_SIZE: i32 = 60;

static GALLERY_QUERY_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^gallery:([a-zA-Z0-9_-]+)(?:/(\d+))?$").ok());
static ART_LINK_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(.+/art/[^/?#]+)").ok());
static INITIAL_STATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"window\.__INITIAL_STATE__ = JSON\.parse\(("\{.+?\}")\);"#).ok());

struct Prefs {
    artist_in_title: String,
    include_art_id: bool,
    catalog_search_query: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            artist_in_title: DEFAULT_ARTIST_IN_TITLE.to_owned(),
            include_art_id: false,
            catalog_search_query: String::new(),
        }
    }
}

pub struct Deviantart {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    prefs: Mutex<Prefs>,
}

fn substring_after_last<'a>(haystack: &'a str, needle: &str) -> &'a str {
    haystack
        .rsplit_once(needle)
        .map_or(haystack, |(_, tail)| tail)
}

fn substring_before_last<'a>(haystack: &'a str, needle: &str) -> &'a str {
    haystack
        .rsplit_once(needle)
        .map_or(haystack, |(head, _)| head)
}

fn art_title(name: &str, id: &str, include_art_id: bool) -> String {
    if include_art_id {
        format!("{name} [{id}]")
    } else {
        name.to_owned()
    }
}

impl Deviantart {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 5_211_324_870_873_630_158,
                name: "DeviantArt".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("DeviantArt ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            prefs: Mutex::new(Prefs::default()),
        }
    }

    fn prefs(&self) -> Result<std::sync::MutexGuard<'_, Prefs>, SourceError> {
        self.prefs
            .lock()
            .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))
    }

    fn artist_in_title(&self) -> String {
        self.prefs.lock().map_or_else(
            |_| DEFAULT_ARTIST_IN_TITLE.to_owned(),
            |prefs| prefs.artist_in_title.clone(),
        )
    }

    fn include_art_id(&self) -> bool {
        self.prefs.lock().is_ok_and(|prefs| prefs.include_art_id)
    }

    fn catalog_search_query(&self) -> String {
        self.prefs.lock().map_or_else(
            |_| String::new(),
            |prefs| prefs.catalog_search_query.clone(),
        )
    }

    fn query_url(page: i32) -> String {
        let mut url = format!("{BACKEND_BASE_URL}/rss.xml?type=deviation");
        if page > 1 {
            let _formatted = write!(url, "&offset={}", (page - 1) * PAGE_SIZE);
        }
        url
    }

    async fn fetch_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((doc, base))
    }

    fn mangas_from_feed(feed: &rss::Feed, include_art_id: bool) -> MangasPage {
        let mangas = feed
            .items
            .iter()
            .map(|item| {
                let id = substring_after_last(
                    substring_after_last(item.link.trim_end_matches('/'), "/"),
                    "-",
                );
                let genre = item
                    .credit
                    .as_ref()
                    .map(|name| format!("gallery:{name}, by:{name}"));
                SManga {
                    url: strip_domain(&item.link),
                    title: Some(art_title(&item.title, id, include_art_id)),
                    thumbnail_url: item.image.clone(),
                    author: item.credit.clone(),
                    description: Some(DESCRIPTION_GUIDE.to_owned()),
                    genre,
                    status: 0,
                    update_strategy: UpdateStrategy::OnlyFetchOnce,
                    ..SManga::default()
                }
            })
            .collect();
        MangasPage {
            mangas,
            has_next_page: feed.next.is_some(),
        }
    }

    async fn fetch_feed(&self, url: &str) -> Result<rss::Feed, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(rss::parse(&response.text(), &base))
    }

    fn parse_gallery_details(&self, doc: &Html, base: &Url, link: &str) -> SManga {
        let content = parse_selector("#content")
            .ok()
            .and_then(|selector| doc.select(&selector).next());
        let title = doc_title(doc);
        let is_all_gallery = Url::parse(link)
            .ok()
            .and_then(|url| {
                url.path_segments()
                    .and_then(|mut segments| segments.nth(2).map(str::to_owned))
            })
            .is_some_and(|folder| folder == "all");
        let artist_name =
            substring_after_last(title.strip_suffix("'s Gallery").unwrap_or(&title), " by ")
                .trim()
                .to_owned();
        let artist_name = (!artist_name.is_empty()).then_some(artist_name);
        let gallery_name = if is_all_gallery {
            "All".to_owned()
        } else {
            substring_before_last(&title, " by ").to_owned()
        };
        let artist_in_title = self.artist_in_title();
        let artist_in_title = artist_in_title == ARTIST_IN_TITLE_ALWAYS
            || (artist_in_title == ARTIST_IN_TITLE_ONLY_ALL && is_all_gallery);

        let mut description = Vec::new();
        if let Some(journal) = content.and_then(|content| {
            parse_selector(".legacy-journal")
                .ok()
                .and_then(|selector| content.select(&selector).next())
        }) {
            description.push(whole_text(journal));
        }
        description.push(DESCRIPTION_GUIDE.to_owned());

        let thumbnail_url = content
            .and_then(|content| {
                parse_selector("img[property=contentUrl]")
                    .ok()
                    .and_then(|selector| content.select(&selector).next())
                    .and_then(|el| image_attr(base, el))
            })
            .or_else(|| {
                parse_selector("#background-container + div a[data-icon]")
                    .ok()
                    .and_then(|selector| doc.select(&selector).next())
                    .map(|el| abs_url(base, el, "data-icon"))
            });

        let genre = artist_name
            .as_ref()
            .map(|name| format!("gallery:{name}, by:{name}"));
        let title = match (&artist_name, artist_in_title) {
            (Some(artist), true) => format!("{artist} - {gallery_name}"),
            _ => gallery_name,
        };
        SManga {
            url: strip_domain(link),
            title: Some(title),
            thumbnail_url,
            author: artist_name,
            description: Some(description.join("\n\n")),
            genre,
            status: 1,
            ..SManga::default()
        }
    }

    fn parse_art_details(&self, doc: &Html, base: &Url) -> SManga {
        let mut manga = SManga {
            status: 2,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            description: Some(DESCRIPTION_GUIDE.to_owned()),
            initialized: true,
            ..SManga::default()
        };
        manga.thumbnail_url = parse_selector("img[property=contentUrl]")
            .ok()
            .and_then(|selector| doc.select(&selector).next())
            .and_then(|el| image_attr(base, el));
        let canonical = parse_selector("link[rel=canonical]")
            .ok()
            .and_then(|selector| doc.select(&selector).next())
            .map(|el| abs_url(base, el, "href"))
            .filter(|href| !href.is_empty());
        let location = base.as_str();
        let link = canonical
            .or_else(|| {
                ART_LINK_RE
                    .as_ref()
                    .and_then(|regex| regex.captures(location))
                    .and_then(|caps| caps.get(1).map(|found| found.as_str().to_owned()))
            })
            .unwrap_or_else(|| location.to_owned());
        manga.url = strip_domain(&link);
        let deviation_id = substring_after_last(&link, "-").to_owned();
        let page_title = doc_title(doc);
        manga.title = Some(art_title(
            substring_before_last(&page_title, " by "),
            &deviation_id,
            self.include_art_id(),
        ));

        if let Some(state) = INITIAL_STATE_RE
            .as_ref()
            .and_then(|regex| script_json(doc, regex))
            .and_then(|value| serde_json::from_value::<StateContent>(value).ok())
        {
            self.apply_art_state(&mut manga, &state.entities, &deviation_id);
        }
        manga
    }

    fn apply_art_state(&self, manga: &mut SManga, entities: &StateEntities, deviation_id: &str) {
        let Some(value) = entities.deviation.get(deviation_id) else {
            return;
        };
        let Ok(deviation) = serde_json::from_value::<DeviationState>(value.clone()) else {
            return;
        };
        let author = entities
            .user
            .get(&deviation.author.to_string())
            .and_then(|value| serde_json::from_value::<crate::state::Author>(value.clone()).ok())
            .map(|author| author.username);
        manga.url = strip_domain(&deviation.url);
        manga.title = Some(art_title(
            &deviation.title,
            deviation_id,
            self.include_art_id(),
        ));
        if let Some(cover) = deviation.media.cover_url() {
            manga.thumbnail_url = Some(cover);
        }
        if let Some(author) = author {
            manga.genre = Some(format!("gallery:{author}, by:{author}"));
            manga.author = Some(author);
        }
        if deviation.is_video {
            let video_link = deviation
                .media
                .video_url()
                .map(|url| format!("[Direct video link]({url})"))
                .or_else(|| {
                    deviation
                        .is_mature
                        .then(|| "[Log in via WebView to see this video link]".to_owned())
                });
            if let Some(video_link) = video_link {
                manga.description = Some(format!("{video_link}\n\n{DESCRIPTION_GUIDE}"));
            }
        }
    }

    fn deviation_state(doc: &Html, deviation_id: &str) -> Option<DeviationState> {
        let state = INITIAL_STATE_RE
            .as_ref()
            .and_then(|regex| script_json(doc, regex))
            .and_then(|value| serde_json::from_value::<StateContent>(value).ok())?;
        let value = state.entities.deviation.get(deviation_id)?;
        serde_json::from_value::<DeviationState>(value.clone()).ok()
    }

    fn parse_art_chapter_list(doc: &Html, link: &str) -> Vec<SChapter> {
        let time = published_time(doc);
        let deviation_id = substring_after_last(link.trim_end_matches('/'), "-");
        let is_video = Self::deviation_state(doc, deviation_id).is_some_and(|state| state.is_video);
        vec![SChapter {
            url: strip_domain(link),
            name: if is_video { "Video" } else { "Art" }.to_owned(),
            chapter_number: -1.0,
            date_upload: time.as_deref().map_or(0, parse_iso_offset),
            ..SChapter::default()
        }]
    }

    async fn fetch_gallery_chapter_list(
        &self,
        manga: &SManga,
    ) -> Result<Vec<SChapter>, SourceError> {
        let link = format!("{BASE_URL}{}", manga.url);
        let url = Url::parse(&link).map_err(|error| SourceError::Other(error.to_string()))?;
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        let username = segments.first().copied().unwrap_or_default();
        let folder_id = segments.get(2).copied().unwrap_or_default();
        let query = if folder_id == "all" {
            format!("gallery:{username}")
        } else if folder_id.parse::<i64>().is_ok_and(|id| id > 0) {
            format!("gallery:{username}/{folder_id}")
        } else {
            return Ok(Vec::new());
        };
        let mut next = Some(format!(
            "{BACKEND_BASE_URL}/rss.xml?q={}",
            encode_query_component(&query)
        ));
        let mut chapters = Vec::new();
        while let Some(url) = next {
            let feed = self.fetch_feed(&url).await?;
            chapters.extend(chapters_from_feed(&feed));
            next = feed.next.filter(|href| !href.is_empty());
        }
        order_chapters(&mut chapters);
        Ok(chapters)
    }

    fn create_image_page(index: usize, reading_url: Option<String>) -> Page {
        let index = i32::try_from(index).unwrap_or(i32::MAX);
        let Some(reading_url) = reading_url else {
            return Page {
                index,
                url: String::new(),
                image_url: None,
                music_key: None,
            };
        };
        let image_url = Url::parse(&reading_url).ok().map(|mut url| {
            let path = url
                .path()
                .split_once("/v1/")
                .map_or_else(|| url.path(), |(path, _)| path)
                .to_owned();
            url.set_path(&path);
            url.to_string()
        });
        Page {
            index,
            url: reading_url,
            image_url,
            music_key: None,
        }
    }

    fn parse_pages(doc: &Html, base: &Url, deviation_id: &str) -> Result<Vec<Page>, SourceError> {
        let reading = parse_selector("img[fetchpriority=high]")
            .ok()
            .and_then(|selector| doc.select(&selector).next())
            .map(|el| abs_url(base, el, "src"))
            .filter(|src| !src.is_empty());
        let mut pages = vec![Self::create_image_page(0, reading)];
        let has_carousel = parse_selector("[draggable=false]")
            .is_ok_and(|selector| doc.select(&selector).next().is_some());
        if !has_carousel {
            return Ok(pages);
        }
        let state = pages_state(doc)?;
        let extended = state
            .entities
            .deviation_extended
            .get(deviation_id)
            .ok_or_else(|| SourceError::Other("no additional media".to_owned()))?;
        for (index, media) in extended.additional_media.iter().enumerate() {
            pages.push(Self::create_image_page(
                index + 1,
                Some(media.media.image_url()?),
            ));
        }
        Ok(pages)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let Ok(prefs) = self.prefs() else {
            return Vec::new();
        };
        vec![
            Preference::ListPreference {
                key: Some(PREF_ARTIST_IN_TITLE.to_owned()),
                title: Some("Artist name in manga title".to_owned()),
                summary: Some(
                    "Current: %s\n\nChanging this preference will not automatically apply to manga in Library and History, so refresh all DeviantArt manga and/or clear database in Settings > Advanced after doing so."
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(prefs.artist_in_title.clone()),
                default: Some(DEFAULT_ARTIST_IN_TITLE.to_owned()),
                entries: vec![
                    "Never".to_owned(),
                    "Always".to_owned(),
                    "Only in \"All\" galleries".to_owned(),
                ],
                entry_values: vec![
                    "NEVER".to_owned(),
                    "ALWAYS".to_owned(),
                    "ONLY_ALL_GALLERIES".to_owned(),
                ],
            },
            Preference::SwitchPreference {
                key: Some(PREF_ART_ID.to_owned()),
                title: Some(
                    "Include Art ID in art titles and chapter names (avoids duplicate download names)"
                        .to_owned(),
                ),
                summary: Some(
                    if prefs.include_art_id {
                        "Title [ID]"
                    } else {
                        "Title only"
                    }
                    .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(prefs.include_art_id),
                default: false,
            },
            Preference::EditTextPreference {
                key: Some(PREF_CATALOG_QUERY.to_owned()),
                title: Some(CATALOG_FORMAT_MSG.to_owned()),
                summary: Some(format!(
                    "{CATALOG_SEARCH_QUERY}{}",
                    prefs.catalog_search_query
                )),
                visible: true,
                enabled: true,
                current_value: Some(prefs.catalog_search_query.clone()),
                default: Some(String::new()),
                dialog_title: None,
                dialog_message: None,
                text: None,
            },
        ]
    }
}

fn doc_title(doc: &Html) -> String {
    first_named(doc.root_element(), "title").map_or_else(String::new, jsoup_text)
}

fn image_attr(base: &Url, el: ElementRef<'_>) -> Option<String> {
    if el.attr("url").is_some() {
        Some(abs_url(base, el, "url"))
    } else if el.attr("src").is_some() {
        Some(abs_url(base, el, "src"))
    } else if el.attr("srcset").is_some() {
        let srcset = abs_url(base, el, "srcset");
        Some(srcset.split(' ').next().unwrap_or_default().to_owned())
    } else {
        None
    }
}

fn published_time(doc: &Html) -> Option<String> {
    let spans = parse_selector("span").ok()?;
    doc.select(&spans)
        .filter(|span| jsoup_text(*span).to_lowercase().contains("published"))
        .find_map(|span| first_named(span, "time"))
        .and_then(|time| time.attr("datetime").map(str::to_owned))
}

fn chapters_from_feed(feed: &rss::Feed) -> Vec<SChapter> {
    feed.items
        .iter()
        .map(|item| {
            let name = if item.is_video {
                format!("{} (video)", item.title)
            } else {
                item.title.clone()
            };
            SChapter {
                url: strip_domain(&item.link),
                name,
                chapter_number: -1.0,
                date_upload: item.pub_date.as_deref().map_or(0, parse_rfc1123),
                ..SChapter::default()
            }
        })
        .collect()
}

fn order_chapters(chapters: &mut [SChapter]) {
    if chapters.is_empty() {
        return;
    }
    let first = chapters.first().map_or(0, |chapter| chapter.date_upload);
    let last = chapters.last().map_or(0, |chapter| chapter.date_upload);
    if first < last {
        chapters.reverse();
    }
    let total = chapters.len();
    for (index, chapter) in chapters.iter_mut().enumerate() {
        #[expect(
            clippy::as_conversions,
            clippy::cast_precision_loss,
            reason = "chapter_number is f32 (ADR-010)"
        )]
        let number = (total - index) as f32;
        chapter.chapter_number = number;
    }
}

fn pages_state(doc: &Html) -> Result<InitialState, SourceError> {
    let selector = parse_selector("script")?;
    let data = doc
        .select(&selector)
        .map(|script| script.text().collect::<String>())
        .find(|data| data.contains("window.__INITIAL_STATE__"))
        .ok_or_else(|| SourceError::Other("no initial state".to_owned()))?;
    let remainder = data
        .split_once("window.__INITIAL_STATE__ = JSON.parse(")
        .map_or(data.as_str(), |(_, rest)| rest);
    let line = remainder.split('\n').next().unwrap_or_default().trim();
    let literal = line.strip_suffix(");").unwrap_or(line);
    let inner = unescape_json_string(&literal.replace("\\'", "'"))
        .ok_or_else(|| SourceError::Other("invalid state literal".to_owned()))?;
    serde_json::from_str(&inner).map_err(|error| SourceError::Other(error.to_string()))
}

#[async_trait]
impl Source for Deviantart {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: SEARCH_FORMAT_MSG.to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Paste full URL into search bar to open gallery/art.".to_owned(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        {
            let mut prefs = self.prefs()?;
            match (position, value) {
                (0, PrefValue::Text(value)) => prefs.artist_in_title = value,
                (1, PrefValue::Bool(value)) => prefs.include_art_id = value,
                (2, PrefValue::Text(value)) => prefs.catalog_search_query = value,
                _ => {}
            }
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = Self::query_url(page);
        let catalog_query = self.catalog_search_query();
        if !catalog_query.trim().is_empty() {
            url.push_str("&q=");
            url.push_str(&catalog_query);
        }
        let feed = self.fetch_feed(&url).await?;
        Ok(Self::mangas_from_feed(&feed, self.include_art_id()))
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let trimmed = query.trim();
        if let Some(caps) = GALLERY_QUERY_RE
            .as_ref()
            .and_then(|regex| regex.captures(trimmed))
        {
            let username = caps.get(1).map_or_default(|found| found.as_str());
            let folder_id = caps.get(2).map_or("all", |found| found.as_str());
            let link = format!("{BASE_URL}/{username}/gallery/{folder_id}");
            let (doc, base) = self.fetch_doc(&link).await?;
            let manga = self.parse_gallery_details(&doc, &base, &link);
            return Ok(MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            });
        }
        let mut url = Self::query_url(page);
        url.push_str("&q=");
        url.push_str(trimmed);
        let feed = self.fetch_feed(&url).await?;
        Ok(Self::mangas_from_feed(&feed, self.include_art_id()))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let link = format!("{BASE_URL}{}", manga.url);
        if !manga.url.contains("/gallery/") {
            let (doc, base) = self.fetch_doc(&link).await?;
            let details = self.parse_art_details(&doc, &base);
            let chapters = Self::parse_art_chapter_list(&doc, &link);
            return Ok(MangaUpdate {
                manga: details,
                chapters,
                related: None,
            });
        }
        let mut updated_manga = manga.clone();
        if fetch_details {
            let (doc, base) = self.fetch_doc(&link).await?;
            updated_manga = self.parse_gallery_details(&doc, &base, &link);
            updated_manga.initialized = true;
        }
        let updated_chapters = if fetch_chapters {
            self.fetch_gallery_chapter_list(&manga).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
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
        let url = format!("{BASE_URL}{}", chapter.url);
        let (doc, base) = self.fetch_doc(&url).await?;
        let deviation_id = Url::parse(&url)
            .ok()
            .and_then(|url| {
                url.path_segments()
                    .and_then(|mut segments| segments.next_back().map(str::to_owned))
            })
            .unwrap_or_default();
        let deviation_id = substring_after_last(&deviation_id, "-").to_owned();
        if let Some(deviation) = Self::deviation_state(&doc, &deviation_id)
            && deviation.is_video
        {
            return Ok(vec![Self::create_image_page(
                0,
                deviation.media.original_url(),
            )]);
        }
        Self::parse_pages(&doc, &base, &deviation_id)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Ok(page.url.clone()),
        }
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
    fn matches_only_whole_gallery_queries() {
        let regex = GALLERY_QUERY_RE.as_ref().unwrap();
        let caps = regex.captures("gallery:jim373/1234").unwrap();
        assert_eq!(caps.get(1).unwrap().as_str(), "jim373");
        assert_eq!(caps.get(2).unwrap().as_str(), "1234");
        let caps = regex.captures("gallery:jim-373").unwrap();
        assert!(caps.get(2).is_none());
        assert!(regex.captures("by:jim373").is_none());
        assert!(regex.captures("gallery:jim373 extra").is_none());
    }

    #[test]
    fn builds_the_feed_urls() {
        assert_eq!(
            Deviantart::query_url(1),
            "https://backend.deviantart.com/rss.xml?type=deviation"
        );
        assert_eq!(
            Deviantart::query_url(2),
            "https://backend.deviantart.com/rss.xml?type=deviation&offset=60"
        );
        assert_eq!(
            Deviantart::query_url(3),
            "https://backend.deviantart.com/rss.xml?type=deviation&offset=120"
        );
    }

    #[test]
    fn adds_the_art_id_only_when_asked() {
        assert_eq!(art_title("Snake Charmer", "123", false), "Snake Charmer");
        assert_eq!(
            art_title("Snake Charmer", "123", true),
            "Snake Charmer [123]"
        );
    }

    #[test]
    fn splits_like_kotlin_substring_helpers() {
        assert_eq!(substring_after_last("a/b-c", "/"), "b-c");
        assert_eq!(substring_after_last("a/b-c", "-"), "c");
        assert_eq!(substring_after_last("abc", "-"), "abc");
        assert_eq!(substring_before_last("a by b by c", " by "), "a by b");
        assert_eq!(substring_before_last("abc", " by "), "abc");
    }

    #[test]
    fn builds_image_pages_without_the_resize_path() {
        let page = Deviantart::create_image_page(
            0,
            Some("https://img.example/x.png/v1/fill/w_1/x.png?token=abc".to_owned()),
        );
        assert_eq!(
            page.url,
            "https://img.example/x.png/v1/fill/w_1/x.png?token=abc"
        );
        assert_eq!(
            page.image_url.as_deref(),
            Some("https://img.example/x.png?token=abc")
        );
        let page = Deviantart::create_image_page(1, None);
        assert_eq!(page.url, "");
        assert_eq!(page.image_url, None);
    }
}
