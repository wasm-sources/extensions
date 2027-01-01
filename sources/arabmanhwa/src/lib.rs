mod date;
mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_relative_date;
use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector, strip_domain};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://arabmanhwa.com";
const SOURCE_ID: i64 = 5_823_096_631_874_106_406;
const NAME: &str = "ArabManhwa";

pub struct ArabManhwa {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl ArabManhwa {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    fn request_url(path: &str) -> Result<String, SourceError> {
        Url::parse(&format!("{BASE_URL}{path}"))
            .map(Into::into)
            .map_err(|error| SourceError::Other(format!("invalid url {path}: {error}")))
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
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

    async fn browse(&self, page: i32, sort: Option<&str>) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(browse_url(page, sort)).await?;
        parse_list(&doc, &base)
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        if base.host_str() != url.host_str() {
            return Ok(None);
        }
        if url.path_segments().and_then(|mut segments| segments.next()) != Some("manga") {
            return Ok(None);
        }
        let path = url.path().to_owned();
        let (doc, base) = self.get_doc(url.to_string()).await?;
        let mut manga = parse_details(&doc, &base)?;
        manga.url = path;
        Ok(Some(manga))
    }
}

fn browse_url(page: i32, sort: Option<&str>) -> String {
    let mut url = format!("{BASE_URL}/manga/");
    if page > 1 {
        let _formatted = write!(url, "page/{page}/");
    }
    if let Some(sort) = sort {
        let _formatted = write!(url, "?sort={sort}");
    }
    url
}

fn search_url(page: i32, query: &str) -> String {
    let mut url = BASE_URL.to_owned();
    if page > 1 {
        let _formatted = write!(url, "/page/{page}");
    }
    url.push('/');
    url.push('?');
    url.push_str(
        &url::form_urlencoded::Serializer::new(String::new())
            .append_pair("s", query)
            .finish()
            .replace('+', "%20"),
    );
    url
}

fn query_is_url(query: &str) -> Option<Url> {
    Url::parse(query)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

fn parse_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let mut mangas = Vec::new();
    for card in doc.select(&parse_selector("article.card")?) {
        let link = card
            .select(&parse_selector("a.card__cover")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing card cover link".to_owned()))?;
        let title = card
            .select(&parse_selector(".card__title")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(title)),
            thumbnail_url: card
                .select(&parse_selector("img")?)
                .next()
                .map(|image| abs_url(base, image, "src")),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&parse_selector("a[rel=next]")?).next().is_some(),
    })
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = doc
        .select(&parse_selector("h1.thead__title")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let status = if doc
        .select(&parse_selector(".thead__badges .badge--ongoing")?)
        .next()
        .is_some()
    {
        1
    } else if doc
        .select(&parse_selector(".thead__badges .badge--completed")?)
        .next()
        .is_some()
    {
        2
    } else {
        0
    };
    let genre: Vec<String> = doc
        .select(&parse_selector(".tgenres a")?)
        .map(jsoup_text)
        .collect();
    Ok(SManga {
        title: Some(jsoup_text(title)),
        thumbnail_url: doc
            .select(&parse_selector(".thead__cover img")?)
            .next()
            .map(|image| abs_url(base, image, "src")),
        description: doc
            .select(&parse_selector("#syn-body")?)
            .next()
            .map(jsoup_text),
        genre: Some(genre.join(", ")),
        status,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        ..SManga::default()
    })
}

fn parse_chapters(
    doc: &Html,
    base: &Url,
    known: &HashMap<String, i64>,
    now_ms: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters = Vec::new();
    for row in doc.select(&parse_selector("a.chapter-row")?) {
        let url = strip_domain(&abs_url(base, row, "href"));
        let name = row
            .select(&parse_selector(".chapter-row__l")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter title".to_owned()))?;
        let date_text = row
            .select(&parse_selector(".chapter-row__d")?)
            .next()
            .map_or_else(String::new, jsoup_text);
        chapters.push(SChapter {
            url: url.clone(),
            name: jsoup_text(name),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: parse_relative_date(&date_text, known.get(&url).copied(), now_ms),
            memo: serde_json::Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

#[async_trait]
impl Source for ArabManhwa {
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
        self.browse(page, Some("popular")).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, None).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = query_is_url(query) {
            return Ok(match self.get_manga_by_url(&url).await? {
                Some(manga) => MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                },
                None => MangasPage::default(),
            });
        }
        let (doc, base) = self.get_doc(search_url(page, query)).await?;
        parse_list(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(Self::request_url(&manga.url)?).await?;
        let known: HashMap<String, i64> = chapters
            .into_iter()
            .map(|chapter| (chapter.url, chapter.date_upload))
            .collect();
        let mut updated = parse_details(&doc, &base)?;
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters: parse_chapters(&doc, &base, &known, (self.now)())?,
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
        let (doc, base) = self.get_doc(Self::request_url(&chapter.url)?).await?;
        Ok(doc
            .select(&parse_selector(".reader img[data-src]")?)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "data-src")),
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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
    fn browse_urls_match_the_site() {
        assert_eq!(
            browse_url(1, Some("popular")),
            "https://arabmanhwa.com/manga/?sort=popular"
        );
        assert_eq!(
            browse_url(2, Some("popular")),
            "https://arabmanhwa.com/manga/page/2/?sort=popular"
        );
        assert_eq!(browse_url(1, None), "https://arabmanhwa.com/manga/");
    }

    #[test]
    fn search_urls_match_the_site() {
        assert_eq!(search_url(1, "love"), "https://arabmanhwa.com/?s=love");
        assert_eq!(
            search_url(2, "love"),
            "https://arabmanhwa.com/page/2/?s=love"
        );
        assert_eq!(search_url(1, "a b"), "https://arabmanhwa.com/?s=a%20b");
    }

    #[test]
    fn requests_percent_encode_the_path() {
        assert_eq!(
            ArabManhwa::request_url("/manga/صيد/chapter-145/").as_deref(),
            Ok("https://arabmanhwa.com/manga/%D8%B5%D9%8A%D8%AF/chapter-145/")
        );
        assert_eq!(
            ArabManhwa::request_url("/manga/zzzz-missing/").as_deref(),
            Ok("https://arabmanhwa.com/manga/zzzz-missing/")
        );
    }

    #[test]
    fn only_http_urls_are_treated_as_deeplinks() {
        assert!(query_is_url("https://arabmanhwa.com/manga/love-quest/").is_some());
        assert!(query_is_url("love").is_none());
    }

    #[test]
    fn info_matches_the_extension() {
        let source = ArabManhwa::new("ar", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.info().id, SOURCE_ID);
        assert!(source.info().supports_latest);
    }
}
