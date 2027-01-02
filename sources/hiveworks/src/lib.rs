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
use ext_common::{Net, Request, Response};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::select_all;
use crate::parse::UNSUPPORTED;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hiveworkscomics.com";
const LICENSED: i32 = 3;

pub struct Hiveworks {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl Hiveworks {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 6_620_819_060_709_781_499,
                name: "Hiveworks Comics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Hiveworks Comics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn send(&self, url: String) -> Result<Response, SourceError> {
        self.net.send(Request::get(url)).await
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.send(url).await?.success()?;
        parse_response(&response)
    }

    async fn get_with_errors(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.send(url).await?;
        if response.code == 404 {
            return Err(SourceError::Other(UNSUPPORTED.to_owned()));
        }
        if !(200..300).contains(&response.code) {
            return Err(SourceError::Other(format!(
                "HiveWorks Comics HTTP Error {}",
                response.code
            )));
        }
        parse_response(&response)
    }

    async fn fetch_manga_details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let (doc, base) = self.get_with_errors(format!("{BASE_URL}/")).await?;
        Ok(parse::find_block(&doc, &base, &manga.url)?.unwrap_or_else(|| manga.clone()))
    }

    async fn fetch_chapter_list(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        if manga.status == LICENSED {
            return Err(SourceError::Other(
                "Licensed - No chapters to show".to_owned(),
            ));
        }
        let uri = chapter_list_uri(&manga.url)?;
        let (doc, base) = self.get_with_errors(uri).await?;
        let now = (self.now)();
        let url = base.as_str();
        if url.contains("witchycomic") {
            return parse::witchy_chapters(&doc, now)
                .map(|chapters| retain_and_reverse(chapters, "page-"));
        }
        if url.contains("sssscomic") {
            return parse::ssss_chapters(&doc, &base, now)
                .map(|chapters| retain_and_reverse(chapters, "page"));
        }
        if url.contains("awkwardzombie") {
            return parse::awkward_chapters(&doc, &base);
        }
        let mut chapters = parse::default_chapters(&doc)?;
        if url.contains("checkpleasecomic") {
            chapters.retain(|chapter| chapter.name.ends_with("01") || chapter.name.ends_with(" 1"));
        }
        chapters.reverse();
        Ok(chapters)
    }
}

fn retain_and_reverse(mut chapters: Vec<SChapter>, needle: &str) -> Vec<SChapter> {
    chapters.retain(|chapter| chapter.url.contains(needle));
    chapters.reverse();
    chapters
}

fn parse_response(response: &Response) -> Result<(Html, Url), SourceError> {
    let base = Url::parse(&response.url)
        .map_err(|error| SourceError::Other(format!("response url: {error}")))?;
    Ok((Html::parse_document(&response.text()), base))
}

fn chapter_list_uri(manga_url: &str) -> Result<String, SourceError> {
    let mut uri =
        Url::parse(manga_url).map_err(|error| SourceError::Other(format!("manga url: {error}")))?;
    let text = uri.as_str().to_owned();
    if text.contains("sssscomic") {
        uri.query_pairs_mut().append_pair("id", "archive");
    } else if text.contains("awkwardzombie") {
        push_segments(&mut uri, &["awkward-zombie", "archive"])?;
    } else if text.contains("smbc-comics") {
        return Err(SourceError::Other(
            "Migrate to the Saturday Morning Breakfast Comics extension to read this comic"
                .to_owned(),
        ));
    } else {
        push_segments(&mut uri, &["comic", "archive"])?;
    }
    Ok(uri.to_string())
}

fn push_segments(uri: &mut Url, segments: &[&str]) -> Result<(), SourceError> {
    let mut path = uri
        .path_segments_mut()
        .map_err(|()| SourceError::Other("manga url cannot take path segments".to_owned()))?;
    path.extend(segments);
    Ok(())
}

fn request_url(uri: &str) -> String {
    Url::parse(uri).map_or_else(|_| uri.to_owned(), String::from)
}

#[async_trait]
impl Source for Hiveworks {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filter_list())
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
        let (doc, base) = self.get_document(format!("{BASE_URL}/")).await?;
        parse::comic_blocks(&doc, &base)
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let day = date::weekday_name((self.now)())
            .ok_or_else(|| SourceError::Other("clock out of range".to_owned()))?;
        let (doc, base) = self
            .get_document(format!("{BASE_URL}/home/update-day/{day}"))
            .await?;
        parse::comic_blocks(&doc, &base)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut changes: Vec<&FilterChange> = filters.iter().collect();
        changes.sort_by_key(|change| change.position);
        let mut extra_targets: Vec<(String, bool)> = Vec::new();
        let mut uri_parts: Vec<(&str, &str)> = Vec::new();
        let mut sort_value: Option<&str> = None;
        for change in changes {
            if let Some(select) = filters::select_at(change.position) {
                let state = change
                    .select_state
                    .and_then(|state| usize::try_from(state).ok())
                    .unwrap_or(0);
                if state != 0 {
                    let (value, _) = select.values.get(state).ok_or_else(|| {
                        SourceError::Other(format!("{} state {state} out of range", select.name))
                    })?;
                    if change.position == 4 {
                        sort_value = Some(*value);
                    }
                    uri_parts.push((select.param, *value));
                }
                continue;
            }
            if change.check_box_state.unwrap_or(false) {
                match change.position {
                    filters::ORIGINALS => {
                        extra_targets.push((format!("{BASE_URL}/originals"), true));
                    }
                    filters::KIDS => extra_targets.push((format!("{BASE_URL}/kids"), false)),
                    filters::COMPLETED => {
                        extra_targets.push((format!("{BASE_URL}/completed"), false));
                    }
                    filters::HIATUS => extra_targets.push((format!("{BASE_URL}/hiatus"), false)),
                    _ => {}
                }
            }
        }
        let has_extra = !extra_targets.is_empty();
        let targets = if has_extra {
            extra_targets
        } else if !uri_parts.is_empty() {
            let mut uri = format!("{BASE_URL}/home");
            for (param, value) in uri_parts {
                uri = format!("{uri}/{param}/{value}");
            }
            vec![(request_url(&uri), false)]
        } else {
            vec![
                (format!("{BASE_URL}/"), false),
                (format!("{BASE_URL}/completed"), false),
                (format!("{BASE_URL}/hiatus"), false),
                (format!("{BASE_URL}/kids"), false),
                (format!("{BASE_URL}/originals"), true),
            ]
        };
        let needle = query.to_lowercase();
        let mut seen = std::collections::HashSet::new();
        let mut mangas = Vec::new();
        for (url, is_originals) in targets {
            let (doc, base) = self.get_document(url).await?;
            let selector = if is_originals {
                "div.originalsblock"
            } else {
                "div.comicblock"
            };
            for block in select_all(&doc, selector)? {
                if query.is_empty() || html::text(block).to_lowercase().contains(&needle) {
                    let manga = if is_originals {
                        parse::original_block(block, &base)?
                    } else {
                        parse::block_manga(block, &base)?
                    };
                    if seen.insert(manga.url.clone()) {
                        mangas.push(manga);
                    }
                }
            }
        }
        if sort_value.is_none() || has_extra {
            let descending = sort_value == Some("z-a");
            mangas.sort_by(|a, b| {
                let ta = a.title.as_deref().unwrap_or_default().to_lowercase();
                let tb = b.title.as_deref().unwrap_or_default().to_lowercase();
                let ord = if descending { tb.cmp(&ta) } else { ta.cmp(&tb) };
                ord.then_with(|| a.url.cmp(&b.url))
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let updated = if fetch_details {
            self.fetch_manga_details(&manga).await?
        } else {
            manga.clone()
        };
        let chapters = if fetch_chapters {
            self.fetch_chapter_list(&manga).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: SManga {
                initialized: true,
                ..updated
            },
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| manga.url.clone());
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter.url.clone()))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_document(chapter.url.clone()).await?;
        parse::pages(&doc, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("page has no image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_thumbnail(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.send(url.to_owned()).await?.success()?.into_fetched())
    }
}
