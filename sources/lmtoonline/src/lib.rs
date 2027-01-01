mod dto;
mod filters;
mod nextjs;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use serde_json::Value;
use std::collections::HashSet;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterList, ChapterPages, MangaList, ScanDto, ScanPageDto};
use crate::nextjs::NextJsDoc;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://nanaseproject.com";
const SOURCE_ID: i64 = 7_732_736_838_916_328_250;

pub struct Lmtos {
    info: SourceInfo,
    net: Net,
    scans: tokio::sync::OnceCell<Vec<ScanDto>>,
}

impl Lmtos {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Nanase Project".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Nanase Project ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            scans: tokio::sync::OnceCell::new(),
        }
    }

    async fn load_scans(&self) -> Result<&[ScanDto], SourceError> {
        let scans = self
            .scans
            .get_or_try_init(|| async {
                let response = self
                    .net
                    .send(Request::get(format!("{BASE_URL}/scans")))
                    .await?
                    .success()?;
                let doc = Html::parse_document(&response.text());
                let card_sel =
                    Selector::parse("article").map_err(|e| SourceError::Other(e.to_string()))?;
                let manga_sel = Selector::parse("a[href^='/manga/']")
                    .map_err(|e| SourceError::Other(e.to_string()))?;
                let scan_sel = Selector::parse("a[href^='/scan/']")
                    .map_err(|e| SourceError::Other(e.to_string()))?;
                let title_sel =
                    Selector::parse("h2").map_err(|e| SourceError::Other(e.to_string()))?;
                let mut scans = Vec::new();
                for card in doc.select(&card_sel) {
                    if card.select(&manga_sel).next().is_none() {
                        continue;
                    }
                    let Some(slug) = card
                        .select(&scan_sel)
                        .next()
                        .and_then(|a| a.attr("href"))
                        .and_then(|href| href.split('/').nth(2))
                    else {
                        continue;
                    };
                    let Some(name_el) = card.select(&title_sel).next() else {
                        continue;
                    };
                    let name = name_el
                        .text()
                        .collect::<String>()
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                    scans.push(ScanDto {
                        slug: slug.to_owned(),
                        name,
                    });
                }
                scans.sort_by_key(|scan| scan.name.to_lowercase());
                Ok::<_, SourceError>(scans)
            })
            .await?;
        Ok(scans.as_slice())
    }

    async fn scan_projects(&self, slug: &str, query: &str) -> Result<MangasPage, SourceError> {
        let doc = self.fetch_doc(format!("{BASE_URL}/scan/{slug}")).await?;
        let scan = doc
            .extract::<ScanPageDto>(&|map| map.contains_key("projects"))
            .ok_or_else(|| SourceError::Other("Scan no disponible, elige otro".to_owned()))?;
        let needle = normalize_search(query.trim());
        let mangas = scan
            .projects
            .into_iter()
            .map(dto::ProjectDto::into_smanga)
            .filter(|manga| {
                let title = manga.title.as_deref().unwrap_or_default();
                normalize_search(title).contains(&needle)
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/manga/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        let mut url = format!("{BASE_URL}/manga/{}", chapter.url.trim_start_matches('/'));
        if let Some(scan) = chapter.memo.get("scan").and_then(Value::as_str) {
            url.push_str("?scan=");
            url.push_str(
                &url::form_urlencoded::byte_serialize(scan.as_bytes()).collect::<String>(),
            );
        }
        url
    }

    async fn fetch_doc(&self, url: String) -> Result<NextJsDoc, SourceError> {
        let request = Request::get(url)
            .header("RSC", "1")
            .header("Accept", "text/x-component");
        let response = self.net.send(request).await?.success()?;
        Ok(NextJsDoc::parse(&response.text()))
    }

    async fn listing(&self, page: i32, path: &str, sort: &str) -> Result<MangasPage, SourceError> {
        if page > 1 {
            return self.fetch_series(page - 1, "", &[], sort).await;
        }
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/{path}")))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let selector =
            |css: &str| Selector::parse(css).map_err(|e| SourceError::Other(e.to_string()));
        let cards = selector("main a[href^='/manga/']")?;
        let title = selector("h3")?;
        let image = selector("img")?;
        let base = Url::parse(BASE_URL).map_err(|e| SourceError::Other(e.to_string()))?;
        let mut seen = HashSet::new();
        let mut mangas = Vec::new();
        for card in doc.select(&cards) {
            let Some(slug) = card.attr("href").and_then(|h| h.split('/').nth(2)) else {
                continue;
            };
            if !seen.insert(slug) {
                continue;
            }
            let title = card
                .select(&title)
                .next()
                .ok_or_else(|| SourceError::Other("Missing listing title".into()))?;
            mangas.push(SManga {
                url: slug.to_owned(),
                title: Some(
                    title
                        .text()
                        .collect::<String>()
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" "),
                ),
                thumbnail_url: card
                    .select(&image)
                    .next()
                    .and_then(|i| i.attr("src"))
                    .and_then(|src| base.join(src).ok())
                    .map(Into::into),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: true,
        })
    }

    async fn fetch_series(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
        default_sort: &str,
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/series"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        filters::apply_query_params(&mut url, page, query, filters, default_sort);
        let doc = self.fetch_doc(url.to_string()).await?;
        let Some(result) = doc.extract::<MangaList>(&|map| {
            map.contains_key("mangas") && map.contains_key("total") && map.contains_key("pageSize")
        }) else {
            return Err(SourceError::Other("Missing Nanase catalog".to_owned()));
        };
        let has_next_page = result.page.saturating_mul(result.page_size) < result.total;
        Ok(MangasPage {
            mangas: result
                .mangas
                .into_iter()
                .map(dto::MangaDto::into_smanga)
                .collect(),
            has_next_page,
        })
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
impl Source for Lmtos {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let scans = self.load_scans().await.ok();
        Ok(filters::build_filters(scans))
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
        self.listing(page, "destacados", "rating").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(page, "actualizaciones", "recent").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if filters
            .iter()
            .any(|change| change.position == 9 && change.select_state.is_some_and(|v| v > 0))
            && let Ok(scans) = self.load_scans().await
            && let Some(slug) = filters::selected_scan(filters, scans)
        {
            return self.scan_projects(slug, query).await;
        }
        self.fetch_series(page, query, filters, "title").await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let doc = self.fetch_doc(Self::manga_url(&manga)).await?;
        let result = doc
            .extract::<ChapterList>(&|m| m.contains_key("chapters") && m.contains_key("manga"))
            .ok_or_else(|| {
                SourceError::Other("Serie no encontrada, búscala de nuevo en la fuente".into())
            })?;
        let chapters = result
            .chapters
            .into_iter()
            .flat_map(|c| c.into_chapters(&manga.url))
            .collect();
        let mut details = result.manga.into_smanga();
        details.initialized = true;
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let doc = self.fetch_doc(Self::chapter_url(chapter)).await?;
        let result = doc
            .extract::<ChapterPages>(&|m| m.contains_key("pages"))
            .ok_or_else(|| {
                SourceError::Other("Capítulo no disponible, actualiza la lista de capítulos".into())
            })?;
        Ok(result
            .pages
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

fn normalize_search(input: &str) -> String {
    input
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' | 'ã' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            other => other,
        })
        .collect()
}
