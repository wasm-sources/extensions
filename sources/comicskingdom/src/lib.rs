#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, TriState,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{Html, Node};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://wp.comicskingdom.com";
const SOURCE_ID_EN: i64 = 3_350_274_514_125_477_391;
const SOURCE_ID_ES: i64 = 6_467_305_425_630_534_148;
const MANGA_PER_PAGE: i32 = 20;
const CHAPTER_PER_PAGE: i32 = 100;
const MANGA_FIELDS: &str = "";
const CHAPTER_FIELDS: &str = "";
const PREF_KEY: &str = "compactPref";
const PREF_TITLE: &str = "Compact chapters";
const PREF_SUMMARY: &str = "Unchecking this will make each daily/weekly upload into a chapter which can be very slow because some comics have 8000+ uploads";
const STATUS_UNKNOWN: i32 = 0;

static COMPACT_COUNT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#""totalItems":(\d+)"#).ok());
static THUMBNAIL_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"thumbnailUrl":"(\S+)","dateP"#).ok());

const GENRES: &[(&str, &str)] = &[
    ("Action", "action"),
    ("Adventure", "adventure"),
    ("Classic", "classic"),
    ("Comedy", "comedy"),
    ("Crime", "crime"),
    ("Fantasy", "fantasy"),
    ("Gag Cartoons", "gag-cartoons"),
    ("Mystery", "mystery"),
    ("New Arrivals", "new-arrivals"),
    ("Non-Fiction", "non-fiction"),
    ("OffBeat", "offbeat"),
    ("Political Cartoons", "political-cartoons"),
    ("Romance", "romance"),
    ("Sci-Fi", "sci-fi"),
    ("Slice Of Life", "slice-of-life"),
    ("Superhero", "superhero"),
    ("Vintage", "vintage"),
];

const ORDER_VALUES: &[&str] = &[
    "author",
    "date",
    "id",
    "include",
    "modified",
    "parent",
    "relevance",
    "title",
    "rand",
];

pub struct Comicskingdom {
    info: SourceInfo,
    net: Net,
    compact: Mutex<bool>,
}

#[derive(Deserialize)]
struct Rendered {
    rendered: String,
}

#[derive(Deserialize)]
struct MangaMeta {
    #[serde(default)]
    ck_byline_on_app: String,
}

#[derive(Deserialize)]
struct Manga {
    id: i32,
    link: String,
    title: Rendered,
    content: Rendered,
    meta: MangaMeta,
    #[serde(default)]
    yoast_head: String,
}

#[derive(Deserialize)]
struct AssetData {
    url: String,
}

#[derive(Deserialize)]
struct Assets {
    single: AssetData,
}

#[derive(Deserialize)]
struct Chapter {
    id: i32,
    #[serde(default)]
    date: String,
    assets: Option<Assets>,
    link: String,
}

fn regex(value: Option<&Regex>) -> Result<&Regex, SourceError> {
    value.ok_or_else(|| SourceError::Other("invalid regex".to_owned()))
}

fn api_url(path: &str, pairs: &[(&str, String)]) -> Result<Url, SourceError> {
    let mut url = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    url.set_path(path);
    {
        let mut query = url.query_pairs_mut();
        for (key, value) in pairs {
            query.append_pair(key, value);
        }
    }
    Ok(url)
}

fn manga_api_url(lang: &str) -> Result<Url, SourceError> {
    api_url(
        "/wp-json/wp/v2/ck_feature",
        &[
            ("per_page", MANGA_PER_PAGE.to_string()),
            ("_fields", MANGA_FIELDS.to_owned()),
            (
                "ck_language",
                if lang == "es" { "spanish" } else { "english" }.to_owned(),
            ),
        ],
    )
}

fn chapter_api_url() -> Result<Url, SourceError> {
    api_url(
        "/wp-json/wp/v2/ck_comic",
        &[
            ("per_page", CHAPTER_PER_PAGE.to_string()),
            ("_fields", CHAPTER_FIELDS.to_owned()),
        ],
    )
}

fn jsoup_text(document: &Html) -> String {
    let mut raw = String::new();
    for node in document.root_element().descendants() {
        match node.value() {
            Node::Text(text) => raw.push_str(&text.text),
            Node::Element(element) if element.name() == "br" => raw.push(' '),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn thumbnail(yoast_head: &str) -> Result<Option<String>, SourceError> {
    Ok(regex(THUMBNAIL_RE.as_ref())?
        .captures(yoast_head)
        .and_then(|captures| captures.get(1))
        .map(|value| value.as_str().to_owned()))
}

fn strip_path(url: &str) -> Result<String, SourceError> {
    let parsed = Url::parse(url)
        .map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))?;
    let path = parsed.path();
    let query = parsed
        .query()
        .map_or_else(String::new, |query| format!("?{query}"));
    Ok(format!("{path}{query}"))
}

fn last_segment(url: &str) -> Result<String, SourceError> {
    Url::parse(url)
        .map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))?
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other(format!("invalid url {url}")))
}

fn parse_datetime(date: &str) -> i64 {
    chrono::NaiveDateTime::parse_from_str(date, "%Y-%m-%dT%H:%M:%S")
        .map_or(0, |parsed| parsed.and_utc().timestamp_millis())
}

fn select_state(changes: &[FilterChange], position: i32) -> Option<usize> {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

fn genre_states(changes: &[FilterChange]) -> Vec<TriState> {
    let mut states = vec![TriState::Ignore; GENRES.len()];
    for change in changes.iter().filter(|change| change.position == 1) {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        let (Some(state), Ok(position)) = (inner.tri_state, usize::try_from(inner.position)) else {
            continue;
        };
        if let Some(slot) = states.get_mut(position) {
            *slot = state;
        }
    }
    states
}

impl Manga {
    fn to_s_manga(&self, lang: &str) -> Result<SManga, SourceError> {
        let mut url = manga_api_url(lang)?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("cannot extend the api url".to_owned()))?
            .push(&self.id.to_string());
        url.query_pairs_mut()
            .append_pair("slug", &last_segment(&self.link)?);
        Ok(SManga {
            url: strip_path(url.as_str())?,
            title: Some(self.title.rendered.clone()),
            thumbnail_url: thumbnail(&self.yoast_head)?,
            ..SManga::default()
        })
    }

    fn manga_name(&self) -> Result<String, SourceError> {
        last_segment(&self.link)
    }
}

impl Chapter {
    fn image_url(&self) -> Result<String, SourceError> {
        self.assets
            .as_ref()
            .map(|assets| assets.single.url.clone())
            .ok_or_else(|| SourceError::Other("chapter has no assets".to_owned()))
    }
}

impl Comicskingdom {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = if lang == "es" {
            SOURCE_ID_ES
        } else {
            SOURCE_ID_EN
        };
        Self {
            info: SourceInfo {
                id,
                name: "Comics Kingdom".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Comics Kingdom ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            compact: Mutex::new(true),
        }
    }

    fn compact(&self) -> bool {
        self.compact.lock().map_or(true, |value| *value)
    }

    async fn get_text(&self, url: &str) -> Result<String, SourceError> {
        Ok(self.net.send(Request::get(url)).await?.success()?.text())
    }

    async fn get_json<T: for<'de> Deserialize<'de>>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn parse_manga_list(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let list: Vec<Manga> = self.get_json(url.as_str()).await?;
        let mangas = list
            .iter()
            .map(|manga| manga.to_s_manga(&self.info.lang))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: i32::try_from(list.len()).unwrap_or(0) == MANGA_PER_PAGE,
        })
    }

    async fn manga_list(&self, order_by: &str, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = manga_api_url(&self.info.lang)?;
        url.query_pairs_mut()
            .append_pair("orderBy", order_by)
            .append_pair("page", &page.to_string());
        self.parse_manga_list(&url).await
    }

    async fn fetch_chapter_list(&self, manga: &Manga) -> Result<Vec<SChapter>, SourceError> {
        let manga_name = manga.manga_name()?;
        if self.compact() {
            return self.compact_chapters(manga, &manga_name).await;
        }
        let mut chapters = Vec::new();
        let mut page = 1;
        let mut chapter_number = 0.0_f32;
        loop {
            let list = self.chapter_page(&manga_name, page).await;
            let Ok(list) = list else {
                if chapters.is_empty() {
                    return Err(SourceError::Other("failed to fetch chapters".to_owned()));
                }
                return Ok(chapters);
            };
            for chapter in &list {
                chapter_number += 0.01;
                let mut url = chapter_api_url()?;
                url.path_segments_mut()
                    .map_err(|()| SourceError::Other("cannot extend the api url".to_owned()))?
                    .push(&chapter.id.to_string());
                url.query_pairs_mut().append_pair(
                    "slug",
                    chapter.link.strip_prefix(BASE_URL).unwrap_or(&chapter.link),
                );
                chapters.push(SChapter {
                    url: strip_path(url.as_str())?,
                    name: chapter
                        .date
                        .split('T')
                        .next()
                        .unwrap_or_default()
                        .to_owned(),
                    chapter_number,
                    date_upload: parse_datetime(&chapter.date),
                    ..SChapter::default()
                });
            }
            if list.len() < usize::try_from(CHAPTER_PER_PAGE).unwrap_or(100) {
                break;
            }
            page += 1;
        }
        Ok(chapters)
    }

    async fn compact_chapters(
        &self,
        manga: &Manga,
        manga_name: &str,
    ) -> Result<Vec<SChapter>, SourceError> {
        let body = self.get_text(&manga.link).await?;
        let post_count: f64 = regex(COMPACT_COUNT_RE.as_ref())?
            .captures_iter(&body)
            .filter_map(|captures| captures.get(1))
            .filter_map(|value| value.as_str().parse::<f64>().ok())
            .find(|value| *value > 0.0)
            .ok_or_else(|| SourceError::Other("no chapter count".to_owned()))?;
        let max_page = (post_count / f64::from(CHAPTER_PER_PAGE)).ceil();
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "the page count comes from an integer total of chapters"
        )]
        let max_page = max_page as i32;
        let mut chapters = Vec::new();
        for index in 0..max_page {
            #[expect(
                clippy::as_conversions,
                clippy::cast_precision_loss,
                reason = "chapter counts fit in f32 like the original"
            )]
            let chapter_number = (index as f32) * 0.01;
            let end = if post_count - f64::from((index + 1) * CHAPTER_PER_PAGE) < 0.0 {
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_possible_truncation,
                    reason = "the total chapter count is a whole number"
                )]
                let count = post_count as i32;
                count
            } else {
                (index + 1) * CHAPTER_PER_PAGE
            };
            let mut url = chapter_api_url()?;
            url.query_pairs_mut()
                .append_pair("orderBy", "date")
                .append_pair("order", "asc")
                .append_pair("ck_feature", manga_name)
                .append_pair("page", &(index + 1).to_string());
            chapters.push(SChapter {
                url: strip_path(url.as_str())?,
                name: format!("{}-{end}", index * CHAPTER_PER_PAGE + 1),
                chapter_number,
                ..SChapter::default()
            });
        }
        chapters.reverse();
        Ok(chapters)
    }

    async fn chapter_page(&self, manga_name: &str, page: i32) -> Result<Vec<Chapter>, SourceError> {
        let mut url = chapter_api_url()?;
        url.query_pairs_mut()
            .append_pair("order", "desc")
            .append_pair("ck_feature", manga_name)
            .append_pair("page", &page.to_string());
        self.get_json(url.as_str()).await
    }

    fn manga_url(manga: &SManga) -> Result<String, SourceError> {
        let parsed = Url::parse(&format!("{BASE_URL}{}", manga.url))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let slug = parsed
            .query_pairs()
            .find(|(key, _)| key == "slug")
            .map_or_else(String::new, |(_, value)| value.into_owned());
        Ok(format!("{BASE_URL}/{slug}"))
    }

    fn chapter_url(&self, chapter: &SChapter) -> Result<String, SourceError> {
        let parsed = Url::parse(&format!("{BASE_URL}{}", chapter.url))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let key = if self.compact() { "ck_feature" } else { "slug" };
        let value = parsed
            .query_pairs()
            .find(|(name, _)| name == key)
            .map_or_else(String::new, |(_, value)| value.into_owned());
        Ok(format!("{BASE_URL}/{value}"))
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::CheckBoxPreference {
            key: Some(PREF_KEY.to_owned()),
            title: Some(PREF_TITLE.to_owned()),
            summary: Some(PREF_SUMMARY.to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.compact()),
            default: true,
        }]
    }

    fn order_filter() -> Filter {
        Filter::Select {
            name: "Order by".to_owned(),
            values: ORDER_VALUES
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            default: 0,
        }
    }

    fn genre_filter() -> Filter {
        Filter::Group {
            name: "Genres".to_owned(),
            filters: GENRES
                .iter()
                .map(|(name, _)| Filter::TriState {
                    name: (*name).to_owned(),
                    default: TriState::Ignore,
                })
                .collect(),
        }
    }
}

#[async_trait]
impl Source for Comicskingdom {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Self::order_filter(), Self::genre_filter()])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(value) = value
            && let Ok(mut compact) = self.compact.lock()
        {
            *compact = value;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list("relevance", page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list("modified", page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let order = select_state(filters, 0).unwrap_or(0);
        let order_by = ORDER_VALUES.get(order).copied().unwrap_or("author");
        let states = genre_states(filters);
        let included: Vec<&str> = GENRES
            .iter()
            .zip(&states)
            .filter(|(_, state)| **state == TriState::Include)
            .map(|((_, slug), _)| *slug)
            .collect();
        let excluded: Vec<&str> = GENRES
            .iter()
            .zip(&states)
            .filter(|(_, state)| **state == TriState::Exclude)
            .map(|((_, slug), _)| *slug)
            .collect();
        let mut url = manga_api_url(&self.info.lang)?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("search", query);
            pairs.append_pair("page", &page.to_string());
            pairs.append_pair("orderby", order_by);
            if !included.is_empty() {
                pairs.append_pair("ck_genre", &included.join(","));
            }
            if !excluded.is_empty() {
                pairs.append_pair("ck_genre_exclude", &excluded.join(","));
            }
        }
        self.parse_manga_list(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let data: Manga = self.get_json(&format!("{BASE_URL}{}", manga.url)).await?;
        let mut updated = SManga {
            url: manga.url,
            title: Some(data.title.rendered.clone()),
            author: Some(
                data.meta
                    .ck_byline_on_app
                    .split_once("By")
                    .map_or(data.meta.ck_byline_on_app.as_str(), |(_, rest)| rest)
                    .trim()
                    .to_owned(),
            ),
            description: Some(jsoup_text(&Html::parse_document(&data.content.rendered))),
            status: STATUS_UNKNOWN,
            thumbnail_url: thumbnail(&data.yoast_head)?,
            initialized: true,
            ..SManga::default()
        };
        updated.initialized = true;
        let chapters = if fetch_chapters {
            self.fetch_chapter_list(&data).await?
        } else {
            chapters
        };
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
        let manga_url = manga.map(Self::manga_url).transpose()?;
        let chapter_urls = chapters
            .iter()
            .map(|chapter| self.chapter_url(chapter).map(Some))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{BASE_URL}{}", chapter.url);
        if self.compact() {
            let list: Vec<Chapter> = self.get_json(&url).await?;
            return list
                .iter()
                .enumerate()
                .map(|(index, chapter)| {
                    Ok(Page {
                        index: i32::try_from(index).unwrap_or(i32::MAX),
                        url: String::new(),
                        image_url: Some(chapter.image_url()?),
                        music_key: None,
                    })
                })
                .collect();
        }
        let chapter: Chapter = self.get_json(&url).await?;
        Ok(vec![Page {
            index: 0,
            url: String::new(),
            image_url: Some(chapter.image_url()?),
            music_key: None,
        }])
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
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
    fn thumbnails_keep_the_escaped_slashes() {
        let head =
            r#"{"thumbnailUrl":"https:\/\/wp.comicskingdom.com\/a.png","datePublished":"x"}"#;
        assert_eq!(
            thumbnail(head).unwrap().as_deref(),
            Some(r"https:\/\/wp.comicskingdom.com\/a.png")
        );
        assert_eq!(thumbnail("nothing").unwrap(), None);
    }

    #[test]
    fn bylines_drop_the_word_by() {
        let value = "By Tim Tyler".trim();
        assert_eq!(
            value
                .split_once("By")
                .map_or(value, |(_, rest)| rest)
                .trim(),
            "Tim Tyler"
        );
        let plain = "Tim Tyler";
        assert_eq!(
            plain
                .split_once("By")
                .map_or(plain, |(_, rest)| rest)
                .trim(),
            "Tim Tyler"
        );
    }

    #[test]
    fn api_urls_keep_the_recorded_query_order() {
        assert_eq!(
            manga_api_url("en").unwrap().as_str(),
            "https://wp.comicskingdom.com/wp-json/wp/v2/ck_feature?per_page=20&_fields=&ck_language=english"
        );
        assert_eq!(
            chapter_api_url().unwrap().as_str(),
            "https://wp.comicskingdom.com/wp-json/wp/v2/ck_comic?per_page=100&_fields="
        );
    }

    #[test]
    fn manga_urls_use_the_slug_query() {
        let manga = SManga {
            url: "/wp-json/wp/v2/ck_feature/7751457?per_page=20&_fields=&ck_language=english&slug=sunny-with-a-chance-of-heat".to_owned(),
            ..SManga::default()
        };
        assert_eq!(
            Comicskingdom::manga_url(&manga).unwrap(),
            "https://wp.comicskingdom.com/sunny-with-a-chance-of-heat"
        );
    }

    #[test]
    fn chapter_urls_use_ck_feature_when_compact() {
        let source = Comicskingdom::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        let chapter = SChapter {
            url: "/wp-json/wp/v2/ck_comic?per_page=100&_fields=&orderBy=date&order=asc&ck_feature=sunny-with-a-chance-of-heat&page=1".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            source.chapter_url(&chapter).unwrap(),
            "https://wp.comicskingdom.com/sunny-with-a-chance-of-heat"
        );
    }

    #[test]
    fn compact_ranges_follow_the_recorded_formula() {
        let post_count = 18.0_f64;
        let max_page = (post_count / f64::from(CHAPTER_PER_PAGE)).ceil();
        assert!((max_page - 1.0).abs() < f64::EPSILON);
        let end = f64::from(CHAPTER_PER_PAGE);
        assert!(post_count - end < 0.0);
    }

    #[test]
    fn genre_states_apply_group_changes() {
        let change = FilterChange {
            position: 1,
            group_change: Some(Box::new(FilterChange {
                position: 2,
                tri_state: Some(TriState::Include),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        let states = genre_states(&[change]);
        assert_eq!(*states.get(2).unwrap(), TriState::Include);
        assert_eq!(*states.first().unwrap(), TriState::Ignore);
    }
}
