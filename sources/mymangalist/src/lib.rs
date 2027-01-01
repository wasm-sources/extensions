#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;
mod parse;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use percent_encoding::percent_decode_str;
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use parse::{SelectData, chapter_date, filters_from_html, listing, manga_details, reader_pages};

const BASE_URL: &str = "https://www5.mymangalist.org";
const ROOT: &str = "https://www5.mymangalist.org/";
const SEARCH_URL: &str = "https://www5.mymangalist.org/advanced-search";

pub struct MyMangaList {
    info: SourceInfo,
    net: Net,
    filters: Mutex<Option<Vec<SelectData>>>,
}

#[derive(Deserialize)]
struct Chapters {
    group: ChapterGroup,
    next_offset: i32,
    has_more: bool,
}

#[derive(Deserialize)]
struct ChapterGroup {
    items: Vec<Chapter>,
}

#[derive(Deserialize)]
struct Chapter {
    label: String,
    href: String,
    published_date: Option<String>,
}

impl MyMangaList {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            info: SourceInfo {
                id: 623_462_228_636_558_691,
                name: "MyMangaList".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MyMangaList ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            filters: Mutex::new(None),
        }
    }

    async fn get(&self, url: &str, referer: &str) -> Result<Response, SourceError> {
        let url = Url::parse(url).map_err(|error| SourceError::Other(error.to_string()))?;
        let mut request = Request::get(url.as_str());
        request
            .headers
            .push(("Referer".to_owned(), referer.to_owned()));
        self.net.send(request).await?.success()
    }

    async fn browse(
        &self,
        page: i32,
        parameters: &[(&str, &str)],
    ) -> Result<MangasPage, SourceError> {
        let response = self.get(&search_url(page, parameters), ROOT).await?;
        listing(&response.text(), &response.url)
    }

    fn cached_filters(&self) -> Option<Vec<SelectData>> {
        self.filters.lock().ok().and_then(|cache| cache.clone())
    }

    async fn load_filters(&self) -> Result<Vec<SelectData>, SourceError> {
        let response = self.get(SEARCH_URL, ROOT).await?;
        let selects = filters_from_html(&response.text())?;
        if let Ok(mut cache) = self.filters.lock() {
            *cache = Some(selects.clone());
        }
        Ok(selects)
    }

    async fn chapters(
        &self,
        permalink: &str,
        title_url: &str,
    ) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = Vec::new();
        let mut offset = 0;
        loop {
            let query = encode_query([
                ("permalink", permalink),
                ("offset", &offset.to_string()),
                ("limit", "50"),
            ]);
            let url = format!("{BASE_URL}/api/titles/chapters.php?{query}");
            let response = self.get(&url, title_url).await?;
            let group: Chapters = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            chapters.extend(group.group.items.into_iter().map(|item| SChapter {
                url: format!("/{}", item.href),
                name: item.label,
                date_upload: chapter_date(item.published_date.as_deref()),
                ..SChapter::default()
            }));
            if !group.has_more {
                return Ok(chapters);
            }
            offset = group.next_offset;
        }
    }

    async fn details(&self, path: &str) -> Result<SManga, SourceError> {
        let response = self.get(&format!("{BASE_URL}{path}"), ROOT).await?;
        manga_details(&response.text(), &response.url, path)
    }
}

fn encode_query<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish()
        .replace('+', "%20")
}

fn search_url(page: i32, parameters: &[(&str, &str)]) -> String {
    let page = page.to_string();
    let query = encode_query(
        [("content_type", "Series")]
            .into_iter()
            .chain(parameters.iter().copied())
            .chain([("page", page.as_str())]),
    );
    format!("{SEARCH_URL}?{query}")
}

fn title_path(url: &Url) -> Option<String> {
    const DOMAIN: &str = "mymangalist.org";
    let host = url.host_str()?;
    if host != DOMAIN && !host.ends_with(".mymangalist.org") {
        return None;
    }
    let segment = percent_decode_str(url.path_segments()?.next()?).decode_utf8_lossy();
    let slug = segment.strip_prefix("t-").or_else(|| {
        let chapter = segment.strip_prefix("s-")?;
        Some(chapter.rsplit_once("--").map_or(chapter, |(slug, _)| slug))
    })?;
    Some(format!("/t-{slug}"))
}

#[async_trait]
impl Source for MyMangaList {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(selects) = self.cached_filters() {
            return Ok(selects.into_iter().map(SelectData::into_filter).collect());
        }
        let _preload = self.load_filters().await;
        Ok(vec![Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        }])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, &[("sort", "popular")]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, &[("sort", "newest")]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = match title_path(&url) {
                Some(path) => vec![self.details(&path).await?],
                None => Vec::new(),
            };
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let selects = match self.cached_filters() {
            Some(selects) => selects,
            None => self.load_filters().await.unwrap_or_default(),
        };
        let mut parameters = vec![("q", query.trim())];
        for (position, select) in selects.iter().enumerate() {
            let index = filters
                .iter()
                .find(|change| usize::try_from(change.position).ok() == Some(position))
                .and_then(|change| change.select_state)
                .and_then(|index| usize::try_from(index).ok())
                .unwrap_or(select.default);
            if let Some((_, value)) = select.options.get(index)
                && !value.is_empty()
            {
                parameters.push((&select.parameter, value));
            }
        }
        self.browse(page, &parameters).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(SourceError::Other(
                "getMangaUpdate called with nothing to fetch (fetchDetails=false, fetchChapters=false)".to_owned(),
            ));
        }
        let title_url = format!("{BASE_URL}{}", manga.url);
        let mut manga = if !fetch_details
            && manga
                .memo
                .get("permalink")
                .is_some_and(serde_json::Value::is_string)
        {
            manga
        } else {
            self.details(&manga.url).await?
        };
        manga.initialized = true;
        let chapters = if fetch_chapters {
            let permalink = manga
                .memo
                .get("permalink")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| SourceError::Other("Missing chapter permalink".to_owned()))?;
            self.chapters(permalink, &title_url).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga,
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
        let response = self
            .get(&format!("{BASE_URL}{}", chapter.url), ROOT)
            .await?;
        reader_pages(&response.text())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_thumbnail(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url, ROOT).await?.into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_search_in_site_parameter_order() {
        assert_eq!(
            search_url(3, &[("q", "A+B & C"), ("sort", "newest")]),
            format!("{SEARCH_URL}?content_type=Series&q=A%2BB%20%26%20C&sort=newest&page=3")
        );
    }

    #[test]
    fn deeplink_uses_last_chapter_separator() {
        let url = Url::parse("https://www2.mymangalist.org/s-a%2D%2Db--chapter-5").unwrap();
        assert_eq!(title_path(&url).as_deref(), Some("/t-a--b"));
        let url = Url::parse("https://mymangalist.org.example/t-a").unwrap();
        assert_eq!(title_path(&url), None);
    }
}
