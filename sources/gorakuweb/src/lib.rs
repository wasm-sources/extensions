mod html;
mod nextjs;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::{Html, Node};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, base_url_of, jsoup_text, parse_selector};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://gorakuweb.com";
const SOURCE_ID: i64 = 8_261_703_368_756_535_165;
const HIDE_LOCKED_PREF_KEY: &str = "hide_locked";

const CATEGORIES: [(&str, &str, &str); 12] = [
    ("すべて", "series", ""),
    ("連載中", "series", "false"),
    ("連載終了", "series", "true"),
    ("ちょっとH", "search", "2265225572180105560"),
    ("サスペンス・ホラー", "search", "4436096323774752167"),
    ("裏社会・アングラ", "search", "5625949039609423274"),
    ("ヒューマンドラマ", "search", "2948889619045390126"),
    ("日常・グルメ", "search", "8002052417606270687"),
    ("学園・青春", "search", "8275313961510206169"),
    ("恋愛・ファンタジー", "search", "2791600463112259269"),
    ("動物", "search", "7606094847790899835"),
    ("バトル・アクション", "search", "1671211288187869228"),
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entries {
    href: String,
    image_src: Option<String>,
    title: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SeriesList {
    card_list: Vec<Vec<Entries>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EpisodeProps {
    series_title: String,
    series_description: Option<String>,
    author: Option<String>,
    series_thumbnail_url: Option<String>,
    share_url: String,
    episode_list: Vec<EpisodeEntry>,
    base: String,
    metadata: PageMetadata,
    access_key: String,
    key_bytes: String,
    iv_bytes: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EpisodeEntry {
    href: String,
    title: String,
    open_at: Option<String>,
    disabled: Option<bool>,
}

#[derive(Deserialize)]
struct PageMetadata {
    pages: Vec<PageEntry>,
}

#[derive(Deserialize)]
struct PageEntry {
    filename: String,
    page: i32,
}

impl Entries {
    fn to_smanga(&self, base: &Url) -> Result<SManga, SourceError> {
        let resolved = base
            .join(&self.href)
            .map_err(|error| SourceError::Other(format!("invalid href: {error}")))?;
        let slug = resolved
            .path_segments()
            .into_iter()
            .flatten()
            .nth(1)
            .ok_or_else(|| SourceError::Other("missing episode id".to_owned()))?;
        Ok(SManga {
            url: slug.to_owned(),
            title: Some(self.title.clone()),
            thumbnail_url: self.image_src.clone(),
            ..SManga::default()
        })
    }
}

impl EpisodeEntry {
    fn is_locked(&self) -> bool {
        self.disabled == Some(true)
    }

    fn to_schapter(&self) -> SChapter {
        let lock = if self.is_locked() { "🔒 " } else { "" };
        SChapter {
            url: self.href.clone(),
            name: format!("{lock}{}", self.title),
            date_upload: parse_date(self.open_at.as_deref()),
            memo: Map::new(),
            ..SChapter::default()
        }
    }
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(text) = raw else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%Y/%m/%d") else {
        return 0;
    };
    FixedOffset::east_opt(9 * 3600)
        .and_then(|zone| {
            zone.from_local_datetime(&date.and_hms_opt(0, 0, 0)?)
                .earliest()
        })
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn whole_text(fragment: &str) -> String {
    let doc = Html::parse_fragment(fragment);
    let mut out = String::new();
    for node in doc.root_element().descendants() {
        match node.value() {
            Node::Text(text) => out.push_str(&text.text),
            Node::Element(element) if element.name() == "br" => out.push('\n'),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    out
}

fn path_slug(url: &str) -> Result<String, SourceError> {
    let parsed =
        Url::parse(url).map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
    parsed
        .path_segments()
        .into_iter()
        .flatten()
        .nth(1)
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other("missing episode id".to_owned()))
}

impl EpisodeProps {
    fn to_smanga(&self) -> Result<SManga, SourceError> {
        Ok(SManga {
            url: path_slug(&self.share_url)?,
            title: Some(self.series_title.clone()),
            description: self.series_description.as_deref().map(whole_text),
            author: self.author.clone(),
            thumbnail_url: self.series_thumbnail_url.clone(),
            initialized: true,
            ..SManga::default()
        })
    }

    fn chapters(&self, hide_locked: bool) -> Vec<SChapter> {
        self.episode_list
            .iter()
            .filter(|entry| !hide_locked || !entry.is_locked())
            .map(EpisodeEntry::to_schapter)
            .collect()
    }

    fn pages(&self) -> Result<Vec<Page>, SourceError> {
        let mut pages = Vec::new();
        for entry in &self.metadata.pages {
            let mut url = Url::parse(&format!("{}/{}", self.base, entry.filename))
                .map_err(|error| SourceError::Other(format!("invalid page url: {error}")))?;
            url.set_query(Some(&format!("__token__={}", self.access_key)));
            url.set_fragment(Some(&format!("{}:{}", self.key_bytes, self.iv_bytes)));
            pages.push(Page {
                index: entry.page,
                url: String::new(),
                image_url: Some(url.into()),
                music_key: None,
            });
        }
        Ok(pages)
    }
}

pub struct Gorakuweb {
    info: SourceInfo,
    net: Net,
    hide_locked: Mutex<bool>,
}

fn has_keys(value: &Value, keys: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|map| keys.iter().all(|key| map.contains_key(*key)))
}

fn is_entries_list(value: &Value) -> bool {
    value.as_array().is_some_and(|items| {
        items
            .first()
            .is_some_and(|first| has_keys(first, &["href", "title"]))
    })
}

fn is_series_list(value: &Value) -> bool {
    has_keys(value, &["cardList"])
}

fn is_episode_props(value: &Value) -> bool {
    has_keys(
        value,
        &[
            "seriesTitle",
            "shareUrl",
            "episodeList",
            "base",
            "metadata",
            "accessKey",
            "keyBytes",
            "ivBytes",
        ],
    )
}

fn extract<T: serde::de::DeserializeOwned>(
    content_type: &str,
    body: &str,
    predicate: &dyn Fn(&Value) -> bool,
) -> Result<Option<T>, SourceError> {
    let found = if content_type.contains("text/x-component") {
        nextjs::extract_nextjs_rsc(body, predicate)
    } else if content_type.contains("text/html") {
        nextjs::extract_nextjs_html(body, predicate)?
    } else {
        return Err(SourceError::Other(format!(
            "Unsupported Content-Type for Next.js extraction: {content_type}"
        )));
    };
    match found {
        Some(value) => serde_json::from_value(value)
            .map(Some)
            .map_err(|error| SourceError::Other(format!("invalid next.js payload: {error}"))),
        None => Ok(None),
    }
}

impl Gorakuweb {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let display_name = format!("Goraku Web ({})", lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Goraku Web".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name,
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            hide_locked: Mutex::new(false),
        }
    }

    fn is_hidden_locked(&self) -> bool {
        self.hide_locked.lock().is_ok_and(|guard| *guard)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF_KEY.to_owned()),
            title: Some("Hide Locked Chapters".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(self.is_hidden_locked()),
            default: false,
        }]
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/episode/{}", manga.url)
    }

    async fn fetch(&self, url: &str) -> Result<Response, SourceError> {
        self.net
            .send(Request::get(url).header("rsc", "1"))
            .await?
            .success()
    }

    async fn get_rsc<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
        predicate: &(dyn Fn(&Value) -> bool + Sync),
    ) -> Result<Option<T>, SourceError> {
        let response = self.fetch(url).await?;
        let content_type = response
            .header("content-type")
            .unwrap_or_default()
            .to_owned();
        extract(&content_type, &response.text(), predicate)
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = base_url_of(&response.url)?;
        Ok((Html::parse_document(&response.text()), base))
    }

    fn cards_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
        let card_selector = parse_selector("div.bdr_lg.group")?;
        let mut mangas = Vec::new();
        for card in doc.select(&card_selector) {
            mangas.push(card_to_smanga(card, base)?);
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn card_to_smanga(card: scraper::ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link = card
        .select(&parse_selector("a")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing card link".to_owned()))?;
    let href = abs_url(base, link, "href");
    let url = path_slug(&href)?;
    let title = card
        .select(&parse_selector("h3")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
    Ok(SManga {
        url,
        title: Some(title),
        thumbnail_url: card
            .select(&parse_selector("img")?)
            .next()
            .map(|image| abs_url(base, image, "src")),
        ..SManga::default()
    })
}

fn category(filters: &[FilterChange]) -> (String, String) {
    let state = filters
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|state| CATEGORIES.get(state))
        .copied()
        .unwrap_or(CATEGORIES[0]);
    (state.1.to_owned(), state.2.to_owned())
}

#[async_trait]
impl Source for Gorakuweb {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Category".to_owned(),
            values: CATEGORIES
                .iter()
                .map(|(label, _, _)| (*label).to_owned())
                .collect(),
            default: 0,
        }])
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
            && let PrefValue::Bool(checked) = value
            && let Ok(mut guard) = self.hide_locked.lock()
        {
            *guard = checked;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let entries: Option<Vec<Entries>> = self
            .get_rsc(&format!("{BASE_URL}/"), &is_entries_list)
            .await?;
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let mangas = entries
            .unwrap_or_default()
            .iter()
            .map(|entry| entry.to_smanga(&base))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_document(&format!("{BASE_URL}/")).await?;
        let section_selector = parse_selector("section")?;
        let heading_selector = parse_selector("h2")?;
        let card_selector = parse_selector("div.bdr_lg.group")?;
        let mut mangas = Vec::new();
        for section in doc.select(&section_selector) {
            let updated = section
                .select(&heading_selector)
                .any(|heading| jsoup_text(heading).contains("更新作品"));
            if !updated {
                continue;
            }
            for card in section.select(&card_selector) {
                mangas.push(card_to_smanga(card, &base)?);
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            let mut url = Url::parse(BASE_URL)
                .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
            url.set_path("/search");
            url.query_pairs_mut().append_pair("keyword", query);
            let (doc, base) = self.get_document(url.as_str()).await?;
            return Self::cards_page(&doc, &base);
        }
        let (kind, value) = category(filters);
        if kind == "search" {
            let mut url = Url::parse(BASE_URL)
                .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
            url.set_path("/search");
            url.query_pairs_mut().append_pair("id", &value);
            let (doc, base) = self.get_document(url.as_str()).await?;
            return Self::cards_page(&doc, &base);
        }
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        url.set_path("/series");
        url.query_pairs_mut().append_pair("completed", &value);
        let data: Option<SeriesList> = self.get_rsc(url.as_str(), &is_series_list).await?;
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let mut mangas = Vec::new();
        for entry in data
            .unwrap_or(SeriesList {
                card_list: Vec::new(),
            })
            .card_list
            .iter()
            .flatten()
        {
            mangas.push(entry.to_smanga(&base)?);
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let data: EpisodeProps = self
            .get_rsc(&Self::manga_url(&manga), &is_episode_props)
            .await?
            .ok_or_else(|| SourceError::Other("missing episode data".to_owned()))?;
        let hide_locked = self.is_hidden_locked();
        Ok(MangaUpdate {
            manga: data.to_smanga()?,
            chapters: data.chapters(hide_locked),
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
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let data: Option<EpisodeProps> = self
            .get_rsc(&format!("{BASE_URL}{}", chapter.url), &is_episode_props)
            .await?;
        match data {
            Some(props) => props.pages(),
            None => Err(SourceError::Other(
                "This chapter is not available.".to_owned(),
            )),
        }
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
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

    #[test]
    fn dates_use_tokyo_midnight() {
        assert_eq!(parse_date(Some("2026/12/04")), 1_796_310_000_000);
        assert_eq!(parse_date(Some("2026/12/03")), 1_796_223_600_000);
        assert_eq!(parse_date(Some("nope")), 0);
        assert_eq!(parse_date(None), 0);
    }

    #[test]
    fn whole_text_keeps_line_breaks() {
        assert_eq!(whole_text("a<br>b"), "a\nb");
        assert_eq!(whole_text("<p>a</p><p>b</p>"), "ab");
    }

    #[test]
    fn categories_map_to_their_requests() {
        let change = FilterChange {
            position: 0,
            select_state: Some(5),
            ..FilterChange::default()
        };
        assert_eq!(
            category(&[change]),
            ("search".to_owned(), "5625949039609423274".to_owned())
        );
        assert_eq!(category(&[]), ("series".to_owned(), String::new()));
    }
}
