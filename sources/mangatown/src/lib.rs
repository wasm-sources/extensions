#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod filters;
mod html;
mod parse;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.mangatown.com";
const SOURCE_ID: i64 = 2_703_831_045_012_166_262;

pub struct Mangatown {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl Mangatown {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Mangatown".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Mangatown ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn listing(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        parse::listing(&doc, &base)
    }
}

fn search_url(page: i32, query: &str, state: &filters::SearchState) -> String {
    let mut url = format!("{BASE_URL}/search?page={page}");
    let mut push = |name: &str, value: &str| {
        url.push('&');
        url.push_str(&html::encode_query(name));
        url.push('=');
        url.push_str(&html::encode_query(value));
    };
    if !query.is_empty() {
        push("name", query);
        push("name_method", &state.title_method);
    }
    if !state.author.is_empty() {
        push("author", &state.author);
        push("author_method", &state.author_method);
    }
    if !state.artist.is_empty() {
        push("artist", &state.artist);
        push("artist_method", &state.artist_method);
    }
    if !state.demographic.is_empty() {
        push("demographic", &state.demographic);
    }
    for (genre, value) in &state.genres {
        push(&format!("genres[{genre}]"), value);
    }
    if !state.status.is_empty() {
        push("is_completed", &state.status);
    }
    if !state.released.is_empty() {
        push("released", &state.released);
        push("released_method", &state.released_method);
    }
    if !state.rating.is_empty() {
        push("rating", &state.rating);
        push("rating_method", &state.rating_method);
    }
    url
}

#[async_trait]
impl Source for Mangatown {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filter_list())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(format!("{BASE_URL}/directory/0-0-0-0-0-0/{page}.htm"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(format!("{BASE_URL}/latest/{page}.htm")).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let state = filters::SearchState::new(changes);
        self.listing(search_url(page, query, &state)).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
        let now = (self.now)();
        let details = parse::details(&doc, &base)?;
        let chapters = parse::chapters(&doc, &base, now)?;
        Ok(MangaUpdate {
            manga: details,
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
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        parse::pages(&doc, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        let (doc, base) = self.get_doc(page.url.clone()).await?;
        parse::image_url(&doc, &base).ok_or_else(|| SourceError::Other("Page not found".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match page.image_url.as_deref().filter(|url| !url.is_empty()) {
            Some(url) => url.to_owned(),
            None => self.image_url(page).await?,
        };
        let fetched = self
            .net
            .send(Request::get(&url))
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
    fn search_url_order_matches_the_original_builder() {
        let state = filters::SearchState::new(&[]);
        assert_eq!(
            search_url(1, "", &state),
            "https://www.mangatown.com/search?page=1"
        );
        assert_eq!(
            search_url(2, "love", &state),
            "https://www.mangatown.com/search?page=2&name=love&name_method=cw"
        );
    }

    #[test]
    fn search_url_encodes_genre_parameter_names() {
        let mut state = filters::SearchState::new(&[]);
        state.genres = vec![("4 Koma", "1"), ("Action", "2")];
        state.status = "1".to_owned();
        assert_eq!(
            search_url(1, "", &state),
            "https://www.mangatown.com/search?page=1&genres%5B4%20Koma%5D=1&genres%5BAction%5D=2&is_completed=1"
        );
    }

    #[test]
    fn search_url_adds_author_and_artist_with_their_methods() {
        let mut state = filters::SearchState::new(&[]);
        state.author = "Mad Snail".to_owned();
        state.artist = "Mad Snail".to_owned();
        state.artist_method = "bw".to_owned();
        assert_eq!(
            search_url(1, "", &state),
            "https://www.mangatown.com/search?page=1&author=Mad%20Snail&author_method=cw&artist=Mad%20Snail&artist_method=bw"
        );
    }
}
