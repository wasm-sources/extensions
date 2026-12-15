mod description;
mod dto;
mod filters;
mod parse;
mod prefs;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Datelike, Utc};
use dto::{BrowseComic, ChapterList, ComicData, Data, Metadata, PageListData, SearchResponse};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, RateLimit, Request, Response};
use scraper::{Html, Selector};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const NAME: &str = "Comick (Unoriginal)";
const SOURCE_ID: i64 = 4_972_933_717_624_256_217;
const BASE_URLS: [&str; 2] = ["https://comick.live", "https://comick.art"];
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const RETRY_LIMIT: u32 = 10;
const RETRY_DELAY: Duration = Duration::from_millis(500);

type CursorSlot = fn(&mut State) -> &mut Cursor;

#[derive(Clone, Default)]
enum Cursor {
    #[default]
    Unknown,
    Next(String),
    End,
}

struct State {
    mirror: usize,
    languages: Vec<String>,
    latest_cursor: Cursor,
    search_cursor: Cursor,
    metadata: Option<Metadata>,
}

impl State {
    fn new() -> Self {
        Self {
            mirror: 0,
            languages: prefs::default_languages(),
            latest_cursor: Cursor::Unknown,
            search_cursor: Cursor::Unknown,
            metadata: None,
        }
    }
}

fn latest_slot(state: &mut State) -> &mut Cursor {
    &mut state.latest_cursor
}

fn search_slot(state: &mut State) -> &mut Cursor {
    &mut state.search_cursor
}

pub struct Comicklive {
    info: SourceInfo,
    net: Net,
    now: Clock,
    rate: RateLimit,
    state: Mutex<State>,
}

impl Comicklive {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URLS[0].to_owned()),
                home_url: Some(BASE_URLS[0].to_owned()),
            },
            net,
            now,
            rate: RateLimit::default(),
            state: Mutex::new(State::new()),
        }
    }

    fn with_state<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut state)
    }

    fn base(&self) -> &'static str {
        let mirror = self.with_state(|state| state.mirror);
        BASE_URLS[mirror.min(BASE_URLS.len() - 1)]
    }

    fn endpoint(&self, path: &str) -> String {
        format!("{}{path}", self.base())
    }

    fn year(&self) -> i32 {
        DateTime::<Utc>::from_timestamp_millis((self.now)()).map_or(0, |date| date.year())
    }

    fn cached_metadata(&self) -> Option<Metadata> {
        self.with_state(|state| state.metadata.clone())
    }

    async fn send(&self, url: &str) -> Result<Response, SourceError> {
        self.rate.wait(2, 1);
        self.send_retrying(url).await
    }

    async fn send_retrying(&self, url: &str) -> Result<Response, SourceError> {
        let mut response = self.net.send(Request::get(url)).await?;
        let mut retries = 0;
        while response.code == 429 && retries < RETRY_LIMIT {
            retries += 1;
            tokio::time::sleep(RETRY_DELAY).await;
            response = self.net.send(Request::get(url)).await?;
        }
        Ok(response)
    }

    async fn text(&self, url: &str) -> Result<String, SourceError> {
        let response = self.send(url).await?.success()?;
        Ok(String::from_utf8_lossy(&response.body).into_owned())
    }

    async fn json<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        parse_json(&self.text(url).await?)
    }

    async fn document(&self, url: &str) -> Result<Html, SourceError> {
        Ok(Html::parse_document(&self.text(url).await?))
    }

    async fn load_metadata(&self) {
        let url = self.endpoint("/api/metadata");
        if let Ok(metadata) = self.json::<Metadata>(&url).await {
            self.with_state(|state| state.metadata = Some(metadata));
        }
    }

    async fn details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let url = self.endpoint(&format!("/comic/{}", manga.url));
        let html = self.document(&url).await?;
        let data: ComicData = parse_json(&element_text(&html, "#comic-data")?)?;
        Ok(parse::details(data))
    }

    async fn chapter_list(&self, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let languages = self.with_state(|state| state.languages.clone());
        let base = self.endpoint(&format!("/api/comics/{slug}/chapter-list"));
        let url = match languages.as_slice() {
            [only] => with_query(&base, [("lang", only.as_str())])?,
            _ => base,
        };
        let first: ChapterList = self.json(&url).await?;
        let mut chapters = first.data;
        for page in 2..=first.pagination.last_page {
            let page_url = with_query(&url, [("page", page.to_string())])?;
            let next: ChapterList = self.json(&page_url).await?;
            chapters.extend(next.data);
        }
        Ok(chapters
            .into_iter()
            .filter(|chapter| languages.is_empty() || languages.contains(&chapter.lang))
            .map(|chapter| parse::chapter(slug, &chapter))
            .collect())
    }

    async fn listing<F>(
        &self,
        page: i32,
        slot: CursorSlot,
        build: &F,
    ) -> Result<MangasPage, SourceError>
    where
        F: Fn(i32, Option<&str>) -> Result<String, SourceError> + Sync,
    {
        if page > 1 && self.with_state(|state| matches!(slot(state), Cursor::Unknown)) {
            for previous in 1..page {
                self.fetch_listing(previous, slot, build).await?;
            }
        }
        self.fetch_listing(page, slot, build).await
    }

    async fn fetch_listing<F>(
        &self,
        page: i32,
        slot: CursorSlot,
        build: &F,
    ) -> Result<MangasPage, SourceError>
    where
        F: Fn(i32, Option<&str>) -> Result<String, SourceError> + Sync,
    {
        let cursor = if page == 1 {
            None
        } else {
            match self.with_state(|state| slot(state).clone()) {
                Cursor::Next(cursor) => Some(cursor),
                Cursor::Unknown | Cursor::End => {
                    return Err(SourceError::Other(format!(
                        "Can't load page {page} before page 1"
                    )));
                }
            }
        };
        let url = build(page, cursor.as_deref())?;
        let response: SearchResponse = self.json(&url).await?;
        let has_next_page = response.next_cursor.is_some();
        let mangas = response.data.into_iter().map(parse::browse).collect();
        self.with_state(|state| {
            *slot(state) = response.next_cursor.map_or(Cursor::End, Cursor::Next);
        });
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn preference_list(&self) -> Vec<Preference> {
        let (mirror, languages) = self.with_state(|state| (state.mirror, state.languages.clone()));
        prefs::preferences(mirror, &languages)
    }
}

fn parse_json<T: DeserializeOwned>(text: &str) -> Result<T, SourceError> {
    serde_json::from_str(text).map_err(|error| SourceError::Other(format!("parse json: {error}")))
}

fn element_text(html: &Html, css: &str) -> Result<String, SourceError> {
    let selector = Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("selector {css}: {error:?}")))?;
    html.select(&selector)
        .next()
        .map(|element| element.text().collect())
        .ok_or_else(|| SourceError::Other(format!("missing element {css}")))
}

fn with_query<K, V, I>(url: &str, pairs: I) -> Result<String, SourceError>
where
    K: AsRef<str>,
    V: AsRef<str>,
    I: IntoIterator<Item = (K, V)>,
{
    let pairs: Vec<(K, V)> = pairs.into_iter().collect();
    if pairs.is_empty() {
        return Ok(url.to_owned());
    }
    let mut parsed = Url::parse(url)
        .map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))?;
    parsed.query_pairs_mut().extend_pairs(pairs);
    if let Some(query) = parsed.query().map(|query| query.replace('+', "%20")) {
        parsed.set_query(Some(&query));
    }
    Ok(parsed.into())
}

fn popular_window(page: i32) -> Result<(&'static str, &'static str), SourceError> {
    let days = match page {
        1 | 4 => "7",
        2 | 5 => "30",
        3 | 6 => "90",
        _ => return Err(SourceError::Unsupported),
    };
    let kind = if page <= 3 {
        "follow"
    } else {
        "most_follow_new"
    };
    Ok((days, kind))
}

#[async_trait]
impl Source for Comicklive {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(metadata) = self.cached_metadata() {
            return Ok(filters::build(Some(&metadata), self.year()));
        }
        let mut filters = filters::build(None, self.year());
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
        self.load_metadata().await;
        Ok(filters)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preference_list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.with_state(|state| match (position, value) {
            (0, PrefValue::Text(mirror)) => state.mirror = mirror.parse().unwrap_or(0),
            (1, PrefValue::Multi(languages)) => state.languages = languages,
            _ => {}
        });
        Ok(self.preference_list())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (days, kind) = popular_window(page)?;
        let url = with_query(
            &self.endpoint("/api/comics/top"),
            [("day", days), ("type", kind)],
        )?;
        let data: Data<Vec<BrowseComic>> = self.json(&url).await?;
        Ok(MangasPage {
            mangas: data.data.into_iter().map(parse::browse).collect(),
            has_next_page: page < 6,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let build = |page: i32, cursor: Option<&str>| {
            let mut pairs = vec![("order", "new".to_owned()), ("page", page.to_string())];
            pairs.extend(cursor.map(|cursor| ("cursor", cursor.to_owned())));
            with_query(&self.endpoint("/api/chapters/latest"), pairs)
        };
        self.listing(page, latest_slot, &build).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let metadata = self.cached_metadata();
        let year = self.year();
        let build = |_page: i32, cursor: Option<&str>| {
            let params = filters::search_params(
                filters,
                metadata.as_ref(),
                year,
                query,
                cursor.map(str::to_owned),
            )?;
            with_query(&self.endpoint("/api/search"), params)
        };
        self.listing(page, search_slot, &build).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga.url.clone();
        let updated = if fetch_details {
            self.details(&manga).await?
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            self.chapter_list(&slug).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.base();
        let manga_url = manga.map(|manga| format!("{base}/comic/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let html = self.document(&self.endpoint(&chapter.url)).await?;
        let data: PageListData = parse_json(&element_text(&html, "#sv-data")?)?;
        Ok(parse::pages(data))
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Err(SourceError::Unsupported),
        }
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.send(&url).await?.success()?.into_fetched();
        if let Some(tx) = progress {
            let _ = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.send_retrying(url).await?.success()?.into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::with_query;

    #[test]
    fn query_values_encode_spaces_as_percent_twenty() {
        let url = with_query(
            "https://comick.live/api/search",
            [("q", "a b+c"), ("type", "comic")],
        );
        assert_eq!(
            url.ok().as_deref(),
            Some("https://comick.live/api/search?q=a%20b%2Bc&type=comic")
        );
    }

    #[test]
    fn empty_query_leaves_the_url_untouched() {
        let url = with_query(
            "https://comick.live/api/metadata",
            Vec::<(&str, &str)>::new(),
        );
        assert_eq!(
            url.ok().as_deref(),
            Some("https://comick.live/api/metadata")
        );
    }
}
