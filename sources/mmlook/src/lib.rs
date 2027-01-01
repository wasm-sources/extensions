mod decrypt;
mod html;
mod markdown;
mod parse;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

use crate::html::doc_base_url;
use crate::parse::{
    ResponseDto, format_manga_url, parse_details, parse_initial_chapters, parse_pages,
    parse_ranking, parse_search, remove_surrounding,
};
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const RANKINGS: &[(&str, &str)] = &[
    ("不查看", ""),
    ("精品榜", "1"),
    ("人气榜", "2"),
    ("推荐榜", "3"),
    ("黑马榜", "4"),
    ("最近更新", "5"),
    ("新漫画", "6"),
];

const CATEGORIES: &[(&str, &str)] = &[
    ("全部", ""),
    ("冒险", "1"),
    ("热血", "2"),
    ("都市", "3"),
    ("玄幻", "4"),
    ("悬疑", "5"),
    ("耽美", "6"),
    ("恋爱", "7"),
    ("生活", "8"),
    ("搞笑", "9"),
    ("穿越", "10"),
    ("修真", "11"),
    ("后宫", "12"),
    ("女主", "13"),
    ("古风", "14"),
    ("连载", "15"),
    ("完结", "16"),
];

pub struct MmLook {
    config: Site,
    desktop_url: String,
    info: SourceInfo,
    net: Net,
}

impl MmLook {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let desktop_url = config.base_url.replace("https://m.", "https://www.");
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: false,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self {
            config,
            desktop_url,
            info,
            net,
        }
    }

    fn certificate_workaround(url: &str) -> String {
        url.replace("https:", "http:")
    }

    fn manga_url(&self, manga: &SManga) -> String {
        let id = remove_surrounding(&manga.url, "/");
        Self::certificate_workaround(&format!("{}/{id}/", self.config.base_url))
    }

    fn chapter_full_url(&self, chapter: &SChapter) -> Result<String, SourceError> {
        if chapter.url.starts_with('/') {
            return Err(SourceError::Other("请刷新章节列表".to_owned()));
        }
        Ok(format!("{}/{}.html", self.desktop_url, chapter.url))
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn post_form(
        &self,
        url: String,
        body: Vec<u8>,
    ) -> Result<ext_common::Response, SourceError> {
        let req =
            Request::post(url, body).header("Content-Type", "application/x-www-form-urlencoded");
        self.net.send(req).await?.success()
    }

    async fn fetch_ranking(&self, id: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_doc(format!("{}/rank/{id}", self.desktop_url))
            .await?;
        parse_ranking(&doc, &base, self.config.use_legacy_manga_url)
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let Some(base_host) = base.host_str() else {
            return Ok(None);
        };
        let site_host = base_host.strip_prefix("m.").unwrap_or(base_host);
        let Some(url_host) = url.host_str() else {
            return Ok(None);
        };
        if url_host != site_host && !url_host.ends_with(&format!(".{site_host}")) {
            return Ok(None);
        }
        let Some(id) = url
            .path_segments()
            .and_then(|mut segments| segments.next())
            .filter(|seg| is_manga_id(seg))
        else {
            return Ok(None);
        };
        let (doc, doc_base) = self.get_doc(format!("{}/{id}/", self.desktop_url)).await?;
        let mut manga = parse_details(&doc, &doc_base)?;
        manga.url = format_manga_url(id, self.config.use_legacy_manga_url);
        manga.initialized = true;
        Ok(Some(manga))
    }

    async fn fetch_more_chapters(&self, manga_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let body = format!("id={manga_id}").into_bytes();
        let response = self
            .post_form(format!("{}/morechapter", self.desktop_url), body)
            .await?;
        let dto: ResponseDto = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid morechapter json: {error}")))?;
        Ok(dto
            .data
            .into_iter()
            .map(|ch| ch.into_chapter(manga_id))
            .collect())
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

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn is_manga_id(segment: &str) -> bool {
    segment.len() == 7 && segment.bytes().all(|b| b.is_ascii_alphabetic())
}

#[async_trait]
impl Source for MmLook {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_ranking("1").await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_ranking("5").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        if !query.trim().is_empty() {
            let truncated: String = query.chars().take(12).collect();
            let body = form_urlencoded::Serializer::new(String::new())
                .append_pair("k", &truncated)
                .finish()
                .into_bytes();
            let response = self
                .post_form(format!("{}/s", self.desktop_url), body)
                .await?;
            let doc = Html::parse_document(&response.text());
            let base = doc_base_url(&doc, &response.url)?;
            return parse_search(&doc, &base, self.config.use_legacy_manga_url);
        }
        let ranking_state = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .unwrap_or(0);
        if ranking_state > 0
            && let Some(&(_, id)) = RANKINGS.get(ranking_state)
        {
            return self.fetch_ranking(id).await;
        }
        let category_state = filters
            .iter()
            .find(|change| change.position == 3)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .unwrap_or(0);
        if category_state > 0
            && let Some(&(_, id)) = CATEGORIES.get(category_state)
        {
            let (doc, base) = self
                .get_doc(format!("{}/sort/{id}", self.desktop_url))
                .await?;
            return parse_ranking(&doc, &base, self.config.use_legacy_manga_url);
        }
        self.popular(page).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "排行榜".to_owned(),
                values: RANKINGS
                    .iter()
                    .map(|(name, _)| (*name).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "分类（搜索文本、查看排行榜时无效）".to_owned(),
            },
            Filter::Select {
                name: "分类".to_owned(),
                values: CATEGORIES
                    .iter()
                    .map(|(name, _)| (*name).to_owned())
                    .collect(),
                default: 0,
            },
        ])
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_id = remove_surrounding(&manga.url, "/");
        let (mut details, parsed_chapters) = {
            let (doc, base) = self
                .get_doc(format!("{}/{manga_id}/", self.desktop_url))
                .await?;
            let details = parse_details(&doc, &base)?;
            let parsed_chapters = if fetch_chapters {
                Some(parse_initial_chapters(&doc)?)
            } else {
                None
            };
            (details, parsed_chapters)
        };
        details.url.clone_from(&manga.url);
        details.initialized = true;
        let chapters = match parsed_chapters {
            Some((mut list, has_more)) => {
                if has_more {
                    list.extend(self.fetch_more_chapters(manga_id).await?);
                }
                list
            }
            None => chapters,
        };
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
        let manga_url = manga.map(|item| self.manga_url(item));
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            let full = self.chapter_full_url(chapter)?;
            chapter_urls.push(Some(Self::certificate_workaround(&full)));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = self.chapter_full_url(chapter)?;
        let (doc, _) = self.get_doc(url).await?;
        parse_pages(&doc)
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

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manga_id_matches_seven_ascii_letters() {
        assert!(is_manga_id("TRrBrxH"));
        assert!(is_manga_id("GZOQMZS"));
        assert!(!is_manga_id("TRrBrx"));
        assert!(!is_manga_id("TRrBrxH1"));
        assert!(!is_manga_id("TRrBrx1"));
    }

    #[test]
    fn urls_apply_certificate_workaround() {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let source = MmLook::new(sites::site("dumanwu").unwrap(), net, clock);
        let manga = SManga {
            url: "TRrBrxH".to_owned(),
            ..SManga::default()
        };
        assert_eq!(source.manga_url(&manga), "http://m.dumanwu1.com/TRrBrxH/");
        let chapter = SChapter {
            url: "TRrBrxH/Xcnnuuuf".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            source.chapter_full_url(&chapter).unwrap(),
            "https://www.dumanwu1.com/TRrBrxH/Xcnnuuuf.html"
        );
    }
}
