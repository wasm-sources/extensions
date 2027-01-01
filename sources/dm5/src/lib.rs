mod html;
mod markdown;
mod parse;
mod unpacker;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{doc_base_url, encode_query_component, strip_domain, substring_before};
use crate::parse::{
    has_details, parse_back_url, parse_chapters, parse_details, parse_image_url, parse_pages,
    parse_popular_list, parse_search_list,
};
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const PREF_MIRROR: &str = "preferred_mirror";
const PREF_CHAPTER_COMMENTS: &str = "chapterComments";
const PREF_SORT_CHAPTER: &str = "sortChapter";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Default)]
struct Prefs {
    mirror: usize,
    chapter_comments: bool,
    sort_chapter: bool,
}

pub struct Dm5 {
    config: Site,
    info: SourceInfo,
    net: Net,
    prefs: Mutex<Prefs>,
}

impl Dm5 {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: true,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self {
            config,
            info,
            net,
            prefs: Mutex::new(Prefs::default()),
        }
    }

    fn has_mirrors(&self) -> bool {
        self.config.mirrors.len() > 1
    }

    fn current_base_url(&self) -> String {
        if self.has_mirrors()
            && let Ok(guard) = self.prefs.lock()
            && let Some(mirror) = self.config.mirrors.get(guard.mirror)
        {
            return mirror.clone();
        }
        self.config.base_url.clone()
    }

    fn base(&self) -> Result<Url, SourceError> {
        let raw = self.current_base_url();
        Url::parse(&raw).map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.current_base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.current_base_url(), chapter.url)
    }

    fn build_request(url: String, referer: Option<&str>) -> Request {
        let mut request = Request::get(url);
        request
            .headers
            .push(("Accept-Language".to_owned(), "zh-TW".to_owned()));
        request
            .headers
            .push(("Cookie".to_owned(), "isAdult=1".to_owned()));
        request
            .headers
            .push(("User-Agent".to_owned(), USER_AGENT.to_owned()));
        if let Some(referer) = referer {
            request
                .headers
                .push(("Referer".to_owned(), referer.to_owned()));
        }
        request
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url, String), SourceError> {
        let response = self
            .net
            .send(Self::build_request(url, None))
            .await?
            .success()?;
        let final_url = response.url.clone();
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &final_url)?;
        Ok((doc, base, final_url))
    }

    fn search_url(&self, query: &str, page: i32) -> Result<Url, SourceError> {
        let mut url = self.base()?;
        url.set_path("/search");
        url.set_query(Some(&format!(
            "title={}&language=1&page={page}",
            encode_query_component(query)
        )));
        Ok(url)
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if site_name(url) != site_name(&base) {
            return Ok(None);
        }
        let mut target = base;
        target.set_path(url.path());
        let next_url = {
            let (doc, doc_base, location) = self.get_doc(target.to_string()).await?;
            if has_details(&doc)? {
                let mut manga = SManga {
                    url: strip_domain(&location),
                    initialized: true,
                    ..SManga::default()
                };
                parse_details(&doc, &doc_base, &mut manga)?;
                return Ok(Some(manga));
            }
            parse_back_url(&doc, &doc_base)?
        };
        let Some(manga_url) = next_url else {
            return Ok(None);
        };
        let (doc, doc_base, location) = self.get_doc(manga_url).await?;
        let mut manga = SManga {
            url: strip_domain(&location),
            initialized: true,
            ..SManga::default()
        };
        parse_details(&doc, &doc_base, &mut manga)?;
        Ok(Some(manga))
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let (mirror, chapter_comments, sort_chapter) =
            self.prefs.lock().map_or((0, false, false), |g| {
                (g.mirror, g.chapter_comments, g.sort_chapter)
            });
        let mut list = Vec::new();
        if self.has_mirrors() {
            list.push(Preference::ListPreference {
                key: Some(PREF_MIRROR.to_owned()),
                title: Some("镜像站点".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(mirror.to_string()),
                default: Some("0".to_owned()),
                entries: self
                    .config
                    .mirrors
                    .iter()
                    .map(|value| {
                        Url::parse(value)
                            .ok()
                            .and_then(|url| url.host_str().map(str::to_owned))
                            .unwrap_or_else(|| value.clone())
                    })
                    .collect(),
                entry_values: (0..self.config.mirrors.len())
                    .map(|index| index.to_string())
                    .collect(),
            });
        }
        list.push(Preference::SwitchPreference {
            key: Some(PREF_CHAPTER_COMMENTS.to_owned()),
            title: Some("章末吐槽页".to_owned()),
            summary: Some("修改后，已加载的章节需要清除章节缓存才能生效。".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(chapter_comments),
            default: false,
        });
        list.push(Preference::SwitchPreference {
            key: Some(PREF_SORT_CHAPTER.to_owned()),
            title: Some("依照上傳時間排序章節".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(sort_chapter),
            default: false,
        });
        list.push(Preference::SwitchPreference {
            key: None,
            title: Some(format!("（{}专用）清除 Cookie", self.config.name)),
            summary: Some("切换网络环境后可尝试清除（app 自带的清除 Cookie 无效）".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(false),
            default: false,
        });
        list
    }
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn site_name(url: &Url) -> Option<&str> {
    url.host_str()?.rsplit('.').nth(1)
}

#[async_trait]
impl Source for Dm5 {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}/manhua-list-p{page}/", self.current_base_url());
        let (doc, base, _) = self.get_doc(url).await?;
        parse_popular_list(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}/manhua-list-s2-p{page}/", self.current_base_url());
        let (doc, base, _) = self.get_doc(url).await?;
        parse_popular_list(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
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
        let url = self.search_url(query, page)?;
        let (doc, base, _) = self.get_doc(url.to_string()).await?;
        parse_search_list(&doc, &base)
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base, _) = self.get_doc(self.manga_url(&manga)).await?;
        parse_details(&doc, &base, &mut manga)?;
        manga.initialized = true;
        let sort_chapter = self.prefs.lock().is_ok_and(|g| g.sort_chapter);
        let chapters = parse_chapters(&doc, &base, &self.config.name, sort_chapter)?;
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
        let manga_url = manga.map(|manga| self.manga_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base, chapter_url) = self.get_doc(self.chapter_url(chapter)).await?;
        let chapter_comments = self.prefs.lock().is_ok_and(|g| g.chapter_comments);
        parse_pages(
            &doc,
            &base,
            &chapter_url,
            &self.current_base_url(),
            chapter_comments,
        )
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        let referer = substring_before(&page.url, "chapterfun.ashx");
        let response = self
            .net
            .send(Self::build_request(page.url.clone(), Some(referer)))
            .await?
            .success()?;
        Ok(parse_image_url(&response.text()))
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
        let referer = substring_before(&page.url, "chapterfun.ashx");
        let fetched = self
            .net
            .send(Self::build_request(url, Some(referer)))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Self::build_request(url.to_owned(), None))
            .await?
            .success()?
            .into_fetched())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        let offset = usize::from(self.has_mirrors());
        if let Ok(mut guard) = self.prefs.lock() {
            if self.has_mirrors() && position == 0 {
                if let PrefValue::Text(raw) = value
                    && let Ok(parsed) = raw.parse::<usize>()
                {
                    guard.mirror = parsed.min(self.config.mirrors.len().saturating_sub(1));
                }
            } else if position == offset {
                if let PrefValue::Bool(enabled) = value {
                    guard.chapter_comments = enabled;
                }
            } else if position == offset + 1
                && let PrefValue::Bool(enabled) = value
            {
                guard.sort_chapter = enabled;
            }
        }
        Ok(self.build_preferences())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_name_extracts_second_level_domain() {
        assert_eq!(
            site_name(&Url::parse("https://www.dm5.com/m123/").unwrap()),
            Some("dm5")
        );
        assert_eq!(
            site_name(&Url::parse("https://m.dm5.cn/m123/").unwrap()),
            Some("dm5")
        );
        assert_eq!(
            site_name(&Url::parse("https://www.1kkk.com/ch1-2/").unwrap()),
            Some("1kkk")
        );
    }

    #[tokio::test]
    async fn mirror_preference_updates_active_base_url() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let source = Dm5::new(sites::site("dm5").unwrap(), net, clock);
        assert_eq!(source.current_base_url(), "https://www.dm5.com");
        source
            .set_preference(0, PrefValue::Text("1".to_owned()))
            .await?;
        assert_eq!(source.current_base_url(), "https://www.dm5.cn");
        Ok(())
    }

    #[test]
    fn build_request_sets_desktop_user_agent() {
        let request = Dm5::build_request("https://www.dm5.com/manhua-list-p1/".to_owned(), None);
        assert!(
            request
                .headers
                .iter()
                .any(|(name, value)| name == "User-Agent" && value == USER_AGENT)
        );
    }
}
