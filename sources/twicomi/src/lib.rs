#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;

use crate::dto::{AuthorListWithCount, MangaListWithCount, TwicomiResponse};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://twicomi.com";
const API_URL: &str = "https://api.twicomi.com/api/v2";
const SOURCE_ID: i64 = 4_589_056_979_500_242_728;
const SOURCE_NAME: &str = "Twicomi";
const LIST_PAGE_LIMIT: i32 = 24;
const SEARCH_PAGE_LIMIT: i32 = 12;
const AUTHOR_PAGE_LIMIT: i32 = 500;

const MANGA_SORTS: &[(&str, &str)] = &[
    ("Date", "create_time"),
    ("Retweets", "retweet_count"),
    ("Likes", "good_count"),
];

const AUTHOR_SORTS: &[(&str, &str)] = &[
    ("Followers", "follower_count"),
    ("Tweets", "manga_tweet_count"),
    ("Recently tweeted", "latest_manga_tweet_time"),
];

pub struct Twicomi {
    info: SourceInfo,
    net: Net,
}

impl Twicomi {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn search_authors(&self, url: String, page: i32) -> Result<MangasPage, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let data: TwicomiResponse<AuthorListWithCount> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: data
                .response
                .author_list
                .iter()
                .map(|wrapper| wrapper.author.to_smanga())
                .collect(),
            has_next_page: page * SEARCH_PAGE_LIMIT < data.response.total_count,
        })
    }

    async fn get_author_chapters(&self, screen_name: &str) -> Result<Vec<SChapter>, SourceError> {
        let mut results = Vec::new();
        let mut page = 0;
        loop {
            page += 1;
            let url = format!(
                "{API_URL}/author/manga/list?screen_name={screen_name}&order_by=create_time&order=asc&page_no={page}&page_limit={AUTHOR_PAGE_LIMIT}"
            );
            let response = self.net.send(Request::get(url)).await?.success()?;
            let data: TwicomiResponse<MangaListWithCount> = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let total = data.response.total_count;
            results.extend(data.response.manga_list);
            if page * AUTHOR_PAGE_LIMIT >= total {
                break;
            }
        }
        let mut chapters: Vec<SChapter> = results
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let chapter = dummy_chapter(&item.to_smanga());
                SChapter {
                    name: item
                        .tweet
                        .tweet_text
                        .split('\n')
                        .next()
                        .unwrap_or_default()
                        .to_owned(),
                    chapter_number: chapter_number(index),
                    ..chapter
                }
            })
            .collect();
        chapters.reverse();
        Ok(chapters)
    }

    async fn fetch_to_file(&self, url: String) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[async_trait]
impl Source for Twicomi {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Search for".to_owned(),
                values: vec!["Tweet".to_owned(), "Author".to_owned()],
                default: 0,
            },
            Filter::Sort {
                name: "Sort (Tweet)".to_owned(),
                values: MANGA_SORTS
                    .iter()
                    .map(|(title, _)| (*title).to_owned())
                    .collect(),
                default: Some(SortSelection {
                    index: 0,
                    ascending: false,
                }),
            },
            Filter::Sort {
                name: "Sort (Author)".to_owned(),
                values: AUTHOR_SORTS
                    .iter()
                    .map(|(title, _)| (*title).to_owned())
                    .collect(),
                default: Some(SortSelection {
                    index: 0,
                    ascending: false,
                }),
            },
        ])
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
        let url =
            format!("{API_URL}/manga/featured/list?page_no={page}&page_limit={LIST_PAGE_LIMIT}");
        let response = self.net.send(Request::get(url)).await?.success()?;
        let data: TwicomiResponse<MangaListWithCount> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: data
                .response
                .manga_list
                .iter()
                .map(crate::dto::MangaListItem::to_smanga)
                .collect(),
            has_next_page: page * LIST_PAGE_LIMIT < data.response.total_count,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{API_URL}/manga/list?order_by=create_time&page_no={page}&page_limit={LIST_PAGE_LIMIT}"
        );
        let response = self.net.send(Request::get(url)).await?.success()?;
        let data: TwicomiResponse<MangaListWithCount> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: data
                .response
                .manga_list
                .iter()
                .map(crate::dto::MangaListItem::to_smanga)
                .collect(),
            has_next_page: page * LIST_PAGE_LIMIT < data.response.total_count,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let authors = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            == Some(1);
        let (kind, sorts, sort_position) = if authors {
            ("author", AUTHOR_SORTS, 2)
        } else {
            ("manga", MANGA_SORTS, 1)
        };
        let selection = filters
            .iter()
            .find(|change| change.position == sort_position)
            .and_then(|change| change.sort_state)
            .unwrap_or(SortSelection {
                index: 0,
                ascending: false,
            });
        let sort_index = usize::try_from(selection.index).unwrap_or(0);
        let order_by = sorts.get(sort_index).map_or(
            sorts
                .first()
                .ok_or_else(|| SourceError::Other("invalid sorts index".to_owned()))?
                .1,
            |(_, value)| *value,
        );
        let order = if selection.ascending { "asc" } else { "desc" };
        let mut url = format!("{API_URL}/{kind}/list?order_by={order_by}&order={order}");
        if !query.trim().is_empty() {
            url.push_str("&query=");
            url.push_str(&encode_query_value(query));
        }
        url.push_str("&page_no=");
        url.push_str(&page.to_string());
        url.push_str("&page_limit=12");
        if authors {
            return self.search_authors(url, page).await;
        }
        let response = self.net.send(Request::get(url)).await?.success()?;
        let data: TwicomiResponse<MangaListWithCount> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: data
                .response
                .manga_list
                .iter()
                .map(crate::dto::MangaListItem::to_smanga)
                .collect(),
            has_next_page: page * SEARCH_PAGE_LIMIT < data.response.total_count,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let kind = manga.url.split('/').nth(1).unwrap_or_default();
        let chapters = match kind {
            "manga" => vec![dummy_chapter(&manga)],
            "author" => {
                if fetch_chapters {
                    let screen_name = manga.url.split('/').nth(2).unwrap_or_default();
                    self.get_author_chapters(screen_name).await?
                } else {
                    chapters
                }
            }
            _ => return Err(SourceError::Other("invalid manga url".to_owned())),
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
        let manga_url = match manga {
            Some(manga) => Some(manga_web_url(manga)?),
            None => None,
        };
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_web_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let extra = chapter
            .url
            .split_once('#')
            .map_or(chapter.url.as_str(), |(_, extra)| extra);
        Ok(extra
            .split(',')
            .skip(1)
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url.to_owned()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url.to_owned()).await
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "SChapter.chapter_number is f32 (ADR-010)"
)]
fn chapter_number(index: usize) -> f32 {
    index as f32 + 1.0
}

fn dummy_chapter(manga: &SManga) -> SChapter {
    let extra = manga.url.split_once('#').map_or("", |(_, extra)| extra);
    let date_upload = extra
        .split(',')
        .next()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    SChapter {
        url: manga.url.clone(),
        name: "Tweet".to_owned(),
        date_upload,
        chapter_number: -1.0,
        ..SChapter::default()
    }
}

fn manga_web_url(manga: &SManga) -> Result<String, SourceError> {
    match manga.url.split('/').nth(1) {
        Some("author") => Ok(format!("{BASE_URL}{}/page/1", manga.url)),
        Some("manga") => Ok(format!(
            "{BASE_URL}{}",
            manga.url.split('#').next().unwrap_or(&manga.url)
        )),
        _ => Err(SourceError::Other("invalid manga url".to_owned())),
    }
}

fn chapter_web_url(chapter: &SChapter) -> String {
    format!(
        "{BASE_URL}{}",
        chapter.url.split('#').next().unwrap_or(&chapter.url)
    )
}

fn encode_query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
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
            | b'\''
            | b'('
            | b')'
            | b'*'
            | b'+'
            | b','
            | b';'
            | b':'
            | b'@'
            | b'/'
            | b'?' => {
                out.push(char::from(byte));
            }
            _ => {
                out.push('%');
                let _formatted = write!(out, "{byte:02X}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dummy_chapters_read_the_timestamp_from_the_url() {
        let manga = SManga {
            url: "/manga/someone/123#1784198387000,https://example.test/a.jpg".to_owned(),
            ..SManga::default()
        };
        let chapter = dummy_chapter(&manga);
        assert_eq!(chapter.date_upload, 1_784_198_387_000);
        assert_eq!(chapter.name, "Tweet");
    }

    #[test]
    fn manga_urls_drop_the_fragment() {
        let manga = SManga {
            url: "/manga/someone/123#123,https://example.test/a.jpg".to_owned(),
            ..SManga::default()
        };
        assert_eq!(
            manga_web_url(&manga).unwrap(),
            "https://twicomi.com/manga/someone/123"
        );
    }

    #[test]
    fn author_urls_link_to_the_first_page() {
        let manga = SManga {
            url: "/author/someone".to_owned(),
            ..SManga::default()
        };
        assert_eq!(
            manga_web_url(&manga).unwrap(),
            "https://twicomi.com/author/someone/page/1"
        );
    }

    #[test]
    fn query_values_are_percent_encoded() {
        assert_eq!(encode_query_value("love"), "love");
        assert_eq!(encode_query_value("two words"), "two%20words");
    }
}
