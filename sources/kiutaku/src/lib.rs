#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://kiutaku.com";
const SOURCE_ID: i64 = 3_040_035_304_874_076_216;

pub struct Kiutaku {
    info: SourceInfo,
    net: Net,
}

impl Kiutaku {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Kiutaku".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Kiutaku ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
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
}

fn get_page(page: i32) -> String {
    ((page - 1) * 20).to_string()
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}{}", manga.url)
}

fn chapter_url(chapter: &SChapter) -> String {
    format!("{BASE_URL}{}", chapter.url)
}

#[async_trait]
impl Source for Kiutaku {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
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
        let url = format!("{BASE_URL}/hot?start={}", get_page(page));
        let (doc, base) = self.get_doc(&url).await?;
        parse_manga_list(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/?start={}", get_page(page));
        let (doc, base) = self.get_doc(&url).await?;
        parse_manga_list(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url =
            Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("search", query)
            .append_pair("start", &get_page(page));
        let (doc, base) = self.get_doc(url.as_str()).await?;
        parse_manga_list(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&manga_url(&manga)).await?;
        let details = parse_manga_details(&doc, manga)?;
        let chapters = parse_chapters(&doc, &base)?;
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
        let manga_url = manga.map(manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&chapter_url(chapter)).await?;
        let sel = selector("div.article-fulltext img[src]")?;
        Ok(doc
            .select(&sel)
            .enumerate()
            .map(|(index, element)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, element, "src")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let items = selector("div.blog > div.items-row")?;
    let mut mangas = Vec::new();
    for element in doc.select(&items) {
        mangas.push(manga_from_element(element, base)?);
    }
    let next = selector("nav > a.pagination-next:not([disabled])")?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next).next().is_some(),
    })
}

fn manga_from_element(element: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link = selector("a.item-link")?;
    let anchor = element
        .select(&link)
        .next()
        .ok_or_else(|| SourceError::Other("missing item link".to_owned()))?;
    let img = selector("img")?;
    let heading = selector("h2")?;
    Ok(SManga {
        url: strip_domain(&resolve(base, anchor.attr("href").unwrap_or_default())),
        title: Some(
            element
                .select(&heading)
                .next()
                .map_or_else(|| "Cosplay".to_owned(), jsoup_text),
        ),
        thumbnail_url: element
            .select(&img)
            .next()
            .map(|img| abs_url(base, img, "src")),
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        ..SManga::default()
    })
}

fn parse_manga_details(doc: &Html, mut manga: SManga) -> Result<SManga, SourceError> {
    let header = selector("div.article-header")?;
    let title = doc
        .select(&header)
        .next()
        .ok_or_else(|| SourceError::Other("missing article header".to_owned()))?;
    manga.status = 2;
    manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
    manga.title = Some(jsoup_text(title));
    manga.genre = match doc.select(&selector("div.article-tags")?).next() {
        Some(tags) => {
            let spans = selector("a.tag > span")?;
            Some(
                tags.select(&spans)
                    .map(|span| jsoup_text(span).trim_start_matches('#').to_owned())
                    .collect::<Vec<_>>()
                    .join(", "),
            )
        }
        None => None,
    };
    manga.initialized = true;
    Ok(manga)
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let navs = selector("nav.pagination")?;
    let anchors = selector("a")?;
    let mut chapters = Vec::new();
    for nav in doc.select(&navs) {
        if nav
            .prev_siblings()
            .filter_map(ElementRef::wrap)
            .any(|sibling| sibling.value().name() == "nav")
        {
            continue;
        }
        for anchor in nav.select(&anchors) {
            let text = jsoup_text(anchor);
            chapters.push(SChapter {
                url: strip_domain(&resolve(base, anchor.attr("href").unwrap_or_default())),
                name: format!("Page {text}"),
                chapter_number: text.trim().parse::<f32>().unwrap_or(1.0),
                scanlator: None,
                date_upload: 0,
                memo: serde_json::Map::new(),
                ..Default::default()
            });
        }
        break;
    }
    chapters.reverse();
    Ok(chapters)
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn resolve(base: &Url, value: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        return String::new();
    }
    if Url::parse(value).is_ok() {
        return value.to_owned();
    }
    base.join(value).map_or_default(Into::into)
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    resolve(base, element.attr(attr).unwrap_or_default())
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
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
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paging_offset_is_twenty_per_page() {
        assert_eq!(get_page(1), "0");
        assert_eq!(get_page(2), "20");
        assert_eq!(get_page(5), "80");
    }

    fn document(html: &str) -> Html {
        Html::parse_document(html)
    }

    #[test]
    fn chapters_come_from_the_first_pagination_in_reverse() {
        let html = document(
            r#"
            <div><nav class="navbar"><a href="/x">menu</a></nav></div>
            <nav class="pagination"><a href="/7514">1</a><a href="/7514?page=2">2</a></nav>
            <nav class="pagination"><a href="/7514?page=9">9</a></nav>
            "#,
        );
        let base = Url::parse("https://kiutaku.com/7514").expect("base");
        let chapters = parse_chapters(&html, &base).expect("chapters");
        let names: Vec<_> = chapters.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Page 2", "Page 1"]);
        assert_eq!(chapters.first().unwrap().chapter_number, 2.0);
        assert_eq!(chapters.first().unwrap().url, "/7514?page=2");
        assert_eq!(chapters.get(1).unwrap().url, "/7514");
    }

    #[test]
    fn non_numeric_chapter_text_falls_back_to_one() {
        let html = document(r#"<nav class="pagination"><a href="/1">Next</a></nav>"#);
        let base = Url::parse("https://kiutaku.com/1").expect("base");
        let chapters = parse_chapters(&html, &base).expect("chapters");
        assert_eq!(chapters.first().unwrap().name, "Page Next");
        assert_eq!(chapters.first().unwrap().chapter_number, 1.0);
    }

    #[test]
    fn resolve_keeps_absolute_urls_byte_for_byte() {
        let base = Url::parse("https://kiutaku.com/7514").expect("base");
        assert_eq!(
            resolve(&base, "https://mitaku.net/a/Machi-馬吉-Cover.jpg"),
            "https://mitaku.net/a/Machi-馬吉-Cover.jpg"
        );
        assert_eq!(resolve(&base, "/7514"), "https://kiutaku.com/7514");
    }

    #[test]
    fn strip_domain_keeps_path_and_query() {
        assert_eq!(
            strip_domain("https://kiutaku.com/7514?page=4"),
            "/7514?page=4"
        );
        assert_eq!(strip_domain("https://kiutaku.com/7514"), "/7514");
    }

    #[test]
    fn jsoup_text_collapses_whitespace() {
        let html = Html::parse_fragment("<h2>\n  Byoru – Yaniko  Satou\n</h2>");
        let heading = html.root_element().first_child().and_then(ElementRef::wrap);
        assert_eq!(
            heading.map(jsoup_text).as_deref(),
            Some("Byoru – Yaniko Satou")
        );
    }

    #[test]
    fn genre_drops_the_leading_hash_and_joins_with_commas() {
        let html = document(
            r#"<div class="article-header"><h1>T</h1></div>
            <div class="article-tags"><div class="tags">
                <a class="tag"><span>#Byoru</span></a>
                <a class="tag"><span>#Yani Neko</span></a>
            </div></div>"#,
        );
        let manga = parse_manga_details(&html, SManga::default()).expect("details");
        assert_eq!(manga.genre.as_deref(), Some("Byoru, Yani Neko"));
        assert_eq!(manga.title.as_deref(), Some("T"));
        assert_eq!(manga.status, 2);
        assert_eq!(manga.update_strategy, UpdateStrategy::OnlyFetchOnce);
        assert!(manga.initialized);
    }

    #[test]
    fn details_require_an_article_header() {
        let html = document(r#"<div class="article-tags"></div>"#);
        assert!(parse_manga_details(&html, SManga::default()).is_err());
    }
}
