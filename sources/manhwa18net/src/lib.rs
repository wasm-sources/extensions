#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use tokio::sync::mpsc::Sender;

use crate::dto::{ChapterDto, PageDto, PropsDto, fix_image_url};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manhwa18.net";
const SOURCE_ID: i64 = 687_150_405_919_946_955;
const SOURCE_NAME: &str = "Manhwa18.Net";
const SORTS: &[(&str, &str); 4] = &[
    ("Latest Updates", "update"),
    ("Most Viewed", "top"),
    ("Most Liked", "like"),
    ("Newest", "new"),
];
const STATUSES: &[(&str, &str)] = &[
    ("Ongoing", "Ongoing"),
    ("On Hold", "Onhold"),
    ("Completed", "completed"),
];

pub struct Manhwa18Net {
    info: SourceInfo,
    net: Net,
}

impl Manhwa18Net {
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

    async fn page_props(&self, url: String) -> Result<PropsDto, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let app = doc
            .select(&selector("#app")?)
            .next()
            .ok_or_else(|| SourceError::Other("Could not find #app element".to_owned()))?;
        let data = app.attr("data-page").unwrap_or_default();
        if data.trim().is_empty() {
            return Err(SourceError::Other(
                "data-page attribute is empty".to_owned(),
            ));
        }
        let page: PageDto =
            serde_json::from_str(data).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(page.props)
    }

    fn parse_list(props: &PropsDto) -> Result<MangasPage, SourceError> {
        let listing = props
            .paginate
            .as_ref()
            .or(props.popular_manga.as_ref())
            .or(props.mangas.as_ref())
            .or(props.latest_manhwa_main.as_ref())
            .ok_or_else(|| SourceError::Other("No manga listing found in response".to_owned()))?;
        Ok(MangasPage {
            mangas: listing
                .data
                .iter()
                .map(|manga| manga.to_list_smanga(BASE_URL))
                .collect(),
            has_next_page: listing.next_page_url.is_some(),
        })
    }

    fn chapter_changes(chapter: &ChapterDto, slug: &str) -> SChapter {
        SChapter {
            name: chapter.name.clone(),
            url: format!("/manga/{slug}/{}", chapter.slug),
            date_upload: chapter.created_at.as_deref().map_or(0, parse_date),
            ..SChapter::default()
        }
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
impl Source for Manhwa18Net {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Filters work with both search and browse".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Sort By".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Group {
                name: "Status".to_owned(),
                filters: STATUSES
                    .iter()
                    .map(|(label, _)| Filter::CheckBox {
                        name: (*label).to_owned(),
                        default: false,
                    })
                    .collect(),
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
        let props = self
            .page_props(format!("{BASE_URL}/manga-list?sort=top&page={page}"))
            .await?;
        Self::parse_list(&props)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let props = self
            .page_props(format!("{BASE_URL}/manga-list?sort=update&page={page}"))
            .await?;
        Self::parse_list(&props)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = build_search_url(page, query, filters);
        let props = self.page_props(url).await?;
        Self::parse_list(&props)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let props = self.page_props(format!("{BASE_URL}{}", manga.url)).await?;
        if fetch_details && props.manga.is_none() {
            return Err(SourceError::Other("Manga details not found".to_owned()));
        }
        if fetch_chapters && props.chapters.is_none() {
            return Err(SourceError::Other("Chapters not found".to_owned()));
        }
        let slug = props.manga.as_ref().map_or_else(
            || manga.url.rsplit('/').next().unwrap_or_default().to_owned(),
            |details| details.slug.clone(),
        );
        let mut new_manga = props
            .manga
            .as_ref()
            .map_or_else(|| manga.clone(), |details| details.to_smanga(BASE_URL));
        new_manga.initialized = true;
        let new_chapters = props.chapters.map_or(chapters, |chapters| {
            chapters
                .iter()
                .map(|chapter| Self::chapter_changes(chapter, &slug))
                .collect()
        });
        Ok(MangaUpdate {
            manga: new_manga,
            chapters: new_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let props = self
            .page_props(format!("{BASE_URL}{}", chapter.url))
            .await?;
        let content = props
            .chapter_content
            .ok_or_else(|| SourceError::Other("Chapter content not found".to_owned()))?;
        let doc = Html::parse_document(&content);
        Ok(doc
            .select(&selector("img")?)
            .enumerate()
            .filter_map(|(index, image)| {
                let src = image_source(&image);
                fix_image_url(BASE_URL, Some(src)).map(|url| Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(url),
                    music_key: None,
                })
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn image_source<'a>(image: &'a scraper::ElementRef<'a>) -> &'a str {
    let value = image.attr("src").unwrap_or_default();
    if !value.trim().is_empty() {
        return value;
    }
    let value = image.attr("data-src").unwrap_or_default();
    if !value.trim().is_empty() {
        return value;
    }
    image.attr("data-lazy-src").unwrap_or_default()
}

fn build_search_url(page: i32, query: &str, filters: &[FilterChange]) -> String {
    let mut url = if query.is_empty() {
        format!("{BASE_URL}/manga-list")
    } else {
        format!("{BASE_URL}/tim-kiem?q={}", encode_query_value(query))
    };
    let separator = if url.contains('?') { '&' } else { '?' };
    let _formatted = write!(url, "{separator}page={page}");
    let sort_index = filters
        .iter()
        .find(|change| change.position == 2)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    let sort = SORTS
        .get(sort_index)
        .map_or(SORTS[0].1, |(_, value)| *value);
    let _formatted = write!(url, "&sort={sort}");
    let mut checked = vec![false; STATUSES.len()];
    for change in filters.iter().filter(|change| change.position == 3) {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        if let (Ok(index), Some(true)) = (usize::try_from(inner.position), inner.check_box_state)
            && let Some(slot) = checked.get_mut(index)
        {
            *slot = true;
        }
    }
    for ((_, param), selected) in STATUSES.iter().zip(checked) {
        if selected {
            let _formatted = write!(url, "&{param}=1");
        }
    }
    url
}

fn parse_date(value: &str) -> i64 {
    DateTime::parse_from_rfc3339(value).map_or(0, |date| date.timestamp_millis())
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
    use ext_common::api::FilterChange;

    #[test]
    fn default_search_urls_sort_by_update() {
        assert_eq!(
            build_search_url(1, "", &[]),
            "https://manhwa18.net/manga-list?page=1&sort=update"
        );
    }

    #[test]
    fn query_searches_use_the_search_path() {
        assert_eq!(
            build_search_url(2, "love", &[]),
            "https://manhwa18.net/tim-kiem?q=love&page=2&sort=update"
        );
    }

    #[test]
    fn sort_and_status_filters_change_the_query() {
        let filters = vec![
            FilterChange {
                position: 2,
                select_state: Some(3),
                ..FilterChange::default()
            },
            FilterChange {
                position: 3,
                group_change: Some(Box::new(FilterChange {
                    position: 1,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
        ];
        assert_eq!(
            build_search_url(1, "", &filters),
            "https://manhwa18.net/manga-list?page=1&sort=new&Onhold=1"
        );
    }

    #[test]
    fn parses_instant_timestamps() {
        assert_eq!(parse_date("2026-11-26T21:21:32.000000Z"), 1_795_728_092_000);
    }
}
