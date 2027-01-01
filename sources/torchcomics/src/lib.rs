mod html;
mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, attr_or_null, doc_base_url, jsoup_text, parse_selector};
use crate::markdown::element_to_markdown;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://to-ti.in";
const SOURCE_ID: i64 = 1_835_566_331_167_834_452;
const STORE_INFO_SLUG: &str = "store_information";
const ONGOING: i32 = 1;

static CHAPTER_NUMBER_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[0-9]+").ok());

pub struct TorchComics {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl TorchComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Torch Comics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Torch Comics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/product/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/story/{}", chapter.url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_listing(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = if page == 1 {
            format!("{BASE_URL}/product")
        } else {
            format!("{BASE_URL}/product_paging?_page={}", page + 1)
        };
        let (doc, base) = self.get_doc(url).await?;
        let mangas = parse_mangas(&doc, &base)?;
        Ok(MangasPage {
            has_next_page: !mangas.is_empty(),
            mangas,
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

fn remove_surrounding(title: &str) -> String {
    title
        .strip_prefix('「')
        .and_then(|rest| rest.strip_suffix('」'))
        .map_or_else(|| title.to_owned(), str::to_owned)
}

fn is_advertisement(url: &str) -> bool {
    url.rsplit('/').next().unwrap_or("").starts_with("AD")
}

fn parse_mangas(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let article_sel = parse_selector("article")?;
    let anchor_sel = parse_selector("a[href*='/product/']")?;
    let heading_sel = parse_selector("h3")?;
    let image_sel = parse_selector("img")?;
    let paragraph_sel = parse_selector("p")?;
    let mut mangas = Vec::new();
    for element in doc.select(&article_sel) {
        let Some(anchor) = element.select(&anchor_sel).next() else {
            continue;
        };
        let slug = abs_url(base, anchor, "href")
            .rsplit("/product/")
            .next()
            .unwrap_or("")
            .trim_matches('/')
            .to_owned();
        let title = element
            .select(&heading_sel)
            .next()
            .map(|heading| remove_surrounding(&jsoup_text(heading)))
            .ok_or_else(|| SourceError::Other("Missing title".to_owned()))?;
        if slug.is_empty() || slug == STORE_INFO_SLUG {
            continue;
        }
        let thumbnail_url = element
            .select(&image_sel)
            .next()
            .and_then(|image| attr_or_null(base, image, "src"));
        let description = element.select(&paragraph_sel).last().map(jsoup_text);
        mangas.push(SManga {
            url: slug,
            title: Some(title),
            thumbnail_url,
            description,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn parse_details(manga: SManga, doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let header_sel = parse_selector(".work_detail header")?;
    let mut manga = manga;
    if let Some(header) = doc.select(&header_sel).next() {
        let title_sel = parse_selector("h3")?;
        let image_sel = parse_selector("img")?;
        if let Some(title) = header.select(&title_sel).next().map(|el| jsoup_text(el)) {
            let title = remove_surrounding(&title);
            if !title.trim().is_empty() {
                manga.title = Some(title);
            }
        }
        if let Some(thumbnail) = header
            .select(&image_sel)
            .next()
            .and_then(|image| attr_or_null(base, image, "src"))
        {
            manga.thumbnail_url = Some(thumbnail);
        }
    }
    let author_sel = parse_selector(".profile p.name")?;
    if let Some(author) = doc
        .select(&author_sel)
        .next()
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
    {
        manga.author = Some(author);
    }
    let description_sel = parse_selector(".work_detail > .description")?;
    if let Some(element) = doc.select(&description_sel).next() {
        let description = element_to_markdown(element, base);
        if !description.trim().is_empty() {
            manga.description = Some(description);
        }
    }
    manga.status = ONGOING;
    manga.initialized = true;
    Ok(manga)
}

fn chapter_number(name: &str) -> f32 {
    CHAPTER_NUMBER_RE
        .as_ref()
        .and_then(|re| re.find(name))
        .and_then(|found| found.as_str().parse::<f32>().ok())
        .unwrap_or(0.0)
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let episode_sel = parse_selector(".episode ul li a")?;
    let episodes: Vec<ElementRef> = doc.select(&episode_sel).collect();
    if episodes.is_empty() {
        return parse_single_chapter(doc, base);
    }
    let span_sel = parse_selector("span")?;
    let mut chapters = Vec::new();
    for element in episodes {
        let slug = abs_url(base, element, "href")
            .rsplit("/story/")
            .next()
            .unwrap_or("")
            .trim_matches('/')
            .to_owned();
        if slug.is_empty() {
            return Err(SourceError::Other("Missing chapter slug".to_owned()));
        }
        let name = element
            .select(&span_sel)
            .next()
            .map(jsoup_text)
            .filter(|text| !text.is_empty())
            .ok_or_else(|| SourceError::Other("Missing chapter name".to_owned()))?;
        let number = chapter_number(&name);
        chapters.push(SChapter {
            url: slug,
            name,
            chapter_number: number,
            date_upload: 0,
            ..SChapter::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

fn parse_single_chapter(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let header_sel = parse_selector(".work_detail header")?;
    let Some(header) = doc.select(&header_sel).next() else {
        return Ok(Vec::new());
    };
    let cover_sel = parse_selector("p.cover a")?;
    let Some(href) = header
        .select(&cover_sel)
        .next()
        .map(|a| abs_url(base, a, "href"))
    else {
        return Ok(Vec::new());
    };
    if !href.contains("/story/") {
        return Ok(Vec::new());
    }
    let title_sel = parse_selector("h3")?;
    let name = header
        .select(&title_sel)
        .next()
        .map(|el| remove_surrounding(&jsoup_text(el)))
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| "1".to_owned());
    Ok(vec![SChapter {
        url: href
            .rsplit("/story/")
            .next()
            .unwrap_or("")
            .trim_matches('/')
            .to_owned(),
        name,
        chapter_number: 1.0,
        date_upload: 0,
        ..SChapter::default()
    }])
}

#[async_trait]
impl Source for TorchComics {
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_listing(page).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        url.query_pairs_mut()
            .append_pair("post_type", "product")
            .append_pair("s", query);
        let (doc, base) = self.get_doc(url.into()).await?;
        Ok(MangasPage {
            mangas: parse_mangas(&doc, &base)?,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(Self::manga_url(&manga)).await?;
        Ok(MangaUpdate {
            manga: parse_details(manga, &doc, &base)?,
            chapters: parse_chapters(&doc, &base)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(Self::chapter_url(chapter)).await?;
        let selector = parse_selector(".manga_page:not(.info_page) span[img-url]")?;
        let mut pages = Vec::new();
        for element in doc.select(&selector) {
            let Some(raw) = attr_or_null(&base, element, "img-url") else {
                continue;
            };
            let url = raw.replacen("http://", "https://", 1);
            if is_advertisement(&url) {
                continue;
            }
            pages.push(Page {
                index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            });
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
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

    #[test]
    fn reads_ascii_chapter_numbers_only() {
        assert_eq!(chapter_number("第17話「心」"), 17.0);
        assert_eq!(chapter_number("第３話"), 0.0);
        assert_eq!(chapter_number("no digits"), 0.0);
    }

    #[test]
    fn strips_japanese_quotes() {
        assert_eq!(remove_surrounding("「トーチとの遭遇」"), "トーチとの遭遇");
        assert_eq!(remove_surrounding("「unclosed"), "「unclosed");
    }

    #[test]
    fn detects_advertisement_images() {
        assert!(is_advertisement("https://to-ti.in/uploads/AD_promo.jpg"));
        assert!(!is_advertisement("https://to-ti.in/uploads/abc.jpg"));
    }
}
