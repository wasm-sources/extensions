#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod filters;
mod html;
mod parse;
mod query;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.mgeko.cc";
const SOURCE_ID: i64 = 734_865_402_529_567_092;
const PREF_HIDE_NSFW: &str = "pref_hide_nsfw";
const POPULAR_SORT: &str = "popular_all_time";
const LATEST_SORT: &str = "latest";

pub struct Mangarawclub {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    hide_nsfw: Mutex<bool>,
}

impl Mangarawclub {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangaGeko".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("MangaGeko ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            hide_nsfw: Mutex::new(false),
        }
    }

    fn safe_mode(&self) -> &'static str {
        if self.hide_nsfw.lock().is_ok_and(|guard| *guard) {
            "1"
        } else {
            "0"
        }
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.hide_nsfw.lock().is_ok_and(|guard| *guard);
        vec![Preference::SwitchPreference {
            key: Some(PREF_HIDE_NSFW.to_owned()),
            title: Some("Hide NSFW".to_owned()),
            summary: Some("Hides NSFW entries".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: false,
        }]
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn browse(&self, url: String) -> Result<MangasPage, SourceError> {
        let response: Response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        parse::browse_page(&response.text(), &base)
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

fn absolute(raw_url: &str) -> String {
    format!("{BASE_URL}{raw_url}")
}

fn browse_url(sort: &str, safe_mode: &str, page: i32) -> String {
    format!("{BASE_URL}/browse-comics/data/?page={page}&sort={sort}&safe_mode={safe_mode}")
}

fn autocomplete_url(query: &str, page: i32) -> String {
    format!(
        "{BASE_URL}/search/?search={}&results={page}",
        query::encode(query.trim())
    )
}

fn search_url(page: i32, query: &str, state: &filters::SearchState, safe_mode: &str) -> String {
    let mut url = format!(
        "{BASE_URL}/browse-comics/data/?sort={}&status={}&type={}",
        query::encode(&state.sort),
        query::encode(&state.status),
        query::encode(&state.work_type)
    );
    if let Some(value) = &state.min_chapters {
        url.push_str("&min_chapters=");
        url.push_str(&query::encode(value));
    }
    if let Some(value) = &state.max_chapters {
        url.push_str("&max_chapters=");
        url.push_str(&query::encode(value));
    }
    if let Some(value) = &state.min_rating {
        url.push_str("&min_rating=");
        url.push_str(&query::encode(value));
    }
    for extra in &state.extras {
        url.push('&');
        url.push_str(extra);
        url.push_str("=1");
    }
    url.push_str("&safe_mode=");
    url.push_str(safe_mode);
    url.push_str("&page=");
    url.push_str(&page.to_string());
    if !state.genres_in.is_empty() {
        url.push_str("&include_genres=");
        url.push_str(&query::encode(&state.genres_in.join(",")));
    }
    if !state.genres_ex.is_empty() {
        url.push_str("&exclude_genres=");
        url.push_str(&query::encode(&state.genres_ex.join(",")));
    }
    if !state.tags.is_empty() {
        url.push_str("&tags=");
        url.push_str(&query::encode(&state.tags.join(",")));
    }
    url.push_str("&q=");
    url.push_str(&query::encode(query));
    url
}

#[async_trait]
impl Source for Mangarawclub {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filter_list())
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
            && let Ok(mut guard) = self.hide_nsfw.lock()
        {
            *guard = checked;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(browse_url(POPULAR_SORT, self.safe_mode(), page))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(browse_url(LATEST_SORT, self.safe_mode(), page))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() && filters::changes_are_default(changes) {
            let (doc, base) = self.get_doc(autocomplete_url(query, page)).await?;
            return parse::autocomplete_page(&doc, &base);
        }
        let state = filters::SearchState::new(changes);
        self.browse(search_url(page, query, &state, self.safe_mode()))
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let updated_manga = if fetch_details {
            let (doc, base) = self.get_doc(absolute(&manga.url)).await?;
            parse::details(&doc, &base, &manga)?
        } else {
            manga.clone()
        };
        let updated_chapters = if fetch_chapters {
            let (doc, base) = self
                .get_doc(format!("{}all-chapters/", absolute(&manga.url)))
                .await?;
            parse::chapters(&doc, &base)?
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
        let manga_url = manga.map(|manga| absolute(&manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(absolute(&chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(absolute(&chapter.url)).await?;
        parse::pages(&doc, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        parse::image_url(page)
            .map(str::to_owned)
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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

    #[test]
    fn browse_urls_match_the_recorded_order() {
        assert_eq!(
            browse_url(POPULAR_SORT, "0", 2),
            "https://www.mgeko.cc/browse-comics/data/?page=2&sort=popular_all_time&safe_mode=0"
        );
        assert_eq!(
            browse_url(LATEST_SORT, "1", 1),
            "https://www.mgeko.cc/browse-comics/data/?page=1&sort=latest&safe_mode=1"
        );
    }

    #[test]
    fn autocomplete_url_encodes_the_trimmed_query() {
        assert_eq!(
            autocomplete_url("  love ", 2),
            "https://www.mgeko.cc/search/?search=love&results=2"
        );
        assert_eq!(
            autocomplete_url("a b", 1),
            "https://www.mgeko.cc/search/?search=a%20b&results=1"
        );
    }

    #[test]
    fn search_url_keeps_the_recorded_parameter_order() {
        let state = filters::SearchState::new(&[]);
        assert_eq!(
            search_url(1, "", &state, "0"),
            "https://www.mgeko.cc/browse-comics/data/?sort=latest&status=&type=&safe_mode=0&page=1&q="
        );
    }

    #[test]
    fn search_url_appends_genres_tags_and_extras_in_order() {
        let changes = vec![
            FilterChange {
                position: filters::GENRE_POSITION,
                group_change: Some(Box::new(FilterChange {
                    position: 0,
                    tri_state: Some(ext_common::api::TriState::Include),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
            FilterChange {
                position: filters::TAGS_POSITION,
                text_state: Some("a,b".to_owned()),
                ..FilterChange::default()
            },
            FilterChange {
                position: filters::EXTRAS_POSITION,
                group_change: Some(Box::new(FilterChange {
                    position: 0,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
        ];
        let state = filters::SearchState::new(&changes);
        assert_eq!(
            search_url(2, "x y", &state, "0"),
            "https://www.mgeko.cc/browse-comics/data/?sort=latest&status=&type=&only_completed=1&safe_mode=0&page=2&include_genres=Action&tags=a%2Cb&q=x%20y"
        );
    }
}
