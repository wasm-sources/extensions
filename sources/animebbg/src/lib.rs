mod filters;
mod html;
mod markdown;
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

use crate::filters::{FACETS, checked_values, filters, sort_value};
use crate::html::{doc_base_url, resolve_href};
use crate::parse::{has_next_page, parse_chapters, parse_details, parse_list, parse_pages};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://animebbg.net";
const SOURCE_ID: i64 = 6_594_879_625_133_134_594;

pub struct AnimeBbg {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl AnimeBbg {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "AnimeBbg".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("AnimeBbg ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    fn encode_query(value: &str) -> String {
        let mut out = String::new();
        for byte in value.bytes() {
            match byte {
                b'A'..=b'Z'
                | b'a'..=b'z'
                | b'0'..=b'9'
                | b'-'
                | b'.'
                | b'_'
                | b'~'
                | b'!'
                | b'$'
                | b'*'
                | b'+'
                | b','
                | b';'
                | b':'
                | b'@'
                | b'/'
                | b'?' => out.push(char::from(byte)),
                b' ' => out.push_str("%20"),
                _ => {
                    out.push('%');
                    out.push(
                        char::from_digit(u32::from(byte >> 4), 16)
                            .unwrap_or('0')
                            .to_ascii_uppercase(),
                    );
                    out.push(
                        char::from_digit(u32::from(byte & 0x0F), 16)
                            .unwrap_or('0')
                            .to_ascii_uppercase(),
                    );
                }
            }
        }
        out
    }

    fn search_url(page: i32, query: &str, changes: &[FilterChange]) -> String {
        let mut params: Vec<String> = Vec::new();
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            params.push(format!("q={}", Self::encode_query(trimmed)));
        }
        for (position, parameter, table) in FACETS {
            for value in checked_values(changes, *position, table) {
                params.push(format!("{parameter}[]={value}"));
            }
        }
        params.push(format!("order={}", sort_value(changes)));
        params.push("adult=1".to_owned());
        params.push(format!("page={page}"));
        format!("{BASE_URL}/obras/buscar/?{}", params.join("&"))
    }

    fn manga_web_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_web_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn fetch_doc(&self, url: &str) -> Result<(Html, String), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url);
        Ok((doc, base))
    }

    async fn parse_list_at(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.fetch_doc(url).await?;
        parse_list(&doc, &base)
    }

    async fn chapter_pages(
        &self,
        manga_url: &str,
        mut chapters: Vec<SChapter>,
        mut has_next: bool,
    ) -> Result<Vec<SChapter>, SourceError> {
        let mut page = 1;
        while has_next {
            page += 1;
            let pane_url = format!("{}?page={page}", resolve_href(manga_url, "capitulos"));
            let (pane_doc, pane_base) = self.fetch_doc(&pane_url).await?;
            chapters.extend(parse_chapters(&pane_doc, &pane_base)?);
            has_next = has_next_page(&pane_doc)?;
        }
        Ok(chapters)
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
impl Source for AnimeBbg {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters())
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::search_url(page, "", &[]);
        self.parse_list_at(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/obras/?order=updated&page={page}");
        self.parse_list_at(&url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = Self::search_url(page, query, filters);
        self.parse_list_at(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = Self::manga_web_url(&manga);
        let (mut details, chapters, has_next) = {
            let (doc, base) = self.fetch_doc(&url).await?;
            let details = parse_details(&doc, &base, &manga.url)?;
            let chapters = if fetch_chapters {
                parse_chapters(&doc, &base)?
            } else {
                Vec::new()
            };
            let has_next = fetch_chapters && has_next_page(&doc)?;
            (details, chapters, has_next)
        };
        details.initialized = true;
        let chapters = if fetch_chapters {
            self.chapter_pages(&url, chapters, has_next).await?
        } else {
            Vec::new()
        };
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
        let manga_url = manga.map(Self::manga_web_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_web_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.fetch_doc(&Self::chapter_web_url(chapter)).await?;
        Ok(parse_pages(&doc, &base)?
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Err(SourceError::Other("missing page image".to_owned())),
        }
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
    fn search_urls_follow_the_original_parameter_order() {
        assert_eq!(
            AnimeBbg::search_url(1, "", &[]),
            "https://animebbg.net/obras/buscar/?order=follows&adult=1&page=1"
        );
        assert_eq!(
            AnimeBbg::search_url(
                2,
                " love ",
                &[FilterChange {
                    position: 0,
                    select_state: Some(3),
                    ..FilterChange::default()
                }]
            ),
            "https://animebbg.net/obras/buscar/?q=love&order=newest&adult=1&page=2"
        );
    }

    #[test]
    fn facet_changes_are_added_after_the_query() {
        let change = FilterChange {
            position: 4,
            group_change: Some(Box::new(FilterChange {
                position: 1,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        assert_eq!(
            AnimeBbg::search_url(1, "", &[change]),
            "https://animebbg.net/obras/buscar/?status[]=completed&order=follows&adult=1&page=1"
        );
    }
}
