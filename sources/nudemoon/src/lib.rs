mod html;
mod parse;
mod settings;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::form_urlencoded;

use crate::html::{abs_url, doc_base_url, response_text};
use crate::parse::{
    all_chapters_link, next_page, parse_chapter_rows, parse_details, parse_mangas, parse_pages,
    single_page_chapter,
};
use crate::settings::Settings;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://nude-moon.org";
const SOURCE_ID: i64 = 6_384_784_374_922_886_076;
const FILTER_HINT: &str = "Нажмите «Сбросить», чтобы загрузить фильтры";
const SORT_ORDERS: &[(&str, &str)] = &[
    ("Дата", "date"),
    ("Просмотры", "views"),
    ("Лайки", "like"),
    ("Отзывы", "com"),
    ("Количество страниц", "pages"),
];
const PAGE_SIZE: i32 = 30;

pub struct Nudemoon {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    settings: Settings,
}

impl Nudemoon {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Nude-Moon".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Nude-Moon ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            settings: Settings::new(BASE_URL),
        }
    }

    fn base_url(&self) -> String {
        self.settings.base_url()
    }

    fn sort_value(filters: &[FilterChange]) -> &'static str {
        let index = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.sort_state.as_ref())
            .and_then(|sort| usize::try_from(sort.index).ok())
            .unwrap_or(1);
        SORT_ORDERS.get(index).map_or("views", |(_, value)| value)
    }

    fn sort_filter() -> Filter {
        Filter::Sort {
            name: "Сортировка".to_owned(),
            values: SORT_ORDERS
                .iter()
                .map(|(name, _)| (*name).to_owned())
                .collect(),
            default: Some(SortSelection {
                index: 1,
                ascending: false,
            }),
        }
    }

    async fn fetch_doc(&self, url: &str) -> Result<(Html, String), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response_text(&response));
        let base = doc_base_url(&doc, &response.url);
        Ok((doc, base))
    }

    async fn make_request(&self, sort: &str, page: i32) -> Result<MangasPage, SourceError> {
        let offset = PAGE_SIZE * (page - 1);
        let (doc, base) = self
            .fetch_doc(&format!(
                "{}/all_manga?{sort}&rowstart={offset}",
                self.base_url()
            ))
            .await?;
        parse_mangas(&doc, &base)
    }

    async fn chapter_list(
        &self,
        link: Option<String>,
        fallback: SChapter,
    ) -> Result<Vec<SChapter>, SourceError> {
        let Some(mut link) = link else {
            return Ok(vec![fallback]);
        };

        let mut chapters = Vec::new();
        loop {
            let (page, page_base) = self.fetch_doc(&link).await?;
            chapters.extend(parse_chapter_rows(&page, &page_base)?);
            let Some(next) = next_page(&page)? else {
                break;
            };
            link = abs_url(&page_base, next, "href");
        }

        if chapters.is_empty() {
            chapters.push(fallback);
        }
        Ok(chapters)
    }

    fn manga_web_url(&self, manga: &SManga) -> String {
        if manga.url.starts_with("http") {
            manga.url.clone()
        } else {
            format!("{}{}", self.base_url(), manga.url)
        }
    }

    fn chapter_web_url(&self, chapter: &SChapter) -> String {
        if chapter.url.starts_with("http") {
            chapter.url.clone()
        } else {
            format!("{}{}", self.base_url(), chapter.url)
        }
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
impl Source for Nudemoon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Self::sort_filter(),
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ])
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
        self.make_request("views", page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.make_request("date", page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let offset = (PAGE_SIZE * (page - 1)).to_string();
        let base = self.base_url();
        let url = if query.trim().is_empty() {
            let order = Self::sort_value(filters);
            format!("{base}/all_manga?{order}&rowstart={offset}")
        } else {
            let encoded: String = form_urlencoded::Serializer::new(String::new())
                .append_pair("stext", query)
                .finish();
            format!("{base}/search?{encoded}&rowstart={offset}")
        };

        let response = self.net.send(Request::get(url)).await?;
        if !(200..300).contains(&response.code) {
            if response.code == 404 && !query.trim().is_empty() {
                return Err(SourceError::Other(
                    "Поиск доступен только для авторизованных пользователей".to_owned(),
                ));
            }
            return Err(SourceError::Http {
                code: response.code,
            });
        }
        let doc = Html::parse_document(&response_text(&response));
        let base = doc_base_url(&doc, &response.url);
        parse_mangas(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = self.manga_web_url(&manga);
        let (mut details, link, fallback) = {
            let (doc, base) = self.fetch_doc(&url).await?;
            let details = parse_details(&doc, &base, &manga.url)?;
            let link = all_chapters_link(&doc, &base)?;
            let fallback = single_page_chapter(&doc, &manga.url)?;
            (details, link, fallback)
        };
        details.initialized = true;
        let chapters = if fetch_chapters {
            self.chapter_list(link, fallback).await?
        } else {
            chapters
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
        let manga_url = manga.map(|manga| self.manga_web_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_web_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.fetch_doc(&self.chapter_web_url(chapter)).await?;
        let urls = parse_pages(&doc, &base)?;
        if urls.is_empty() {
            return Err(SourceError::Other(
                "Страницы не найдены. Возможно, необходима авторизация в WebView".to_owned(),
            ));
        }
        Ok(urls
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

    fn sort(index: i32) -> FilterChange {
        FilterChange {
            position: 0,
            sort_state: Some(SortSelection {
                index,
                ascending: false,
            }),
            ..FilterChange::default()
        }
    }

    #[test]
    fn sort_filters_fall_back_to_views() {
        assert_eq!(Nudemoon::sort_value(&[]), "views");
        assert_eq!(Nudemoon::sort_value(&[sort(0)]), "date");
        assert_eq!(Nudemoon::sort_value(&[sort(4)]), "pages");
        assert_eq!(Nudemoon::sort_value(&[sort(9)]), "views");
    }

    #[test]
    fn the_sort_filter_lists_every_option() {
        let filter = Nudemoon::sort_filter();
        assert!(matches!(
            &filter,
            Filter::Sort { name, values, .. } if name == "Сортировка" && values.len() == SORT_ORDERS.len()
        ));
    }
}
