#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod filters;
mod settings;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use scraper::{ElementRef, Html, Selector};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;

use crate::dto::{Chapter, ChapterDetail, ListResponse, Manga};
use crate::settings::{Settings, api_url};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://suicaodex.com";
const SOURCE_ID: i64 = 7_951_014_720_451_165_454;
const PAGE_SIZE: &str = "36";
const CHAPTER_LIMIT: &str = "100";

const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

pub struct SuicaoDex {
    info: SourceInfo,
    net: Net,
    settings: Settings,
}

impl SuicaoDex {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "SuicaoDex".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("SuicaoDex ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            settings: Settings::new(BASE_URL),
        }
    }

    fn base_url(&self) -> String {
        self.settings.base_url()
    }

    fn api_url(&self) -> String {
        api_url(&self.settings.base_url())
    }

    fn encode(value: &str) -> String {
        utf8_percent_encode(value, OKHTTP_QUERY_SET).to_string()
    }

    fn query(path: &str, params: &[(&str, String)]) -> String {
        if params.is_empty() {
            return path.to_owned();
        }
        let query = params
            .iter()
            .map(|(key, value)| format!("{}={}", Self::encode(key), Self::encode(value)))
            .collect::<Vec<_>>()
            .join("&");
        format!("{path}?{query}")
    }

    async fn get<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let body = self.net.send(Request::get(url)).await?.success()?.text();
        serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn search_manga(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
        latest: bool,
    ) -> Result<MangasPage, SourceError> {
        let (sort, direction) = filters::sort(changes);
        let mut params: Vec<(&str, String)> = vec![
            ("page", page.to_string()),
            ("limit", PAGE_SIZE.to_owned()),
            ("sort", sort.to_owned()),
            ("direction", direction.to_owned()),
            ("hasChapter", filters::has_chapter(changes).to_owned()),
        ];
        if !query.trim().is_empty() {
            params.push(("q", query.to_owned()));
        }
        if let Some(status) = filters::status(changes) {
            params.push(("status", status.to_owned()));
        }
        if let Some(year) = filters::year(changes) {
            params.push(("year", year));
        }
        for id in filters::uuids(changes, filters::AUTHOR_POSITION) {
            params.push(("author", id));
        }
        for id in filters::uuids(changes, filters::ARTIST_POSITION) {
            params.push(("artist", id));
        }
        params.push(("includeTagMode", "and".to_owned()));
        params.push((
            "excludeTagMode",
            if latest { "or" } else { "and" }.to_owned(),
        ));
        let url = format!("{}/v1/manga{}", self.api_url(), Self::query("", &params));
        let response: ListResponse<Manga> = self.get(&url).await?;
        let has_next_page = response.meta.has_next();
        Ok(MangasPage {
            mangas: response.data.iter().map(Manga::to_list_smanga).collect(),
            has_next_page,
        })
    }

    async fn fetch_all_chapters(&self, manga_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let url = |page: i32| {
            format!(
                "{}/v1/manga/{manga_id}/chapters{}",
                self.api_url(),
                Self::query(
                    "",
                    &[
                        ("language", "vi".to_owned()),
                        ("page", page.to_string()),
                        ("limit", CHAPTER_LIMIT.to_owned()),
                    ]
                )
            )
        };
        let first: ListResponse<Chapter> = self.get(&url(1)).await?;
        let mut chapters: Vec<SChapter> = first.data.iter().map(Chapter::to_schapter).collect();
        let total_pages = first.meta.total_pages();
        for page in 2..=total_pages {
            let next: ListResponse<Chapter> = self.get(&url(page)).await?;
            chapters.extend(next.data.iter().map(Chapter::to_schapter));
        }
        Ok(chapters)
    }

    async fn popular_page(&self) -> Result<MangasPage, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{}/", self.base_url())))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let Some(section) = first(&doc, "section[aria-labelledby=home-manga-ranking-heading]")
        else {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        };
        let entry_sel = selector(r#"ol > li > a[href^="/manga/"]"#)?;
        let mut mangas = Vec::new();
        for element in section.select(&entry_sel) {
            let Some(href) = attr_or_null(element, "href") else {
                continue;
            };
            let Some(id) = href.strip_prefix("/manga/") else {
                continue;
            };
            let mut path = id.split(['?', '#']).next().unwrap_or_default().split('/');
            let Some(id) = path.next().filter(|s| !s.is_empty()) else {
                continue;
            };
            let slug = path.next().filter(|s| !s.is_empty());
            let Some(title) = ranking_title(element)? else {
                continue;
            };
            mangas.push(SManga {
                url: id.to_owned(),
                title: Some(title),
                thumbnail_url: element
                    .select(&selector("img")?)
                    .next()
                    .and_then(|image| attr_or_null(image, "src").map(str::to_owned)),
                memo: slug.map_or_default(slug_memo),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }
}

fn manga_url(base: &str, manga: &SManga) -> String {
    let slug = manga
        .memo
        .get("slug")
        .and_then(serde_json::Value::as_str)
        .map_or_else(String::new, |slug| format!("/{slug}"));
    format!("{base}/manga/{}{slug}", manga.url)
}

fn slug_memo(slug: &str) -> serde_json::Map<String, serde_json::Value> {
    let mut memo = serde_json::Map::new();
    memo.insert("slug".to_owned(), serde_json::Value::from(slug.to_owned()));
    memo
}

fn ranking_title(element: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    if let Some(alt) = element
        .select(&selector("img")?)
        .next()
        .and_then(|image| attr_or_null(image, "alt"))
    {
        return Ok(Some(
            alt.strip_prefix("Bìa truyện ").unwrap_or(alt).to_owned(),
        ));
    }
    Ok(jsoup_text_option(
        element.select(&selector("span.line-clamp-2")?).next(),
    ))
}

fn jsoup_text_option(element: Option<ElementRef<'_>>) -> Option<String> {
    element.map(|element| {
        element
            .text()
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    })
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn first<'a>(doc: &'a Html, css: &str) -> Option<ElementRef<'a>> {
    doc.select(&Selector::parse(css).ok()?).next()
}

fn attr_or_null<'a>(element: ElementRef<'a>, name: &str) -> Option<&'a str> {
    element
        .attr(name)
        .filter(|value| !value.trim().is_empty())
        .map(str::trim)
}

#[async_trait]
impl Source for SuicaoDex {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filters())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.settings.preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.settings.set(position, value);
        Ok(self.settings.preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        if page > 1 {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        self.popular_page().await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_manga(page, "", &[], true).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.search_manga(page, query, changes, false).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = if fetch_details {
            let response: Manga = self
                .get(&format!("{}/v1/manga/{}", self.api_url(), manga.url))
                .await?;
            response.to_smanga()
        } else {
            manga
        };
        let updated_chapters = if fetch_chapters {
            self.fetch_all_chapters(&details.url).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: SManga {
                initialized: true,
                ..details
            },
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.base_url();
        let manga_url = manga.map(|manga| manga_url(&base, manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}/chapter/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response: ChapterDetail = self
            .get(&format!("{}/v1/chapters/{}", self.api_url(), chapter.url))
            .await?;
        Ok(response.into_pages())
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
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
    fn query_strings_keep_the_original_parameter_order() {
        assert_eq!(
            SuicaoDex::query(
                "/v1/manga",
                &[
                    ("page", "1".to_owned()),
                    ("limit", "36".to_owned()),
                    ("sort", "latestChapter".to_owned()),
                    ("direction", "desc".to_owned()),
                    ("hasChapter", "true".to_owned()),
                    ("includeTagMode", "and".to_owned()),
                    ("excludeTagMode", "or".to_owned()),
                ]
            ),
            "/v1/manga?page=1&limit=36&sort=latestChapter&direction=desc&hasChapter=true&includeTagMode=and&excludeTagMode=or"
        );
    }

    #[test]
    fn ranking_entries_are_parsed_from_the_homepage() {
        let html = r#"
            <section aria-labelledby="home-manga-ranking-heading">
              <ol class="list">
                <li><a href="/manga/abc-123/some-slug">
                  <img alt="Bìa truyện Real Title" src="https://i.example/c.webp">
                </a></li>
                <li><a href="/manga/def-456"><span class="line-clamp-2"> Span Title </span></a></li>
                <li><a href="/chapter/x">ignored</a></li>
              </ol>
            </section>"#;
        let doc = Html::parse_document(html);
        let section = first(&doc, "section[aria-labelledby=home-manga-ranking-heading]").unwrap();
        let entries: Vec<&str> = section
            .select(&selector(r#"ol > li > a[href^="/manga/"]"#).unwrap())
            .filter_map(|element| attr_or_null(element, "href"))
            .collect();
        assert_eq!(entries, vec!["/manga/abc-123/some-slug", "/manga/def-456"]);
        let titled = section
            .select(&selector("a").unwrap())
            .next()
            .map(|element| ranking_title(element).unwrap().unwrap());
        assert_eq!(titled.as_deref(), Some("Real Title"));
    }

    #[test]
    fn manga_urls_append_the_memo_slug_when_present() {
        let mut manga = SManga {
            url: "abc-123".to_owned(),
            ..SManga::default()
        };
        assert_eq!(
            manga_url("https://suicaodex.com", &manga),
            "https://suicaodex.com/manga/abc-123"
        );
        manga.memo = slug_memo("some-slug");
        assert_eq!(
            manga_url("https://suicaodex.com", &manga),
            "https://suicaodex.com/manga/abc-123/some-slug"
        );
    }
}
