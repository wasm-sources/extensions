mod html;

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
use scraper::Html;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector, strip_domain};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.hentaiclub.net";
const SOURCE_ID: i64 = 8_618_065_660_246_087_865;
const SITE_NAME: &str = "绅士会所";
const PAGE_SIZE: usize = 24;

static VIEWS_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"浏览[：:]\s*(\d+)次").ok());

pub struct HentaiClub {
    info: SourceInfo,
    net: Net,
}

impl HentaiClub {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SITE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{SITE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        let final_url = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base, final_url))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn parse_manga_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base, _) = self.get_doc(url).await?;
        let item_sel = parse_selector("div.item")?;
        let link_sel = parse_selector("a.tile[href]")?;
        let title_sel = parse_selector(".item-link-text")?;
        let img_sel = parse_selector("img.item-img")?;
        let mut mangas = Vec::new();
        for item in doc.select(&item_sel) {
            let link = item
                .select(&link_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
            let title = item
                .select(&title_sel)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
            let thumbnail_url = item.select(&img_sel).next().map(|img| {
                let original = abs_url(&base, img, "data-original");
                if original.is_empty() {
                    abs_url(&base, img, "src")
                } else {
                    original
                }
            });
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, link, "href")),
                title: Some(title),
                artist: None,
                author: None,
                description: None,
                genre: None,
                status: 0,
                thumbnail_url,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: Map::new(),
                ..Default::default()
            });
        }
        let has_next_page = mangas.len() >= PAGE_SIZE;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn chapter(manga: &SManga) -> SChapter {
        SChapter {
            url: manga.url.clone(),
            name: "章节 1".to_owned(),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: 0,
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn parse_details(
        doc: &Html,
        base: &Url,
        final_url: &Url,
        manga: &SManga,
    ) -> Result<SManga, SourceError> {
        let content_sel = parse_selector(".content")?;
        let content = doc.select(&content_sel).next();
        let title_sel = parse_selector("head > title")?;
        let full_title = doc
            .select(&title_sel)
            .next()
            .map_or_else(String::new, jsoup_text);
        let title = full_title
            .split_once(" - 绅士会所")
            .map_or(full_title.as_str(), |(title, _)| title);
        let image_sel = parse_selector("img.post-item-img[data-original]")?;
        let thumbnail_url = content
            .and_then(|content| content.select(&image_sel).next())
            .map(|img| abs_url(base, img, "data-original"));
        let tag_sel = parse_selector(r#"a[href*="/tag/"]"#)?;
        let tags: Vec<String> = content.map_or_else(Vec::new, |content| {
            content.select(&tag_sel).map(jsoup_text).collect()
        });
        let author = tags.first().cloned();
        let genre = tags.join(", ");
        let views = content.map_or_else(String::new, jsoup_text);
        let count = VIEWS_RE
            .as_ref()
            .and_then(|re| re.captures(&views))
            .and_then(|captures| captures.get(1));
        let description = count.map(|count| format!("浏览量：{}次", count.as_str()));
        let status = if final_url.path().contains("/r18/") {
            2
        } else {
            1
        };
        Ok(SManga {
            url: manga.url.clone(),
            title: Some(title.to_owned()),
            artist: None,
            author,
            genres: tags,
            stats: ext_common::api::MangaStats {
                views: count.and_then(|v| v.as_str().parse().ok()),
                ..Default::default()
            },
            description,
            genre: if genre.is_empty() { None } else { Some(genre) },
            status,
            thumbnail_url,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        })
    }
}

#[async_trait]
impl Source for HentaiClub {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "分类".to_owned(),
                values: ["全部", "R-15", "R-18"]
                    .iter()
                    .map(|label| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Text {
                name: "标签 (输入标签名)".to_owned(),
                default: String::new(),
            },
        ])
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
        let url = if page == 1 {
            format!("{BASE_URL}/")
        } else {
            format!("{BASE_URL}/page/{page}/")
        };
        self.parse_manga_list(url).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            let search_url = format!("{BASE_URL}/search/{}", query.trim());
            let url = if page > 1 {
                format!("{search_url}/{page}/")
            } else {
                format!("{search_url}/")
            };
            return self.parse_manga_list(url).await;
        }
        let tag = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.text_state.as_deref())
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .map(str::to_owned);
        if let Some(tag) = tag {
            let base = format!("{BASE_URL}/tag/{tag}/");
            let url = if page > 1 {
                format!("{base}{page}/")
            } else {
                base
            };
            return self.parse_manga_list(url).await;
        }
        let sort = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .unwrap_or(0);
        if sort > 0 {
            let value = if sort == 1 { "r15" } else { "r18" };
            return self
                .parse_manga_list(format!("{BASE_URL}/sort/{value}.html"))
                .await;
        }
        self.popular(page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let chapter = Self::chapter(&manga);
        if !fetch_details {
            let mut manga = manga;
            manga.initialized = true;
            return Ok(MangaUpdate {
                manga,
                chapters: vec![chapter],
                related: None,
            });
        }
        let (doc, base, final_url) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
        let details = Self::parse_details(&doc, &base, &final_url, &manga)?;
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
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
        let (doc, base, _) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        let link_sel = parse_selector(".content a.gallery-item[href]")?;
        Ok(doc
            .select(&link_sel)
            .enumerate()
            .map(|(index, link)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, link, "href")),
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
    fn info_matches_the_extension() {
        let source = HentaiClub::new("zh", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.info().id, SOURCE_ID);
        assert_eq!(source.info().display_name, "绅士会所 (ZH)");
        assert!(!source.info().supports_latest);
    }

    #[test]
    fn titles_drop_the_site_suffix() {
        let title = "面饼仙儿 FGO 贞德 礼服 - 绅士会所";
        assert_eq!(
            title
                .split_once(" - 绅士会所")
                .map_or(title, |(head, _)| head),
            "面饼仙儿 FGO 贞德 礼服"
        );
        assert_eq!(
            "Plain"
                .split_once(" - 绅士会所")
                .map_or("Plain", |(head, _)| head),
            "Plain"
        );
    }

    #[test]
    fn views_become_the_description() {
        let re = VIEWS_RE.as_ref().unwrap();
        let captures = re.captures("浏览：123次").unwrap();
        assert_eq!(captures.get(1).unwrap().as_str(), "123");
        assert!(re.captures("no views here").is_none());
    }
}
