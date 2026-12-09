#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentaithai.com";
const SOURCE_ID: i64 = 2_702_202_332_509_828_044;
const TITLE: &str = "HentaiThai";
const ITEMS_PER_PAGE: usize = 24;

static NEXT_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"/next-(\d+)").ok());
static ITEMS: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("a.doujin-item").ok());
static COVER_IMAGE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".doujin-cover img").ok());
static PAGE_TITLE: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("title").ok());
static PAGE_IMAGES: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("section#image-container figure.manga-page img").ok());

pub struct HentaiThaiCom {
    info: SourceInfo,
    net: Net,
    start_id: Mutex<Option<i32>>,
}

impl HentaiThaiCom {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: TITLE.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{TITLE} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            start_id: Mutex::new(None),
        }
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn start_id(&self) -> Result<i32, SourceError> {
        if let Ok(guard) = self.start_id.lock()
            && let Some(id) = *guard
        {
            return Ok(id);
        }
        let (doc, _) = self.get_document(format!("{BASE_URL}/")).await?;
        let html = doc.html();
        let id = NEXT_RE
            .as_ref()
            .and_then(|re| re.captures(&html))
            .and_then(|captures| captures.get(1))
            .and_then(|matched| matched.as_str().parse::<i32>().ok())
            .unwrap_or(0);
        if let Ok(mut guard) = self.start_id.lock() {
            *guard = Some(id);
        }
        Ok(id)
    }

    fn listing(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
        let selector = ITEMS
            .as_ref()
            .ok_or_else(|| SourceError::Other("invalid selector a.doujin-item".to_owned()))?;
        let cover = COVER_IMAGE
            .as_ref()
            .ok_or_else(|| SourceError::Other("invalid selector .doujin-cover img".to_owned()))?;
        doc.select(selector)
            .map(|element| listing_parse(element, cover, base))
            .collect()
    }
}

fn listing_parse(
    element: ElementRef<'_>,
    cover: &Selector,
    base: &Url,
) -> Result<SManga, SourceError> {
    let href = element.attr("href").unwrap_or_default();
    let absolute = base
        .join(href)
        .map_err(|error| SourceError::Other(format!("invalid entry url {href}: {error}")))?;
    let url = absolute.path().trim_start_matches('/').to_owned();
    let raw_title = match element.attr("title") {
        Some(title) if !title.is_empty() => title.to_owned(),
        _ => element
            .select(cover)
            .next()
            .map_or_else(String::new, |image| {
                image.attr("alt").unwrap_or_default().to_owned()
            }),
    };
    if raw_title.trim().is_empty() {
        return Err(SourceError::Other(format!("Empty title for entry: {url}")));
    }
    let thumbnail_url = element
        .select(cover)
        .next()
        .and_then(|image| image.attr("src"))
        .filter(|src| !src.is_empty())
        .map(str::to_owned);
    Ok(SManga {
        url,
        title: Some(raw_title),
        thumbnail_url,
        ..SManga::default()
    })
}

fn page_image_urls(doc: &Html) -> Result<Vec<String>, SourceError> {
    let selector = PAGE_IMAGES.as_ref().ok_or_else(|| {
        SourceError::Other(
            "invalid selector section#image-container figure.manga-page img".to_owned(),
        )
    })?;
    Ok(doc
        .select(selector)
        .map(|image| image.attr("src").unwrap_or_default().to_owned())
        .filter(|src| src.contains("/thai/"))
        .collect())
}

fn page_title(doc: &Html) -> Result<String, SourceError> {
    let selector = PAGE_TITLE
        .as_ref()
        .ok_or_else(|| SourceError::Other("invalid selector title".to_owned()))?;
    Ok(doc
        .select(selector)
        .next()
        .map_or_default(|title| jsoup_text(title).trim().to_owned()))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[async_trait]
impl Source for HentaiThaiCom {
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
        let (doc, base) = self.get_document(format!("{BASE_URL}/top-doujin/")).await?;
        Ok(MangasPage {
            mangas: Self::listing(&doc, &base)?,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let start_id = self.start_id().await?;
        let offset = (page - 1).saturating_mul(24);
        let url = format!("{BASE_URL}/next-{}", start_id - offset);
        let (doc, base) = self.get_document(url).await?;
        let mangas = Self::listing(&doc, &base)?;
        Ok(MangasPage {
            has_next_page: mangas.len() >= ITEMS_PER_PAGE,
            mangas,
        })
    }

    async fn search(
        &self,
        _page: i32,
        _query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, _) = self
            .get_document(format!("{BASE_URL}/{}", manga.url))
            .await?;
        let raw_title = page_title(&doc)?;
        if raw_title.is_empty() {
            return Err(SourceError::Other(format!("Empty title for {}", manga.url)));
        }
        manga.title = Some(raw_title);
        manga.thumbnail_url = page_image_urls(&doc)?
            .into_iter()
            .next()
            .filter(|src| !src.is_empty());
        manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
        manga.initialized = true;
        let chapters = vec![SChapter {
            url: manga.url.clone(),
            name: "Oneshot".to_owned(),
            ..SChapter::default()
        }];
        Ok(MangaUpdate { manga, chapters })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, _) = self
            .get_document(format!("{BASE_URL}/{}", chapter.url))
            .await?;
        Ok(page_image_urls(&doc)?
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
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
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _ = sender.send(100).await;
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

    fn selector(css: &str) -> Selector {
        Selector::parse(css).expect("selector")
    }

    #[test]
    fn entry_urls_keep_the_encoded_path_without_the_leading_slash() {
        let base = Url::parse("https://hentaithai.com/top-doujin/").expect("base");
        let cover = selector(".doujin-cover img");
        let doc = Html::parse_document(
            r#"<a class="doujin-item" href="/t53664" title="A title"><div class="doujin-cover"><img src="https://s2.example/1.webp" alt="alt"></div></a>"#,
        );
        let item = doc.select(&selector("a.doujin-item")).next().expect("item");
        let manga = listing_parse(item, &cover, &base).expect("manga");
        assert_eq!(manga.url, "t53664");
        assert_eq!(manga.title.as_deref(), Some("A title"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://s2.example/1.webp")
        );
    }

    #[test]
    fn a_blank_title_is_an_error() {
        let base = Url::parse("https://hentaithai.com/top-doujin/").expect("base");
        let cover = selector(".doujin-cover img");
        let doc = Html::parse_document(
            r#"<a class="doujin-item" href="/t1" title=""><div class="doujin-cover"><img src="x" alt=" "></div></a>"#,
        );
        let item = doc.select(&selector("a.doujin-item")).next().expect("item");
        assert!(listing_parse(item, &cover, &base).is_err());
    }

    #[test]
    fn page_images_keep_only_the_thai_layers() {
        let doc = Html::parse_document(
            r#"<section id="image-container">
                <figure class="manga-page"><img src="https://s2.example/clean/1.webp"><img src="https://s2.example/thai/1.webp"></figure>
                <figure class="manga-page"><img src="https://s1.example/image/other/bw.jpg"></figure>
            </section>"#,
        );
        assert_eq!(
            page_image_urls(&doc).expect("images"),
            ["https://s2.example/thai/1.webp"]
        );
    }

    #[test]
    fn start_ids_come_from_the_first_next_link() {
        let re = NEXT_RE.as_ref().expect("regex");
        let captures = re.captures("/next-53809").expect("match");
        assert_eq!(
            captures
                .get(1)
                .map(|m| m.as_str().parse::<i32>())
                .transpose()
                .expect("id"),
            Some(53809)
        );
        assert!(re.captures("/top-doujin/").is_none());
    }
}
