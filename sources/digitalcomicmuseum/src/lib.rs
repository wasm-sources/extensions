#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::{ElementRef, Html, Selector};
use url::Url;

const NAME: &str = "Digital Comic Museum";
const BASE: &str = "https://digitalcomicmuseum.com";
const ID: i64 = 1_057_298_314_437_889_941;
const BOUNDARY: &str = "dcm-form-boundary";

pub struct DigitalComicMuseum {
    info: SourceInfo,
    net: Net,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|error| SourceError::Other(error.to_string()))
}

fn text_of(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn resolve_url(base: &str, href: &str) -> Option<String> {
    let base = Url::parse(base).ok()?;
    base.join(href.trim()).ok().map(String::from)
}

fn strip_domain(url: &str) -> String {
    let Ok(parsed) = Url::parse(url) else {
        return url.to_owned();
    };
    let mut out = parsed.path().to_owned();
    if let Some(query) = parsed.query() {
        out.push('?');
        out.push_str(query);
    }
    if let Some(fragment) = parsed.fragment() {
        out.push('#');
        out.push_str(fragment);
    }
    out
}

fn parse_stats_list(response: &Response) -> Result<MangasPage, SourceError> {
    let doc = Html::parse_document(&response.text());
    let row_sel = selector("tbody > .mainrow")?;
    let img_sel = selector("img")?;
    let link_sel = selector("a")?;
    let next_sel = selector("img[alt=Next]")?;
    let mut mangas = Vec::new();
    for element in doc.select(&row_sel) {
        let Some(link) = element.select(&link_sel).next() else {
            continue;
        };
        let href = link
            .value()
            .attr("href")
            .and_then(|value| resolve_url(&response.url, value))
            .unwrap_or_default();
        let thumbnail_url = element
            .select(&img_sel)
            .next()
            .and_then(|img| img.value().attr("src"))
            .and_then(|value| resolve_url(&response.url, value));
        mangas.push(SManga {
            url: strip_domain(&href),
            title: Some(text_of(link)),
            thumbnail_url,
            ..SManga::default()
        });
    }
    let has_next_page = doc.select(&next_sel).next().is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn parse_search_list(response: &Response) -> Result<MangasPage, SourceError> {
    let doc = Html::parse_document(&response.text());
    let row_sel = selector("#search-results tbody > tr")?;
    let link_sel = selector("td > a")?;
    let mut mangas = Vec::new();
    for element in doc.select(&row_sel) {
        let Some(link) = element.select(&link_sel).next() else {
            continue;
        };
        let href = link
            .value()
            .attr("href")
            .and_then(|value| resolve_url(&response.url, value))
            .unwrap_or_default();
        mangas.push(SManga {
            url: strip_domain(&href),
            title: Some(text_of(link)),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

fn parse_manga_update(mut manga: SManga, response: &Response) -> Result<MangaUpdate, SourceError> {
    let doc = Html::parse_document(&response.text());
    let border_sel = selector(".tableborder")?;
    let catname_sel = selector("#catname")?;
    let img_sel = selector("table img")?;
    let table_sel = selector("table")?;
    let footer_sel = selector(".tablefooter a:first-of-type")?;

    let elements: Vec<ElementRef<'_>> = doc.select(&border_sel).collect();
    if let Some(&first) = elements.first() {
        manga.title = Some(
            first
                .select(&catname_sel)
                .map(text_of)
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" "),
        );
        manga.thumbnail_url = first
            .select(&img_sel)
            .next()
            .and_then(|img| img.value().attr("src"))
            .and_then(|value| resolve_url(&response.url, value));
        for block in &elements {
            let label = block.select(&catname_sel).next().map(text_of);
            if label.as_deref() == Some("Description") {
                manga.description = block.select(&table_sel).next().map(text_of);
            }
        }
    }
    manga.initialized = true;

    let mut chapters = Vec::new();
    if let Some(&first) = elements.first()
        && let Some(link) = first.select(&footer_sel).next()
        && let Some(href) = link
            .value()
            .attr("href")
            .and_then(|value| resolve_url(&response.url, value))
    {
        let name = first
            .select(&catname_sel)
            .map(text_of)
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        chapters.push(SChapter {
            url: strip_domain(&href),
            name,
            ..SChapter::default()
        });
    }

    Ok(MangaUpdate {
        manga,
        chapters,
        related: None,
    })
}

fn parse_page_list(response: &Response) -> Result<Vec<Page>, SourceError> {
    let doc = Html::parse_document(&response.text());
    let link_sel = selector(".reader-page-list a.reader-page-link")?;
    let mut pages = Vec::new();
    for (index, element) in doc.select(&link_sel).enumerate() {
        let url = element
            .value()
            .attr("href")
            .and_then(|value| resolve_url(&response.url, value))
            .unwrap_or_default();
        pages.push(Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url,
            image_url: None,
            music_key: None,
        });
    }
    Ok(pages)
}

fn parse_image_url(response: &Response) -> Result<String, SourceError> {
    let doc = Html::parse_document(&response.text());
    let img_sel = selector("img.reader-page-image")?;
    doc.select(&img_sel)
        .next()
        .and_then(|img| img.value().attr("src"))
        .and_then(|value| resolve_url(&response.url, value))
        .ok_or_else(|| SourceError::Other("missing reader page image".into()))
}

impl DigitalComicMuseum {
    #[must_use]
    pub fn new(net: Net) -> Self {
        Self {
            info: SourceInfo {
                id: ID,
                name: NAME.into(),
                lang: "en".into(),
                display_name: format!("{NAME} (EN)"),
                supports_latest: true,
                is_configurable: false,
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
            net,
        }
    }

    async fn get(&self, url: &str) -> Result<Response, SourceError> {
        self.net.send(Request::get(url)).await?.success()
    }
}

#[async_trait]
impl Source for DigitalComicMuseum {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let start = page.saturating_sub(1);
        let url = format!("{BASE}/stats.php?ACT=topdl&start={start}00&limit=100");
        parse_stats_list(&self.get(&url).await?)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let start = page.saturating_sub(1);
        let url = format!("{BASE}/stats.php?ACT=latest&start={start}00&limit=100");
        parse_stats_list(&self.get(&url).await?)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let body = format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"terms\"\r\n\r\n{query}\r\n--{BOUNDARY}--\r\n"
        );
        let request = Request::post(format!("{BASE}/index.php?ACT=dosearch"), body.into_bytes())
            .header(
                "Content-Type",
                format!("multipart/form-data; boundary={BOUNDARY}"),
            );
        parse_search_list(&self.net.send(request).await?.success()?)
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE}{}", manga.url);
        parse_manga_update(manga, &self.get(&url).await?)
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|item| format!("{BASE}{}", item.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{BASE}{}", chapter.url);
        parse_page_list(&self.get(&url).await?)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        parse_image_url(&self.get(&page.url).await?)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let image_url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self.fetch_thumbnail(&image_url).await?;
        if let Some(tx) = progress {
            let _sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url).await?.into_fetched())
    }

    async fn set_preference(
        &self,
        _index: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}
