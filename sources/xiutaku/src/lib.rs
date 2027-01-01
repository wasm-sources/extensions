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

const BASE_URL: &str = "https://xiutaku.com";
const SOURCE_ID: i64 = 6_520_733_892_888_572_506;

pub struct Xiutaku {
    info: SourceInfo,
    net: Net,
}

impl Xiutaku {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Xiutaku".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Xiutaku ({})", lang.to_uppercase()),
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

fn paging_start(page: i32) -> i32 {
    20 * (page - 1)
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}{}", manga.url)
}

fn chapter_url(chapter: &SChapter) -> String {
    format!("{BASE_URL}{}", chapter.url)
}

#[async_trait]
impl Source for Xiutaku {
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
        let (doc, base) = self
            .get_doc(&format!("{BASE_URL}/hot?start={}", paging_start(page)))
            .await?;
        parse_mangas_page(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_doc(&format!("{BASE_URL}/?start={}", paging_start(page)))
            .await?;
        parse_mangas_page(&doc, &base)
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
            .append_pair("start", &paging_start(page).to_string());
        let (doc, base) = self.get_doc(url.as_str()).await?;
        parse_mangas_page(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&manga_url(&manga)).await?;
        let details = manga_details_parse(&doc)?;
        let chapters = chapter_list_parse(&doc, &base);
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
        let sel = selector(".article-fulltext img")?;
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

fn parse_mangas_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let items = selector(".blog > div")?;
    let mut mangas = Vec::new();
    for element in doc.select(&items) {
        mangas.push(manga_from_element(element, base)?);
    }
    let next = selector(".pagination-next:not([disabled])")?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next).next().is_some(),
    })
}

fn manga_from_element(element: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link_sel = selector(".item-content .item-link")?;
    let link = element
        .select(&link_sel)
        .next()
        .ok_or_else(|| SourceError::Other("Link is mandatory".to_owned()))?;
    let img = selector("img")?;
    Ok(SManga {
        url: strip_prefix(&abs_url(base, link, "href"), BASE_URL),
        title: Some(jsoup_text(link)),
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

fn manga_details_parse(doc: &Html) -> Result<SManga, SourceError> {
    let header = selector(".article-header")?;
    let title = doc
        .select(&header)
        .next()
        .ok_or_else(|| SourceError::Other("Title is mandatory".to_owned()))?;
    let description = description_element(doc).map(jsoup_text);
    let genre = doc.select(&selector(".article-tags")?).next().map(|tags| {
        selector(".tags > .tag").map_or_else(
            |_| String::new(),
            |tag_sel| {
                tags.select(&tag_sel)
                    .map(|tag| jsoup_text(tag).trim_start_matches('#').to_owned())
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        )
    });
    Ok(SManga {
        title: Some(jsoup_text(title)),
        description,
        genre,
        status: 2,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        ..SManga::default()
    })
}

fn description_element(doc: &Html) -> Option<ElementRef<'_>> {
    let infos = selector(".article-info").ok()?;
    let small = selector("small").ok()?;
    doc.select(&infos)
        .find(|info| info.select(&small).next().is_none())
}

fn chapter_list_parse(doc: &Html, base: &Url) -> Vec<SChapter> {
    let date_upload = date_upload(doc);
    let max_page = selector(".pagination-list > span:last-child > a")
        .ok()
        .and_then(|sel| doc.select(&sel).next())
        .and_then(|element| jsoup_text(element).trim().parse::<i32>().ok())
        .unwrap_or(1);
    let base_url_string = base.as_str().split('?').next().unwrap_or_default();
    (1..=max_page)
        .rev()
        .map(|page| SChapter {
            url: strip_prefix(&format!("{base_url_string}?page={page}"), BASE_URL),
            name: format!("Page {page}"),
            date_upload,
            ..SChapter::default()
        })
        .collect()
}

fn date_upload(doc: &Html) -> i64 {
    let Ok(small_sel) = selector(".article-info > small") else {
        return 0;
    };
    let Some(small) = doc.select(&small_sel).next() else {
        return 0;
    };
    let text = jsoup_text(small);
    let text = text.strip_prefix('🕒').unwrap_or(&text);
    parse_date(text)
}

fn parse_date(text: &str) -> i64 {
    let Some((time, date)) = text.split_once(' ') else {
        return 0;
    };
    let (Some(hour), Some(minute)) = (time.get(0..2), time.get(3..5)) else {
        return 0;
    };
    let mut parts = date.split('-');
    let (Some(day), Some(month), Some(year)) = (parts.next(), parts.next(), parts.next()) else {
        return 0;
    };
    let (Ok(hour), Ok(minute)) = (hour.parse::<u32>(), minute.parse::<u32>()) else {
        return 0;
    };
    let (Ok(day), Ok(month), Ok(year)) = (
        day.parse::<u32>(),
        month.parse::<u32>(),
        year.parse::<i32>(),
    ) else {
        return 0;
    };
    chrono::NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(hour, minute, 0))
        .map_or(0, |date| date.and_utc().timestamp_millis())
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_prefix(value: &str, prefix: &str) -> String {
    value.strip_prefix(prefix).unwrap_or(value).to_owned()
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    let value = element.attr(attr).unwrap_or_default().trim();
    if value.is_empty() {
        return String::new();
    }
    if Url::parse(value).is_ok() {
        return value.to_owned();
    }
    base.join(value).map_or_default(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paging_start_steps_by_twenty() {
        assert_eq!(paging_start(1), 0);
        assert_eq!(paging_start(2), 20);
        assert_eq!(paging_start(4), 60);
    }

    #[test]
    fn dates_parse_as_utc() {
        assert_eq!(parse_date("04:46 25-11-2026"), 1_795_581_960_000);
        assert_eq!(parse_date("17:50 30-11-2026"), 1_796_061_000_000);
        assert_eq!(parse_date("nonsense"), 0);
        assert_eq!(parse_date("04:46 31-02-2026"), 0);
        assert_eq!(parse_date(""), 0);
    }

    fn document(html: &str) -> Html {
        Html::parse_document(html)
    }

    #[test]
    fn chapters_come_from_the_last_pagination_page_down_to_one() {
        let html = document(
            r#"
            <div class="article-info"><small>
                🕒04:46 25-11-2026            </small></div>
            <div class="article-info">the description</div>
            <div class="pagination-list">
                <span><a href="/19735">1</a></span>
                <span><a href="/19735?page=2">2</a></span>
                <span><a href="/19735?page=3">3</a></span>
            </div>
            "#,
        );
        let base = Url::parse("https://xiutaku.com/19735").expect("base");
        let chapters = chapter_list_parse(&html, &base);
        let names: Vec<_> = chapters.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Page 3", "Page 2", "Page 1"]);
        assert_eq!(chapters.first().unwrap().url, "/19735?page=3");
        assert_eq!(chapters.first().unwrap().date_upload, 1_795_581_960_000);
        assert_eq!(chapters.first().unwrap().chapter_number, -1.0);
    }

    #[test]
    fn missing_pagination_falls_back_to_a_single_chapter() {
        let html = document("<div>nothing</div>");
        let base = Url::parse("https://xiutaku.com/19735?page=2").expect("base");
        let chapters = chapter_list_parse(&html, &base);
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().url, "/19735?page=1");
        assert_eq!(chapters.first().unwrap().date_upload, 0);
    }

    #[test]
    fn description_skips_the_article_info_that_holds_the_date() {
        let html = document(
            r#"
            <div class="article-info"><small>🕒04:46 25-11-2026</small></div>
            <div class="article-info">[XiuRen]&nbsp; FW0904</div>
            "#,
        );
        let description = description_element(&html).map(jsoup_text);
        assert_eq!(description.as_deref(), Some("[XiuRen] FW0904"));
    }

    #[test]
    fn details_strip_the_tag_hash_and_require_a_title() {
        let html = document(
            r#"
            <div class="article-header"><h1>T</h1></div>
            <div class="article-tags"><div class="tags">
                <a class="tag"><span>#XiuRen</span></a>
                <a class="tag"><span>#王馨瑶</span></a>
            </div></div>
            "#,
        );
        let manga = manga_details_parse(&html).expect("details");
        assert_eq!(manga.title.as_deref(), Some("T"));
        assert_eq!(manga.genre.as_deref(), Some("XiuRen, 王馨瑶"));
        assert_eq!(manga.status, 2);
        assert!(manga.initialized);
        assert!(manga_details_parse(&document("<div>none</div>")).is_err());
    }

    #[test]
    fn list_urls_drop_the_site_prefix() {
        let html = document(
            r#"
            <div class="blog">
                <div><a class="item-link" href="https://xiutaku.com/19735"><img src="/thumb.jpg"></a>
                     <div class="item-content"><h2><a class="item-link" href="/19735">
                         [XiuRen秀人网] Title
                     </a></h2></div></div>
            </div>
            "#,
        );
        let base = Url::parse("https://xiutaku.com/hot?start=0").expect("base");
        let page = parse_mangas_page(&html, &base).expect("page");
        assert_eq!(page.mangas.len(), 1);
        assert_eq!(page.mangas.first().unwrap().url, "/19735");
        assert_eq!(
            page.mangas.first().unwrap().title.as_deref(),
            Some("[XiuRen秀人网] Title")
        );
        assert_eq!(
            page.mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://xiutaku.com/thumb.jpg")
        );
        assert!(!page.has_next_page);
    }
}
