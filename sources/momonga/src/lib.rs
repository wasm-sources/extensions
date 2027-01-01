mod html;
mod parse;

#[cfg(target_arch = "wasm32")]
mod wasm;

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

use crate::html::base_url_of;
use crate::parse::{
    add_segments, parse_chapter, parse_details, parse_manga_list, parse_page_list, post_url,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://momon-ga.la";
const SOURCE_ID: i64 = 5_332_628_982_027_198_645;
const CATEGORY_FILTER: &str = "カテゴリーグループ";

const CATEGORIES: &[(&str, &str); 5] = &[
    ("人気", "popularity"),
    ("同人誌", "fanzine"),
    ("商業誌", "magazine"),
    ("急上昇", "trend"),
    ("高評価", "rated"),
];

pub struct MomonGA {
    info: SourceInfo,
    net: Net,
}

impl MomonGA {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let display_name = format!("momon:GA ({})", lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "momon:GA".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name,
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = base_url_of(&response.url)?;
        Ok((Html::parse_document(&response.text()), base))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn category_path(filters: &[FilterChange]) -> &'static str {
        let state = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .unwrap_or(0);
        usize::try_from(state)
            .ok()
            .and_then(|index| CATEGORIES.get(index))
            .map_or(CATEGORIES[0].1, |(_, path)| *path)
    }

    fn search_url(page: i32, query: &str, path: &str) -> Result<String, SourceError> {
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        if query.is_empty() {
            if page > 1 {
                add_segments(&mut url, &format!("{path}/page/{page}/"))?;
            } else {
                add_segments(&mut url, &format!("{path}/"))?;
            }
        } else {
            if page > 1 {
                add_segments(&mut url, &format!("page/{page}/"))?;
            }
            url.query_pairs_mut().append_pair("s", query);
        }
        Ok(url.into())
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

#[async_trait]
impl Source for MomonGA {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: CATEGORY_FILTER.to_owned(),
            values: CATEGORIES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        }])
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
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/popularity/")).await?;
        parse_manga_list(&doc, &base)
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let path = Self::category_path(filters);
        let url = Self::search_url(page, query, path)?;
        let (doc, base) = self.get_doc(&url).await?;
        parse_manga_list(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::manga_url(&manga)))
            .await?
            .success()?;
        let base = base_url_of(&response.url)?;
        let chapter_url = post_url(&base);
        let doc = Html::parse_document(&response.text());
        let mut details = parse_details(&doc, &base, chapter_url.clone())?;
        details.initialized = true;
        let chapter = parse_chapter(&doc, chapter_url)?;
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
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
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        parse_page_list(&doc, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))?;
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
    use crate::parse::parse_post_date;

    #[test]
    fn search_urls_use_the_query_or_the_category_path() {
        assert_eq!(
            MomonGA::search_url(1, "love", "fanzine").ok().as_deref(),
            Some("https://momon-ga.la/?s=love")
        );
        assert_eq!(
            MomonGA::search_url(2, "love", "fanzine").ok().as_deref(),
            Some("https://momon-ga.la/page/2/?s=love")
        );
        assert_eq!(
            MomonGA::search_url(1, "", "fanzine").ok().as_deref(),
            Some("https://momon-ga.la/fanzine/")
        );
        assert_eq!(
            MomonGA::search_url(3, "", "trend").ok().as_deref(),
            Some("https://momon-ga.la/trend/page/3/")
        );
    }

    #[test]
    fn post_dates_are_tokyo_wall_clock_times() {
        assert_eq!(parse_post_date("2025年10月10日5時"), 1_760_040_000_000);
        assert_eq!(parse_post_date("nonsense"), 0);
    }
}
