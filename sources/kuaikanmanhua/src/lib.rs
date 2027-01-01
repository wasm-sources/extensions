#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod nuxt;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Selector;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    ApiSearchResponse, WebChapterPayload, WebManga, WebMangaPayload, WebSearchPayload,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.kuaikanmanhua.com";
const API_URL: &str = "https://api.kkmh.com";
const SOURCE_ID: i64 = 8_099_870_292_642_776_005;
const DEFAULT_PAGE_SIZE: i32 = 10;

const GENRES: [(&str, &str); 24] = [
    ("全部", "0"),
    ("恋爱", "20"),
    ("古风", "46"),
    ("穿越", "80"),
    ("大女主", "77"),
    ("青春", "47"),
    ("非人类", "92"),
    ("奇幻", "22"),
    ("都市", "48"),
    ("总裁", "52"),
    ("强剧情", "82"),
    ("玄幻", "63"),
    ("系统", "86"),
    ("悬疑", "65"),
    ("末世", "91"),
    ("热血", "67"),
    ("萌系", "62"),
    ("搞笑", "71"),
    ("重生", "89"),
    ("异能", "68"),
    ("冒险", "93"),
    ("武侠", "85"),
    ("竞技", "72"),
    ("正能量", "54"),
];

const REGIONS: [(&str, &str); 4] = [("全部", "1"), ("国漫", "2"), ("韩漫", "3"), ("日漫", "4")];

const PAYS: [(&str, &str); 4] = [
    ("全部", "0"),
    ("免费", "1"),
    ("付费", "2"),
    ("VIP抢先看", "3"),
];

const STATUSES: [(&str, &str); 3] = [("全部", "0"), ("连载中", "1"), ("已完结", "2")];

const SORTS: [(&str, &str); 3] = [("推荐", "1"), ("最火热", "2"), ("新上架", "3")];

pub struct Kuaikanmanhua {
    info: SourceInfo,
    net: Net,
}

impl Kuaikanmanhua {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "快看漫画".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("快看漫画 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(scraper::Html, Url, String), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let text = response.text();
        let doc = scraper::Html::parse_document(&text);
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base, text))
    }

    async fn web_manga_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, _base, text) = self.get_doc(url).await?;
        let on_last_page = match doc
            .select(&selector("ul.pagination li:nth-last-child(2) a")?)
            .next()
        {
            Some(link) => link
                .attr("class")
                .is_some_and(|class| class.contains("active")),
            None => true,
        };
        let payload: WebSearchPayload = parse_nuxt(&text)?;
        let mangas = payload.data.first().map_or_else(Vec::new, |data| {
            data.data_list.iter().map(web_manga).collect()
        });
        Ok(MangasPage {
            mangas,
            has_next_page: !on_last_page,
        })
    }
}

fn web_manga(manga: &WebManga) -> SManga {
    SManga {
        url: format!("/web/topic/{}", manga.id),
        title: Some(manga.title.clone()),
        thumbnail_url: Some(manga.vertical_image_url.clone()),
        ..SManga::default()
    }
}

fn parse_nuxt<T: serde::de::DeserializeOwned>(html: &str) -> Result<T, SourceError> {
    let json = nuxt::evaluate(html)
        .ok_or_else(|| SourceError::Other("missing __NUXT__ payload".to_owned()))?;
    serde_json::from_str(&json).map_err(|error| SourceError::Other(error.to_string()))
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn update_status(status: &str) -> i32 {
    match status {
        "连载中" => 1,
        "已完结" => 2,
        _ => 0,
    }
}

fn select_value<'a>(
    changes: &[FilterChange],
    position: i32,
    values: &[(&'a str, &'a str)],
) -> &'a str {
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|index| values.get(index))
        .or_else(|| values.first())
        .map_or("", |(_, value)| *value)
}

fn select_filter(name: &str, values: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: values
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

#[async_trait]
impl Source for Kuaikanmanhua {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "注意：不影響按標題搜索".to_owned(),
            },
            select_filter("题材", &GENRES),
            select_filter("区域", &REGIONS),
            select_filter("属性", &PAYS),
            select_filter("进度", &STATUSES),
            select_filter("排序", &SORTS),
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
        self.web_manga_list(format!(
            "{BASE_URL}/tag/0?region=1&pays=0&state=0&sort=2&page={page}"
        ))
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.web_manga_list(format!(
            "{BASE_URL}/tag/0?region=1&pays=0&state=0&sort=3&page={page}"
        ))
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.is_empty() {
            let url = format!(
                "{API_URL}/v1/search/topic?q={query}&since={}&size={DEFAULT_PAGE_SIZE}",
                (page - 1) * DEFAULT_PAGE_SIZE
            );
            let response = self
                .net
                .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
                .await?
                .success()?;
            let search: ApiSearchResponse = serde_json::from_str(&response.text())
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let Some(data) = search.data else {
                return Ok(MangasPage {
                    mangas: Vec::new(),
                    has_next_page: false,
                });
            };
            let mangas = data.hit.unwrap_or_default();
            let has_next_page = data.since >= 0;
            return Ok(MangasPage {
                mangas: mangas
                    .iter()
                    .map(|manga| SManga {
                        url: format!("/web/topic/{}", manga.id),
                        title: Some(manga.title.clone()),
                        thumbnail_url: Some(manga.vertical_image_url.clone()),
                        ..SManga::default()
                    })
                    .collect(),
                has_next_page,
            });
        }

        let genre = select_value(filters, 1, &GENRES);
        let region = select_value(filters, 2, &REGIONS);
        let pays = select_value(filters, 3, &PAYS);
        let status = select_value(filters, 4, &STATUSES);
        let sort = select_value(filters, 5, &SORTS);
        self.web_manga_list(format!(
            "{BASE_URL}/tag/{genre}?region={region}&pays={pays}&state={status}&sort={sort}&page={page}"
        ))
        .await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (_doc, _base, text) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
        let payload: WebMangaPayload = parse_nuxt(&text)?;
        let data = payload
            .data
            .first()
            .ok_or_else(|| SourceError::Other("Source did not return manga details".to_owned()))?;
        let details = &data.topic_info;
        manga.title = Some(details.title.clone());
        manga.thumbnail_url = Some(details.vertical_image_url.clone());
        manga.author = Some(details.user.nickname.clone());
        manga.description = Some(details.description.clone());
        manga.status = update_status(&details.update_status);
        manga.initialized = true;
        let mut chapters: Vec<SChapter> = data
            .comic_list
            .iter()
            .map(|comic| SChapter {
                url: format!("/web/comic/{}", comic.id),
                name: comic.title.clone(),
                date_upload: comic.created_at,
                ..SChapter::default()
            })
            .collect();
        chapters.reverse();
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!(
            "{BASE_URL}{}",
            chapter.url.replace("/web/comic/", "/webs/comic-next/")
        );
        let (_doc, _base, text) = self.get_doc(url).await?;
        let payload: WebChapterPayload = parse_nuxt(&text)?;
        let images = payload
            .data
            .first()
            .map(|data| &data.res.data.comic_info.comic_images)
            .map_or_else(Vec::new, |images| images.iter().collect());
        Ok(images
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.image_url()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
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

    fn select(position: i32, state: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        }
    }

    #[test]
    fn filter_values_fall_back_to_the_first_entry() {
        assert_eq!(select_value(&[], 1, &GENRES), "0");
        assert_eq!(select_value(&[select(1, 2)], 1, &GENRES), "46");
        assert_eq!(select_value(&[select(1, 99)], 1, &GENRES), "0");
        assert_eq!(select_value(&[select(2, 1)], 1, &GENRES), "0");
        assert_eq!(select_value(&[], 5, &SORTS), "1");
    }

    #[test]
    fn update_status_maps_the_chinese_labels() {
        assert_eq!(update_status("连载中"), 1);
        assert_eq!(update_status("已完结"), 2);
        assert_eq!(update_status("other"), 0);
    }
}
