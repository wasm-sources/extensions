mod dto;
mod flight;
mod html;
mod pages;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

use crate::dto::{ChapterListResponse, RankingResponse};
use crate::html::{
    abs_url, doc_base_url, elements_text, joined_text, jsoup_text, last_path_segment, selector,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://comic.iowl.jp";
const SOURCE_ID: i64 = 8_029_218_690_220_992_872;
const HIDE_LOCKED_PREF_KEY: &str = "hide_locked";
const COOKIE: &str = "checked_age=1; sp_display=1; cf_checked_age_guest=1; cf_checked_age=1";

pub struct Comicfesta {
    info: SourceInfo,
    net: Net,
    hide_locked: AtomicBool,
}

fn get(url: String) -> Request {
    Request::get(url).header("Cookie", COOKIE)
}

fn get_rsc(url: String) -> Request {
    get(url)
        .header("rsc", "1")
        .header("X-Requested-With", "XMLHttpRequest")
}

fn titles_url(params: &[(&str, String)]) -> String {
    let query = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(params.iter().map(|(key, value)| (*key, value.as_str())))
        .finish();
    format!("{BASE_URL}/titles?{query}")
}

fn parse_title_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let boxes = selector("div.list-detail-box")?;
    let title_sel = selector("div.title-box")?;
    let image_sel = selector("img")?;
    let link_sel = selector(".list-left-box a")?;
    let mut mangas = Vec::new();
    for item in doc.select(&boxes) {
        let title = item
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
        let thumbnail_url = item
            .select(&image_sel)
            .next()
            .map(|image| abs_url(base, image, "src"));
        let link = item
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing link".to_owned()))?;
        mangas.push(SManga {
            url: last_path_segment(&abs_url(base, link, "href")),
            title: Some(jsoup_text(title)),
            thumbnail_url,
            ..SManga::default()
        });
    }
    let has_next_page = doc.select(&selector("a[rel=next]")?).next().is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = doc
        .select(&selector("h1[class*='titleName']")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let author = joined_text(doc.select(&selector("a[href*='/authors/']")?));
    let description = doc
        .select(&selector("div[class*='description']")?)
        .next()
        .map(jsoup_text);
    let genre = joined_text(doc.select(&selector("[class*='outlineTag'] a")?));
    let thumbnail_url = doc
        .select(&selector("img[class*='thumbnail']")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    let status_text =
        elements_text(doc.select(&selector("[class*='latest-package-num-display']")?));
    let status = if status_text.contains("完結") { 2 } else { 1 };
    Ok(SManga {
        title: Some(jsoup_text(title)),
        author: Some(author),
        description,
        genre: Some(genre),
        thumbnail_url,
        status,
        ..SManga::default()
    })
}

fn payloads(response: &Response) -> flight::Payloads {
    if response
        .header("content-type")
        .is_some_and(|value| value.contains("text/x-component"))
    {
        flight::from_stream(&response.text())
    } else {
        flight::from_document(&Html::parse_document(&response.text()))
    }
}

fn chapters(response: &Response, hide_locked: bool) -> Result<Vec<SChapter>, SourceError> {
    let Some(value) = payloads(response).find_with_keys(&["packages"]) else {
        return Ok(Vec::new());
    };
    let list: ChapterListResponse = serde_json::from_value(value)
        .map_err(|error| SourceError::Other(format!("chapter list: {error}")))?;
    Ok(list.into_chapters(hide_locked))
}

impl Comicfesta {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Comic Festa".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Comic Festa ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            hide_locked: AtomicBool::new(false),
        }
    }

    fn is_hiding_locked(&self) -> bool {
        self.hide_locked.load(Ordering::Relaxed)
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url, Response), SourceError> {
        let response = self.net.send(get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base, response))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/titles/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/volumes/{}", chapter.url)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF_KEY.to_owned()),
            title: Some("Hide Locked Chapters".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(self.is_hiding_locked()),
            default: false,
        }]
    }
}

#[async_trait]
impl Source for Comicfesta {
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
            && let PrefValue::Bool(value) = value
        {
            self.hide_locked.store(value, Ordering::Relaxed);
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/sales_rankings/monthly_general?page={page}");
        let response = self.net.send(get_rsc(url)).await?.success()?;
        let mangas = payloads(&response)
            .find_with_keys(&["titles"])
            .map(|value| {
                serde_json::from_value::<RankingResponse>(value)
                    .map(RankingResponse::into_mangas)
                    .map_err(|error| SourceError::Other(format!("ranking: {error}")))
            })
            .transpose()?
            .unwrap_or_default();
        Ok(MangasPage {
            mangas,
            has_next_page: page != 2,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = titles_url(&[
            ("page", page.to_string()),
            ("sort", "release".to_owned()),
            ("search_form[other_item][]", "new".to_owned()),
        ]);
        let (doc, base, _) = self.get_document(url).await?;
        parse_title_list(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = titles_url(&[
            ("page", page.to_string()),
            ("search_form[keyword]", query.to_owned()),
            ("search", query.to_owned()),
            ("commit", "search".to_owned()),
        ]);
        let (doc, base, _) = self.get_document(url).await?;
        parse_title_list(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base, response) = self.get_document(Self::manga_url(&manga)).await?;
        let mut chapters = chapters(&response, self.is_hiding_locked())?;
        chapters.reverse();
        let mut details = parse_details(&doc, &base)?;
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
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self.net.send(get(Self::chapter_url(chapter))).await?;
        let viewer = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid viewer url: {error}")))?;
        let landing = viewer
            .path_segments()
            .and_then(|mut segments| segments.next())
            .unwrap_or_default();
        if landing == "entry" || landing == "error" {
            return Err(SourceError::Other(
                "Log in via WebView and purchase this product to read.".to_owned(),
            ));
        }
        let viewer = {
            let doc = Html::parse_document(&response.text());
            pages::viewer_params(&doc, &viewer)?
        };
        pages::fetch_pages(&self.net, viewer).await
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
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
        let fetched = self.net.send(get(url)).await?.success()?.into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(get(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_url_encodes_the_form_keys() {
        assert_eq!(
            titles_url(&[
                ("page", "1".to_owned()),
                ("search_form[keyword]", "love".to_owned()),
                ("search", "love".to_owned()),
                ("commit", "search".to_owned()),
            ]),
            "https://comic.iowl.jp/titles?page=1&search_form%5Bkeyword%5D=love&search=love&commit=search"
        );
    }

    #[test]
    fn latest_url_keeps_the_parameter_order() {
        assert_eq!(
            titles_url(&[
                ("page", "2".to_owned()),
                ("sort", "release".to_owned()),
                ("search_form[other_item][]", "new".to_owned()),
            ]),
            "https://comic.iowl.jp/titles?page=2&sort=release&search_form%5Bother_item%5D%5B%5D=new"
        );
    }

    #[test]
    fn manga_and_chapter_urls_prefix_the_base() {
        let manga = SManga {
            url: "256772".to_owned(),
            ..SManga::default()
        };
        let chapter = SChapter {
            url: "1274895/download".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            Comicfesta::manga_url(&manga),
            "https://comic.iowl.jp/titles/256772"
        );
        assert_eq!(
            Comicfesta::chapter_url(&chapter),
            "https://comic.iowl.jp/volumes/1274895/download"
        );
    }
}
