#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::metadata::chapter_number_string;
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://lelscan.net";
const SOURCE_ID: i64 = 1_779_581_893_370_857_230;

#[derive(Deserialize)]
struct CatalogueDto {
    mangas: Vec<MangaDto>,
}

#[derive(Deserialize)]
struct MangaDto {
    url: String,
    name: String,
    cover: Option<String>,
    date: i64,
}

impl MangaDto {
    fn to_smanga(&self, base: &Url) -> SManga {
        SManga {
            url: self.url.trim_matches('/').to_owned(),
            title: Some(self.name.clone()),
            thumbnail_url: self
                .cover
                .as_deref()
                .and_then(|cover| base.join(cover).ok())
                .map(|url| url.to_string()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct ReaderDto {
    pages: Vec<PageDto>,
}

#[derive(Deserialize)]
struct PageDto {
    src: String,
}

pub struct LelscanNet {
    net: Net,
    _clock: Clock,
    info: SourceInfo,
}

impl LelscanNet {
    #[must_use]
    pub fn new(net: Net, clock: Clock) -> Self {
        Self {
            net,
            _clock: clock,
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Lelscan.net (unoriginal)".to_owned(),
                lang: "fr".to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: "Lelscan.net (unoriginal) (FR)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/{}/", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/{}/", chapter.url)
    }

    async fn get_catalogue(&self) -> Result<Vec<MangaDto>, SourceError> {
        let url = format!("{BASE_URL}/api/mangas.php");
        let response = self.net.send(Request::get(url)).await?.success()?;
        let catalogue: CatalogueDto = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(catalogue.mangas)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let final_url = Url::parse(&response.url)
            .or_else(|_| Url::parse(url))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((Html::parse_document(&response.text()), final_url))
    }

    async fn image(&self, url: &str) -> Result<Fetched, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let content_type = response
            .header("content-type")
            .unwrap_or("image/jpeg")
            .to_owned();
        Ok(Fetched {
            body: response.body,
            content_type,
        })
    }
}

fn to_mangas_page(mangas: &[MangaDto]) -> Result<MangasPage, SourceError> {
    let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(MangasPage {
        mangas: mangas.iter().map(|manga| manga.to_smanga(&base)).collect(),
        has_next_page: false,
    })
}

fn parse_selector(selector: &str) -> Result<Selector, SourceError> {
    Selector::parse(selector).map_err(|error| SourceError::Other(format!("{error:?}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs_url(base: &Url, raw: &str) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    base.join(raw).ok().map(|url| url.to_string())
}

fn parse_iso_date(raw: &str) -> i64 {
    NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|dt| Local.from_local_datetime(&dt).earliest())
        .map_or(0, |dt| dt.timestamp_millis())
}

fn parse_chapter(
    element: ElementRef<'_>,
    base: &Url,
    a_sel: &Selector,
    num_sel: &Selector,
    time_sel: &Selector,
) -> Result<SChapter, SourceError> {
    let href = element
        .select(a_sel)
        .next()
        .and_then(|a| a.value().attr("href"))
        .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
    let chapter_url = base
        .join(href)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let name = element
        .select(num_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing chapter title".to_owned()))?;
    let num = element
        .value()
        .attr("data-c")
        .ok_or_else(|| SourceError::Other("missing chapter number".to_owned()))?
        .parse::<f64>()
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let date_upload = element
        .select(time_sel)
        .next()
        .and_then(|time| time.value().attr("datetime"))
        .map_or(0, parse_iso_date);

    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "SChapter stores f32"
    )]
    let chapter_number = num as f32;

    Ok(SChapter {
        url: chapter_url.path().trim_matches('/').to_owned(),
        name,
        chapter_number,
        date_upload,
        memo: Map::new(),
        number: Some(chapter_number_string(num)),
        ..SChapter::default()
    })
}

#[async_trait]
impl Source for LelscanNet {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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
        let mangas = self.get_catalogue().await?;
        to_mangas_page(&mangas)
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mut mangas = self.get_catalogue().await?;
        mangas.sort_by_key(|manga| std::cmp::Reverse(manga.date));
        to_mangas_page(&mangas)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let needle = query.trim().to_lowercase();
        let mangas: Vec<MangaDto> = self
            .get_catalogue()
            .await?
            .into_iter()
            .filter(|manga| manga.name.to_lowercase().contains(&needle))
            .collect();
        to_mangas_page(&mangas)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        let h1_sel = parse_selector("h1")?;
        let cover_sel = parse_selector(".hero-cover img")?;
        let chap_sel = parse_selector("li.chap")?;
        let a_sel = parse_selector("a")?;
        let num_sel = parse_selector(".chap-num")?;
        let time_sel = parse_selector("time")?;

        let title = doc
            .select(&h1_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let thumbnail_url = doc
            .select(&cover_sel)
            .next()
            .and_then(|img| img.value().attr("src"))
            .and_then(|src| abs_url(&base, src));

        let mut parsed_chapters = Vec::new();
        for element in doc.select(&chap_sel) {
            parsed_chapters.push(parse_chapter(element, &base, &a_sel, &num_sel, &time_sel)?);
        }

        Ok(MangaUpdate {
            manga: SManga {
                url: manga.url,
                title: Some(title),
                thumbnail_url,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: true,
                ..SManga::default()
            },
            chapters: parsed_chapters,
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
        let url_str = Self::chapter_url(chapter);
        let (doc, base) = self.get_doc(&url_str).await?;
        let reader_sel = parse_selector("#reader-data")?;
        let data = doc
            .select(&reader_sel)
            .next()
            .map(|el| el.text().collect::<String>())
            .ok_or_else(|| SourceError::Other("missing #reader-data".to_owned()))?;
        let reader: ReaderDto =
            serde_json::from_str(&data).map_err(|error| SourceError::Other(error.to_string()))?;
        let mut pages = Vec::with_capacity(reader.pages.len());
        for (index, page) in reader.pages.into_iter().enumerate() {
            let image_url = base
                .join(&page.src)
                .map_err(|error| SourceError::Other(error.to_string()))?
                .to_string();
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            });
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.image(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.image(url).await
    }
}
