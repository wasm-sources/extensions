#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 6_230_622_879_116_184_108;
const MIRRORS: &[&str; 2] = &["https://www.311s.com", "https://www.m206.com"];
const MIRROR_LABELS: &[&str] = &["www.311s.com", "www.m206.com"];
const PREF_MIRROR: &str = "preferred_mirror";
const MIRROR_TITLE: &str = "镜像站点";
const AUTHOR_PREFIX: &str = "作者：";

pub struct Manhuashe {
    info: SourceInfo,
    net: Net,
    mirror: Mutex<usize>,
}

impl Manhuashe {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "漫画社".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("漫画社 ({})", lang.to_uppercase()),
                base_url: Some(MIRRORS[0].to_owned()),
                home_url: Some(MIRRORS[0].to_owned()),
            },
            net,
            mirror: Mutex::new(0),
        }
    }

    fn base_url(&self) -> &'static str {
        let index = self.mirror.lock().map_or(0, |mirror| *mirror);
        MIRRORS.get(index).copied().unwrap_or(MIRRORS[0])
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let index = self.mirror.lock().map_or(0, |mirror| *mirror);
        vec![Preference::ListPreference {
            key: Some(PREF_MIRROR.to_owned()),
            title: Some(MIRROR_TITLE.to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(index.to_string()),
            default: Some("0".to_owned()),
            entries: MIRROR_LABELS
                .iter()
                .map(|label| (*label).to_owned())
                .collect(),
            entry_values: (0..MIRRORS.len()).map(|value| value.to_string()).collect(),
        }]
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    async fn fetch_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&url).await?;
        parse_manga(&doc, &base)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if !url.path().starts_with("/comic_") {
            return Ok(None);
        }
        let manga = SManga {
            url: strip_domain(url.as_str()),
            ..SManga::default()
        };
        let update = self.manga_update(manga, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
    }
}

#[async_trait]
impl Source for Manhuashe {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(text) = value
            && let Ok(mut mirror) = self.mirror.lock()
        {
            *mirror = text
                .parse::<usize>()
                .unwrap_or(0)
                .min(MIRRORS.len().saturating_sub(1));
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list(format!(
            "{}/category/order/hits/page/{page}",
            self.base_url()
        ))
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list(format!(
            "{}/category/order/addtime/page/{page}",
            self.base_url()
        ))
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = http_url(query) {
            let mangas = self.manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        self.fetch_list(format!("{}/search/{query}/{page}", self.base_url()))
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self
            .get_doc(&format!("{}{}", self.base_url(), manga.url))
            .await?;
        let mut manga = parse_details(manga, &doc, &base)?;
        manga.initialized = true;
        let chapters = parse_chapters(&doc, &base)?;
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
        let base_url = self.base_url();
        let manga_url = manga.map(|manga| format!("{base_url}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base_url}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, _) = self
            .get_doc(&format!("{}{}", self.base_url(), chapter.url))
            .await?;
        let images = selector("div.comic-content > img")?;
        Ok(doc
            .select(&images)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.attr("src").unwrap_or_default().to_owned()),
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

fn parse_manga(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let items = selector("div.comic-list > div.comic-item")?;
    let title = selector("h3 a")?;
    let link = selector("a")?;
    let image = selector("img")?;
    let mangas: Vec<SManga> = doc
        .select(&items)
        .map(|item| {
            let title = item
                .select(&title)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
            let url = item
                .select(&link)
                .next()
                .map(|element| strip_domain(&abs_url(base, element, "href")))
                .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
            let thumbnail_url = item
                .select(&image)
                .next()
                .and_then(|element| element.attr("src"))
                .map(str::to_owned)
                .ok_or_else(|| SourceError::Other("missing manga thumbnail".to_owned()))?;
            Ok(SManga {
                url,
                title: Some(title),
                thumbnail_url: non_empty(thumbnail_url),
                artist: None,
                author: None,
                description: None,
                genre: None,
                status: 0,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: Map::new(),
                ..Default::default()
            })
        })
        .collect::<Result<_, SourceError>>()?;
    let next = selector("div.pagination > a.next")?;
    let current = selector("div.pagination > a.on")?;
    let next_page = doc
        .select(&next)
        .next()
        .and_then(|element| element.attr("href"))
        .ok_or_else(|| SourceError::Other("missing next page".to_owned()))?;
    let current_page = doc
        .select(&current)
        .next()
        .and_then(|element| element.attr("href"))
        .ok_or_else(|| SourceError::Other("missing current page".to_owned()))?;
    Ok(MangasPage {
        mangas,
        has_next_page: next_page != current_page,
    })
}

fn parse_details(manga: SManga, doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = selector("div.comic-meta-info > h1")?;
    let cover = selector("div.comic-cover-large > img")?;
    let items = selector("div.comic-stats > div.stat-item")?;
    let tags = selector("div.comic-meta-info > div.comic-tags > span")?;
    let description = selector("div.comic-description > p")?;

    let title = doc
        .select(&title)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let thumbnail_url = doc
        .select(&cover)
        .next()
        .map(|element| abs_url(base, element, "src"))
        .ok_or_else(|| SourceError::Other("missing manga cover".to_owned()))?;
    let author = doc
        .select(&items)
        .find(|stat| jsoup_text(*stat).contains(AUTHOR_PREFIX))
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga author".to_owned()))?;
    let genre = doc
        .select(&tags)
        .next()
        .map(|element| jsoup_text(element).replace(' ', ", "));
    let description = doc
        .select(&description)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga description".to_owned()))?;
    let status = match doc.select(&tags).next_back().map(jsoup_text).as_deref() {
        Some("连载" | "连载中") => 1,
        Some("完结" | "已完结") => 2,
        _ => 0,
    };

    Ok(SManga {
        url: manga.url,
        title: Some(title),
        thumbnail_url: non_empty(thumbnail_url),
        artist: None,
        author: non_empty(author.trim_start_matches(AUTHOR_PREFIX).to_owned()),
        description: non_empty(description),
        genre: genre.and_then(non_empty),
        status,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let items = selector("#chapter-list > div.chapter-item > a")?;
    let mut chapters: Vec<SChapter> = doc
        .select(&items)
        .map(|element| SChapter {
            url: strip_domain(&abs_url(base, element, "href")),
            name: jsoup_text(element),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: 0,
            memo: Map::new(),
            ..Default::default()
        })
        .collect();
    chapters.reverse();
    Ok(chapters)
}

fn http_url(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn non_empty(value: String) -> Option<String> {
    (!value.is_empty()).then_some(value)
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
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

    fn base() -> Url {
        Url::parse("https://www.311s.com/category/order/hits/page/1").unwrap()
    }

    #[test]
    fn parse_manga_reads_the_grid() {
        let html = Html::parse_document(
            r#"<div class="comic-list">
                 <div class="comic-item">
                   <a href="/comic_13871.html" class="comic-cover"><img src="https://cdn.example.test/cover.webp" /></a>
                   <h3><a href="/comic_13871.html" title="示例漫画">示例漫画</a></h3>
                 </div>
               </div>
               <div class="pagination">
                 <a class="on" href="/category/order/hits">1</a>
                 <a class="next" href="/category/order/hits/page/2">下一页</a>
               </div>"#,
        );
        let page = parse_manga(&html, &base()).unwrap();
        assert_eq!(page.mangas.len(), 1);
        assert_eq!(page.mangas.first().unwrap().url, "/comic_13871.html");
        assert_eq!(
            page.mangas.first().unwrap().title.as_deref(),
            Some("示例漫画")
        );
        assert_eq!(
            page.mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://cdn.example.test/cover.webp")
        );
        assert!(page.has_next_page);
    }

    #[test]
    fn parse_details_reads_the_metadata() {
        let html = Html::parse_document(
            r#"<div class="comic-cover-large"><img src="https://cdn.example.test/cover.webp" /></div>
               <div class="comic-meta-info">
                 <h1>示例漫画</h1>
                 <div class="comic-stats">
                   <div class="stat-item"><span>评分：9.9</span></div>
                   <div class="stat-item"><span>作者：某某</span></div>
                 </div>
                 <div class="comic-tags"><span class="tag">热血 玄幻</span><span class="tag">连载</span></div>
               </div>
               <div class="comic-description"><p>摘要</p></div>"#,
        );
        let manga = SManga::default();
        let manga = parse_details(manga, &html, &base()).unwrap();
        assert_eq!(manga.title.as_deref(), Some("示例漫画"));
        assert_eq!(manga.author.as_deref(), Some("某某"));
        assert_eq!(manga.genre.as_deref(), Some("热血, 玄幻"));
        assert_eq!(manga.description.as_deref(), Some("摘要"));
        assert_eq!(manga.status, 1);
    }

    #[test]
    fn http_urls_are_detected() {
        assert!(http_url("https://www.311s.com/comic_13871.html").is_some());
        assert!(http_url("love").is_none());
        assert!(http_url("ftp://example.test/x").is_none());
    }

    #[test]
    fn strip_domain_keeps_the_path() {
        assert_eq!(
            strip_domain("https://www.311s.com/comic_13871.html"),
            "/comic_13871.html"
        );
    }
}
