#[cfg(target_arch = "wasm32")]
mod wasm;

mod crypto;
mod dto;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, RateLimit, Request, Response};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterDto, MangaDto, PageListDto, PayloadDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://v2.komiknesiaku.com";
const API_URL: &str = "https://api-be.komiknesia.my.id/api";
const SOURCE_ID: i64 = 8_916_278_596_443_930_510;
const ORDER_POSITION: i32 = 0;
const STATUS_POSITION: i32 = 1;
const ORDER_OPTIONS: &[(&str, &str)] = &[
    ("Update", ""),
    ("Added", "Added"),
    ("Popular", "Popular"),
    ("Title (A-Z)", "Az"),
    ("Title (Z-A)", "Za"),
];
const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("All", ""),
    ("Ongoing", "Ongoing"),
    ("Completed", "Completed"),
    ("Hiatus", "Hiatus"),
];

pub struct Komiknesia {
    info: SourceInfo,
    net: Net,
    rate: RateLimit,
}

impl Komiknesia {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "KomikNesia".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("KomikNesia ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            rate: RateLimit::default(),
        }
    }

    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        if !matches!(self.net, Net::Tape(_)) {
            self.rate.wait(2, 1);
        }
        self.net.send(request).await?.success()
    }

    async fn get_payload<T: DeserializeOwned>(&self, url: &Url) -> Result<T, SourceError> {
        let response = self.send(Request::get(url.as_str())).await?;
        let body = crypto::unwrap_body(&response.text())?;
        serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn contents(
        &self,
        page: i32,
        query: &str,
        order: &str,
        status: &str,
    ) -> Result<MangasPage, SourceError> {
        let mut pairs = vec![("page", page.to_string())];
        if !query.trim().is_empty() {
            pairs.push(("q", query.to_owned()));
        }
        if !order.is_empty() {
            pairs.push(("orderBy", order.to_owned()));
        }
        if !status.is_empty() {
            pairs.push(("status", status.to_owned()));
        }
        let url = api_url(&["contents"], &pairs)?;
        let payload: PayloadDto<Vec<MangaDto>> = self.get_payload(&url).await?;
        let has_next_page = payload
            .meta
            .is_some_and(|meta| meta.page < meta.total_pages);
        Ok(MangasPage {
            mangas: payload.data.iter().map(MangaDto::to_smanga).collect(),
            has_next_page,
        })
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if !url
            .host_str()
            .is_some_and(|host| host.ends_with("komiknesiaku.com"))
        {
            return Ok(None);
        }
        let segments: Vec<&str> = url
            .path_segments()
            .map_or_default(|segments| segments.filter(|segment| !segment.is_empty()).collect());
        if segments.first() != Some(&"komik") {
            return Ok(None);
        }
        let Some(slug) = segments.get(1) else {
            return Ok(None);
        };
        let payload: PayloadDto<MangaDto> =
            self.get_payload(&api_url(&["comic", *slug], &[])?).await?;
        Ok(Some(SManga {
            initialized: true,
            ..payload.data.to_smanga()
        }))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.send(Request::get(url)).await?.into_fetched())
    }
}

fn api_url(segments: &[&str], query: &[(&str, String)]) -> Result<Url, SourceError> {
    let mut url = Url::parse(API_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    url.path_segments_mut()
        .map_err(|()| SourceError::Other("api url cannot be a base".to_owned()))?
        .extend(segments);
    if !query.is_empty() {
        url.query_pairs_mut()
            .extend_pairs(query.iter().map(|(key, value)| (*key, value.as_str())));
        if let Some(encoded) = url.query().map(|query| query.replace('+', "%20")) {
            url.set_query(Some(&encoded));
        }
    }
    Ok(url)
}

fn strip_path(value: &str, prefix: &str) -> String {
    let rest = value.strip_prefix(prefix).unwrap_or(value);
    rest.strip_prefix('/').unwrap_or(rest).to_owned()
}

fn absolute_url(query: &str) -> Option<Url> {
    Url::parse(query.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

fn select_value(
    filters: &[FilterChange],
    position: i32,
    options: &[(&'static str, &'static str)],
) -> &'static str {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|state| options.get(state))
        .map_or("", |(_, value)| *value)
}

fn filter_list() -> Vec<Filter> {
    vec![
        select_filter("Order by", ORDER_OPTIONS),
        select_filter("Status", STATUS_OPTIONS),
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        },
    ]
}

fn select_filter(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

#[async_trait]
impl Source for Komiknesia {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.contents(page, "", "Popular", "").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.contents(page, "", "", "").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            let mangas = self.manga_by_url(&url).await.ok().flatten();
            return Ok(MangasPage {
                mangas: mangas.into_iter().collect(),
                has_next_page: false,
            });
        }
        let order = select_value(filters, ORDER_POSITION, ORDER_OPTIONS);
        let status = select_value(filters, STATUS_POSITION, STATUS_OPTIONS);
        self.contents(page, query, order, status).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = strip_path(&manga.url, "/komik/");
        let payload: PayloadDto<MangaDto> = self
            .get_payload(&api_url(&["comic", slug.as_str()], &[])?)
            .await?;
        let chapters = payload
            .data
            .chapters
            .iter()
            .flatten()
            .map(ChapterDto::to_schapter)
            .collect();
        Ok(MangaUpdate {
            manga: SManga {
                initialized: true,
                ..payload.data.to_smanga()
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
        let manga_url =
            manga.map(|manga| format!("{BASE_URL}/komik/{}", strip_path(&manga.url, "/komik/")));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                Some(format!(
                    "{BASE_URL}/view/{}",
                    strip_path(&chapter.url, "/view/")
                ))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let slug = strip_path(&chapter.url, "/view/");
        let payload: PayloadDto<PageListDto> = self
            .get_payload(&api_url(&["chapters", "slug", slug.as_str()], &[])?)
            .await?;
        Ok(payload
            .data
            .images
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}
