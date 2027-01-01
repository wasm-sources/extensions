mod html;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, TriState,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{
    abs_url, doc_base_url, document_location, jsoup_text, parse_selector, query_encode,
    strip_domain,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://weebcentral.com";
const SOURCE_ID: i64 = 2_131_019_126_180_322_627;
const FETCH_LIMIT: i32 = 32;
const PREF_CLEAN_TITLE: &str = "pref_clean_title";
const PREF_CLEAN_TITLE_DEFAULT: bool = false;

const UNKNOWN_STATUS: i32 = 0;
const ONGOING_STATUS: i32 = 1;
const COMPLETED_STATUS: i32 = 2;
const CANCELLED_STATUS: i32 = 5;
const ON_HIATUS_STATUS: i32 = 6;

const SORT_VALUES: [&str; 6] = [
    "Best Match",
    "Alphabet",
    "Popularity",
    "Subscribers",
    "Recently Added",
    "Latest Updates",
];
const SORT_ORDER_VALUES: [&str; 2] = ["Descending", "Ascending"];
const ANY_TRUE_FALSE: [&str; 3] = ["Any", "True", "False"];
const STATUS_VALUES: [&str; 4] = ["Ongoing", "Complete", "Hiatus", "Canceled"];
const TYPE_VALUES: [&str; 4] = ["Manga", "Manhwa", "Manhua", "OEL"];
const TAG_VALUES: [&str; 38] = [
    "Action",
    "Adult",
    "Adventure",
    "Comedy",
    "Doujinshi",
    "Drama",
    "Ecchi",
    "Fantasy",
    "Gender Bender",
    "Harem",
    "Hentai",
    "Historical",
    "Horror",
    "Isekai",
    "Josei",
    "Lolicon",
    "Martial Arts",
    "Mature",
    "Mecha",
    "Mystery",
    "Psychological",
    "Romance",
    "School Life",
    "Sci-fi",
    "Seinen",
    "Shotacon",
    "Shoujo",
    "Shoujo Ai",
    "Shounen",
    "Shounen Ai",
    "Slice of Life",
    "Smut",
    "Sports",
    "Supernatural",
    "Tragedy",
    "Yaoi",
    "Yuri",
    "Other",
];

static EXCLUDED_SEARCH_CHARS: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[!#:(),-]").ok());
static SEASON_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)\b(Season|S)\s*\d+").ok());
static BRACKET_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\([^()]*\)|\[[^\[\]]*])\s*$").ok());

pub struct Weebcentral {
    info: SourceInfo,
    net: Net,
    clean_title: Mutex<bool>,
}

impl Weebcentral {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Weeb Central".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: "Weeb Central (EN)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            clean_title: Mutex::new(PREF_CLEAN_TITLE_DEFAULT),
        }
    }

    fn is_clean_title(&self) -> bool {
        self.clean_title.lock().is_ok_and(|guard| *guard)
    }

    async fn fetch_document(&self, url: String) -> Result<(Html, Url, String), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let response_url = response.url.clone();
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response_url)?;
        Ok((doc, base, response_url))
    }

    fn clean_title_if_needed(&self, title: &str) -> String {
        if self.is_clean_title() {
            let stripped = BRACKET_RE.as_ref().map_or_else(
                || title.to_owned(),
                |regex| regex.replace(title, "").into_owned(),
            );
            stripped.trim().to_owned()
        } else {
            title.trim().to_owned()
        }
    }

    async fn get_manga_details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let (doc, base, response_url) = self
            .fetch_document(format!("{BASE_URL}{}", manga.url))
            .await?;
        let section_sel = selector("section[x-data] > section")?;
        let sections: Vec<ElementRef<'_>> = doc.select(&section_sel).collect();
        let left = sections.first().copied().ok_or_else(details_missing)?;
        let right = sections.get(1).copied().ok_or_else(details_missing)?;

        let thumbnail_url = source_img(left)?;
        let author = join_texts(&select_links(left, &["author"], "span > a")?);
        let genres = select_links(left, &["tag", "type"], "a")?;
        let genre = join_texts(&genres);
        let status = first_status_text(left).map_or(UNKNOWN_STATUS, |text| parse_status(&text));

        let title = right
            .select(&selector("h1")?)
            .next()
            .map(jsoup_text)
            .map_or_else(String::new, |title| self.clean_title_if_needed(&title));

        let related = inner_items_with_strong(right, &["related series"])?;
        let alternate = inner_items_with_strong(right, &["associated name"])?;
        let trackers = select_trackers(&doc)?;

        let mut description = String::new();
        if let Some(summary) = list_items_with_strong(right, &["description"])?
            .into_iter()
            .next()
            && let Some(node) = summary.select(&selector("p")?).next()
        {
            description.push_str(&jsoup_text(node).replace("NOTE: ", "\n\nNOTE: "));
        }
        if !related.is_empty() {
            description.push_str("\n\nRelated Series(s):");
            for series in related {
                if let Some(link) = series.select(&selector("a")?).next() {
                    let relation = series
                        .select(&selector("span")?)
                        .next()
                        .map_or_else(String::new, jsoup_text);
                    let line = format!(
                        "\n- [{}]({}) {}",
                        jsoup_text(link),
                        abs_url(&base, link, "href"),
                        relation
                    );
                    description.push_str(line.trim_end());
                }
            }
        }
        let alt_titles = alternate.iter().copied().map(jsoup_text).collect();
        if !alternate.is_empty() {
            description.push_str("\n\nAssociated Name(s):");
            for name in alternate {
                let _formatted = write!(description, "\n- {}", jsoup_text(name));
            }
        }
        let external_links: Vec<_> = trackers
            .iter()
            .map(|(label, url)| ext_common::api::ExternalLink {
                label: label.clone(),
                url: base.join(url).map_or_else(|_| url.clone(), Into::into),
                language: None,
            })
            .collect();
        if !trackers.is_empty() {
            description.push_str("\n\nTracker(s):");
            for (name, href) in trackers {
                let _formatted = write!(description, "\n- [{name}]({href})");
            }
        }

        let location = document_location(&doc, &response_url)?;

        Ok(SManga {
            url: strip_domain(&location),
            title: Some(title),
            thumbnail_url,
            author: Some(author),
            genre: Some(genre),
            genres,
            alt_titles,
            original_language: select_links(left, &["type"], "a")?
                .first()
                .and_then(|s| ext_common::metadata::comic_type_language(s))
                .map(str::to_owned),
            trackers: ext_common::metadata::parse_trackers(
                external_links.iter().map(|link| link.url.as_str()),
            ),
            external_links,
            description: Some(description),
            status,
            initialized: true,
            ..SManga::default()
        })
    }

    async fn get_chapters(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let full = format!("{BASE_URL}{}", manga.url);
        let parsed = Url::parse(&full).map_err(|error| SourceError::Other(error.to_string()))?;
        let series_id = parsed
            .path_segments()
            .and_then(|mut segments| segments.nth(1))
            .ok_or_else(|| SourceError::Other("missing series id".to_owned()))?
            .to_owned();
        let url = format!("{BASE_URL}/series/{series_id}/full-chapter-list");
        let (doc, base, _) = self.fetch_document(url).await?;
        parse_chapter_list(&doc, &base)
    }
}

fn details_missing() -> SourceError {
    SourceError::Other("missing details section".to_owned())
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    parse_selector(css)
}

fn has_strong(li: ElementRef<'_>, needles: &[&str]) -> bool {
    let Ok(strong_sel) = Selector::parse("strong") else {
        return false;
    };
    li.select(&strong_sel).any(|strong| {
        let text = jsoup_text(strong).to_lowercase();
        needles.iter().any(|needle| text.contains(needle))
    })
}

fn list_items_with_strong<'a>(
    scope: ElementRef<'a>,
    needles: &[&str],
) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let li_sel = selector("li")?;
    Ok(scope
        .select(&li_sel)
        .filter(|li| has_strong(*li, needles))
        .collect())
}

fn inner_items_with_strong<'a>(
    scope: ElementRef<'a>,
    needles: &[&str],
) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let li_sel = selector("li")?;
    let mut items = Vec::new();
    for outer in list_items_with_strong(scope, needles)? {
        items.extend(outer.select(&li_sel));
    }
    Ok(items)
}

fn select_links(
    scope: ElementRef<'_>,
    needles: &[&str],
    link_css: &str,
) -> Result<Vec<String>, SourceError> {
    let items = list_items_with_strong(scope, needles)?;
    let link_sel = selector(link_css)?;
    Ok(items
        .into_iter()
        .flat_map(|li| li.select(&link_sel).map(jsoup_text).collect::<Vec<_>>())
        .collect())
}

fn first_status_text(scope: ElementRef<'_>) -> Option<String> {
    let li_sel = Selector::parse("li").ok()?;
    let link_sel = Selector::parse("a").ok()?;
    scope
        .select(&li_sel)
        .find(|li| has_strong(*li, &["status"]))
        .and_then(|li| li.select(&link_sel).next())
        .map(jsoup_text)
}

fn select_trackers(doc: &Html) -> Result<Vec<(String, String)>, SourceError> {
    let li_sel = selector("li")?;
    let tracker_sel = selector("span[data-tip] > a")?;
    let mut trackers = Vec::new();
    for li in doc.select(&li_sel).filter(|li| has_strong(*li, &["track"])) {
        for link in li.select(&tracker_sel) {
            let Some(name) = link.parent().and_then(ElementRef::wrap) else {
                continue;
            };
            let Some(tip) = name.attr("data-tip") else {
                continue;
            };
            let Some(href) = link.attr("href") else {
                continue;
            };
            trackers.push((tip.to_owned(), href.to_owned()));
        }
    }
    Ok(trackers)
}

fn join_texts(items: &[String]) -> String {
    items.join(", ")
}

fn parse_status(text: &str) -> i32 {
    match text.to_lowercase().as_str() {
        "ongoing" => ONGOING_STATUS,
        "complete" => COMPLETED_STATUS,
        "hiatus" => ON_HIATUS_STATUS,
        "canceled" => CANCELLED_STATUS,
        _ => UNKNOWN_STATUS,
    }
}

fn source_img(element: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    if let Some(source) = element.select(&selector("source")?).next()
        && let Some(srcset) = source.attr("srcset")
    {
        return Ok(Some(srcset.replace("small", "normal")));
    }
    Ok(element
        .select(&selector("img")?)
        .next()
        .map(|img| img.attr("src").unwrap_or_default().to_owned()))
}

fn parse_instant(raw: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|when| when.timestamp_millis())
}

fn parse_chapter_list(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let entry_sel = selector("div[x-data] > a")?;
    let entries: Vec<ElementRef<'_>> = doc.select(&entry_sel).collect();
    let name_sel = selector("span.flex > span")?;
    let time_sel = selector("time[datetime]")?;
    let img_sel = selector("img")?;
    let total = entries.len();
    let mut chapters = Vec::with_capacity(total);
    for element in entries {
        let name = element
            .select(&name_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        let url = strip_domain(&abs_url(base, element, "href"));
        let date_upload = element
            .select(&time_sel)
            .next()
            .and_then(|time| time.attr("datetime"))
            .and_then(parse_instant)
            .unwrap_or(0);
        let official = element.select(&img_sel).any(|img| {
            img.attr("src")
                .is_some_and(|src| src.to_lowercase().contains("official"))
        });
        chapters.push(SChapter {
            name,
            url,
            chapter_number: -1.0,
            scanlators: vec![if official { "Official" } else { "Unknown" }.to_owned()],
            scanlator: Some(if official { "Official" } else { "Unknown" }.to_owned()),
            date_upload,
            memo: Map::new(),
            ..Default::default()
        });
    }
    if SEASON_RE
        .as_ref()
        .is_some_and(|re| chapters.iter().any(|c| re.is_match(&c.name)))
    {
        for (index, chapter) in chapters.iter_mut().enumerate() {
            chapter.number = Some((total - index).to_string());
            chapter.chapter_number = chapter_number(total, index);
        }
    }
    Ok(chapters)
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "SChapter.chapter_number is f32 and the index is small"
)]
fn chapter_number(total: usize, index: usize) -> f32 {
    (total - index) as f32
}

fn parse_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let entry_sel = selector("article > section > a")?;
    let title_sel = selector("div:not([class]):last-child")?;
    let mut mangas = Vec::new();
    for element in doc.select(&entry_sel) {
        let title = element
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, element, "href")),
            title: Some(title),
            thumbnail_url: source_img(element)?,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&selector("button")?).next().is_some(),
    })
}

fn select_filter(name: &str, values: &[&str], default: i32) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: values.iter().map(|value| (*value).to_owned()).collect(),
        default,
    }
}

fn checkbox_group(name: &str, values: &[&str]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: values
            .iter()
            .map(|value| Filter::CheckBox {
                name: (*value).to_owned(),
                default: false,
            })
            .collect(),
    }
}

#[must_use]
pub fn build_filters() -> Vec<Filter> {
    vec![
        select_filter("Sort", &SORT_VALUES, 0),
        select_filter("Sort Order", &SORT_ORDER_VALUES, 0),
        select_filter("Official Translation", &ANY_TRUE_FALSE, 0),
        select_filter("Anime Adaptation", &ANY_TRUE_FALSE, 0),
        select_filter("Adult Content", &ANY_TRUE_FALSE, 0),
        Filter::Text {
            name: "Author (Case-sensitive)".to_owned(),
            default: String::new(),
        },
        checkbox_group("Series Status", &STATUS_VALUES),
        checkbox_group("Series Type", &TYPE_VALUES),
        Filter::Group {
            name: "Tags".to_owned(),
            filters: TAG_VALUES
                .iter()
                .map(|value| Filter::TriState {
                    name: (*value).to_owned(),
                    default: TriState::Ignore,
                })
                .collect(),
        },
    ]
}

struct SearchState {
    sort: usize,
    order: usize,
    official: usize,
    anime: usize,
    adult: usize,
    author: String,
    status: [bool; STATUS_VALUES.len()],
    kind: [bool; TYPE_VALUES.len()],
    tags: [TriState; TAG_VALUES.len()],
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            sort: 0,
            order: 0,
            official: 0,
            anime: 0,
            adult: 0,
            author: String::new(),
            status: [false; STATUS_VALUES.len()],
            kind: [false; TYPE_VALUES.len()],
            tags: [TriState::Ignore; TAG_VALUES.len()],
        }
    }
}

impl SearchState {
    fn from_changes(changes: &[FilterChange]) -> Self {
        let mut state = Self::default();
        for change in changes {
            match change.position {
                0 => state.sort = select_index(change.select_state, SORT_VALUES.len()),
                1 => state.order = select_index(change.select_state, SORT_ORDER_VALUES.len()),
                2 => state.official = select_index(change.select_state, ANY_TRUE_FALSE.len()),
                3 => state.anime = select_index(change.select_state, ANY_TRUE_FALSE.len()),
                4 => state.adult = select_index(change.select_state, ANY_TRUE_FALSE.len()),
                5 => {
                    if let Some(text) = &change.text_state {
                        state.author.clone_from(text);
                    }
                }
                6 => set_checks(&mut state.status, change),
                7 => set_checks(&mut state.kind, change),
                8 => {
                    if let Some(inner) = change.group_change.as_deref()
                        && let Ok(position) = usize::try_from(inner.position)
                        && let Some(slot) = state.tags.get_mut(position)
                        && let Some(tri) = inner.tri_state
                    {
                        *slot = tri;
                    }
                }
                _ => {}
            }
        }
        state
    }

    fn url(&self, query: &str, page: i32) -> String {
        let text = EXCLUDED_SEARCH_CHARS.as_ref().map_or_else(
            || query.to_owned(),
            |regex| regex.replace_all(query, " ").into_owned(),
        );
        let mut url = format!("{BASE_URL}/search/data?text={}", query_encode(text.trim()));
        for (name, value) in [
            (
                "sort",
                (*SORT_VALUES
                    .get(self.sort.min(SORT_VALUES.len() - 1))
                    .unwrap_or(&SORT_VALUES[0])),
            ),
            (
                "order",
                (*SORT_ORDER_VALUES
                    .get(self.order.min(SORT_ORDER_VALUES.len() - 1))
                    .unwrap_or(&SORT_ORDER_VALUES[0])),
            ),
            (
                "official",
                (*ANY_TRUE_FALSE
                    .get(self.official.min(ANY_TRUE_FALSE.len() - 1))
                    .unwrap_or(&ANY_TRUE_FALSE[0])),
            ),
            (
                "anime",
                (*ANY_TRUE_FALSE
                    .get(self.anime.min(ANY_TRUE_FALSE.len() - 1))
                    .unwrap_or(&ANY_TRUE_FALSE[0])),
            ),
            (
                "adult",
                (*ANY_TRUE_FALSE
                    .get(self.adult.min(ANY_TRUE_FALSE.len() - 1))
                    .unwrap_or(&ANY_TRUE_FALSE[0])),
            ),
        ] {
            url.push('&');
            url.push_str(name);
            url.push('=');
            url.push_str(&query_encode(value));
        }
        if !self.author.is_empty() {
            url.push_str("&author=");
            url.push_str(&query_encode(&self.author));
        }
        for (index, checked) in self.status.iter().enumerate() {
            if *checked {
                url.push_str("&included_status=");
                url.push_str(&query_encode(
                    STATUS_VALUES.get(index).unwrap_or(&STATUS_VALUES[0]),
                ));
            }
        }
        for (index, checked) in self.kind.iter().enumerate() {
            if *checked {
                url.push_str("&included_type=");
                url.push_str(&query_encode(
                    TYPE_VALUES.get(index).unwrap_or(&TYPE_VALUES[0]),
                ));
            }
        }
        for (index, tri) in self.tags.iter().enumerate() {
            match tri {
                TriState::Include => {
                    url.push_str("&included_tag=");
                    url.push_str(&query_encode(
                        TAG_VALUES.get(index).unwrap_or(&TAG_VALUES[0]),
                    ));
                }
                TriState::Exclude => {
                    url.push_str("&excluded_tag=");
                    url.push_str(&query_encode(
                        TAG_VALUES.get(index).unwrap_or(&TAG_VALUES[0]),
                    ));
                }
                TriState::Ignore => {}
            }
        }
        let _formatted = write!(url, "&limit={FETCH_LIMIT}");
        let _formatted = write!(url, "&offset={}", (page - 1) * FETCH_LIMIT);
        url.push_str("&display_mode=");
        url.push_str(&query_encode("Full Display"));
        url
    }
}

fn select_index(state: Option<i32>, len: usize) -> usize {
    state
        .and_then(|value| usize::try_from(value).ok())
        .filter(|index| *index < len)
        .unwrap_or(0)
}

fn set_checks(slots: &mut [bool], change: &FilterChange) {
    let Some(inner) = change.group_change.as_deref() else {
        return;
    };
    if let Ok(position) = usize::try_from(inner.position)
        && let Some(slot) = slots.get_mut(position)
        && let Some(state) = inner.check_box_state
    {
        *slot = state;
    }
}

fn build_preferences(clean_title: bool) -> Vec<Preference> {
    vec![Preference::SwitchPreference {
        key: Some(PREF_CLEAN_TITLE.to_owned()),
        title: Some("Clean title".to_owned()),
        summary: Some("Removes extra brackets or parentheses in title".to_owned()),
        visible: true,
        enabled: true,
        current_value: Some(clean_title),
        default: PREF_CLEAN_TITLE_DEFAULT,
    }]
}

#[async_trait]
impl Source for Weebcentral {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(build_preferences(self.is_clean_title()))
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(checked) = value
            && let Ok(mut guard) = self.clean_title.lock()
        {
            *guard = checked;
        }
        Ok(build_preferences(self.is_clean_title()))
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let state = SearchState {
            sort: 2,
            ..SearchState::default()
        };
        let (doc, base, _) = self.fetch_document(state.url("", page)).await?;
        parse_list(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let state = SearchState {
            sort: 5,
            ..SearchState::default()
        };
        let (doc, base, _) = self.fetch_document(state.url("", page)).await?;
        parse_list(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let state = SearchState::from_changes(filters);
        let (doc, base, _) = self.fetch_document(state.url(query, page)).await?;
        parse_list(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let chapters = if fetch_chapters {
            self.get_chapters(&manga).await?
        } else {
            chapters
        };
        let mut updated = if fetch_details {
            self.get_manga_details(&manga).await?
        } else {
            manga
        };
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
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let target = format!("{BASE_URL}{}", chapter.url);
        let mut url = Url::parse(&target).map_err(|error| SourceError::Other(error.to_string()))?;
        let path = format!("{}/images", url.path().trim_end_matches('/'));
        url.set_path(&path);
        url.set_query(Some("is_prev=False&reading_style=long_strip"));
        let (doc, base, _) = self.fetch_document(url.to_string()).await?;
        let images_sel = selector("section > img")?;
        let images = doc.select(&images_sel).filter(|img| {
            img.parent()
                .and_then(ElementRef::wrap)
                .and_then(|parent| parent.attr("x-data"))
                .is_some_and(|data| data.contains("scroll"))
        });
        Ok(images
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
            .send(Request::get(&url))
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
    fn status_names_map_to_the_shared_codes() {
        assert_eq!(parse_status("Ongoing"), ONGOING_STATUS);
        assert_eq!(parse_status("complete"), COMPLETED_STATUS);
        assert_eq!(parse_status("Hiatus"), ON_HIATUS_STATUS);
        assert_eq!(parse_status("Canceled"), CANCELLED_STATUS);
        assert_eq!(parse_status("Unknown"), UNKNOWN_STATUS);
    }

    #[test]
    fn season_names_use_the_chapter_index() {
        let regex = SEASON_RE.as_ref().unwrap();
        assert!(regex.is_match("Season 2 Chapter 10"));
        assert!(regex.is_match("S1 Chapter 3"));
        assert!(!regex.is_match("Chapter 1201"));
        assert!(!regex.is_match("Extras 3"));
        assert_eq!(chapter_number(1201, 0), 1201.0);
    }

    #[test]
    fn search_url_places_parameters_in_kotlin_order() {
        let state = SearchState::default();
        assert_eq!(
            state.url("love", 2),
            "https://weebcentral.com/search/data?text=love&sort=Best%20Match&order=Descending&official=Any&anime=Any&adult=Any&limit=32&offset=32&display_mode=Full%20Display"
        );
    }

    #[test]
    fn search_url_strips_excluded_characters() {
        let state = SearchState::default();
        let url = state.url("love! (one-piece), 2", 1);
        assert!(url.contains("text=love%20%20%20one%20piece%20%20%202&"));
        assert_eq!(
            state.url("  love  ", 1).split('&').next(),
            Some("https://weebcentral.com/search/data?text=love")
        );
    }

    #[test]
    fn clean_title_strips_trailing_brackets() {
        let source = Weebcentral::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(
            source.clean_title_if_needed("One Piece (Color)"),
            "One Piece (Color)"
        );
        if let Ok(mut guard) = source.clean_title.lock() {
            *guard = true;
        }
        assert_eq!(
            source.clean_title_if_needed("One Piece (Color)"),
            "One Piece"
        );
        assert_eq!(source.clean_title_if_needed("Solo [Leveling]"), "Solo");
    }
}
