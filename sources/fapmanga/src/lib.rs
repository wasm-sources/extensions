#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::markdown::html_to_markdown;
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use url::Url;

type ProgressTx = tokio::sync::mpsc::Sender<i32>;
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://fapmanga.com";
const SOURCE_ID: i64 = 8_874_628_939_406_641_898;

fn sel(s: &str) -> Result<Selector, SourceError> {
    Selector::parse(s).map_err(|err| SourceError::Other(format!("selector {s}: {err}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> Option<String> {
    let raw = el.value().attr(attr)?.trim();
    if raw.is_empty() {
        return None;
    }
    base.join(raw).ok().map(String::from)
}

fn without_query(raw: &str) -> Option<String> {
    let mut u = Url::parse(raw).ok()?;
    u.set_query(None);
    Some(u.into())
}

fn card_to_manga(card: ElementRef<'_>, base: &Url) -> Result<Option<SManga>, SourceError> {
    let Some(link) = card.select(&sel("a.manga-card-link")?).next() else {
        return Ok(None);
    };
    let Some(href) = abs_url(base, link, "href") else {
        return Ok(None);
    };
    let Some(slug) = Url::parse(&href)
        .ok()
        .and_then(|u| {
            u.path_segments()
                .and_then(|mut s| s.next_back().map(str::to_owned))
        })
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    let title = link
        .value()
        .attr("title")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            sel(".title")
                .ok()
                .and_then(|s| link.select(&s).next())
                .map(jsoup_text)
                .filter(|t| !t.is_empty())
        });
    let Some(title) = title else {
        return Ok(None);
    };
    let thumbnail_url = card
        .select(&sel("img")?)
        .next()
        .and_then(|img| abs_url(base, img, "src"))
        .and_then(|u| without_query(&u));
    Ok(Some(SManga {
        url: slug,
        title: Some(title),
        thumbnail_url,
        ..SManga::default()
    }))
}

pub struct FapManga {
    info: SourceInfo,
    net: Net,
}

impl FapManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "FapManga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("FapManga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let resp = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&resp.url).map_err(|err| SourceError::Other(err.to_string()))?;
        Ok((Html::parse_document(&resp.text()), base))
    }

    async fn get_manga_list(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url.as_str()).await?;
        let mut mangas = Vec::new();
        for card in doc.select(&sel("article.manga-card")?) {
            if let Some(m) = card_to_manga(card, &base)? {
                mangas.push(m);
            }
        }
        let has_next_page = doc
            .select(&sel(".pagination a[rel=next], .pagination a[title=Sau]")?)
            .next()
            .is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn listing_url(page: i32, sort: Option<&str>) -> Result<Url, SourceError> {
        let mut u = Url::parse(&format!("{BASE_URL}/truyen-hentai"))
            .map_err(|err| SourceError::Other(err.to_string()))?;
        if sort.is_some() || page > 1 {
            let mut pairs = u.query_pairs_mut();
            if let Some(s) = sort {
                pairs.append_pair("sort", s);
            }
            if page > 1 {
                pairs.append_pair("page", &page.to_string());
            }
        }
        Ok(u)
    }
}

#[async_trait]
impl Source for FapManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::listing_url(page, Some("popular"))?;
        self.get_manga_list(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::listing_url(page, None)?;
        self.get_manga_list(&url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = if query.trim().is_empty() {
            Self::listing_url(page, None)?
        } else {
            let mut u = Url::parse(&format!("{BASE_URL}/"))
                .map_err(|err| SourceError::Other(err.to_string()))?;
            {
                let mut pairs = u.query_pairs_mut();
                pairs.append_pair("s", query);
                if page > 1 {
                    pairs.append_pair("page", &page.to_string());
                }
            }
            u
        };
        self.get_manga_list(&url).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        }])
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

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self
            .get_doc(&format!("{BASE_URL}/truyen-hentai/{}", manga.url))
            .await?;
        let title = doc
            .select(&sel(".manga-hero-info h1")?)
            .next()
            .map(jsoup_text)
            .filter(|t| !t.is_empty())
            .ok_or_else(|| SourceError::Other(format!("Title not found for {}", manga.url)))?;
        let thumbnail_url = doc
            .select(&sel(".manga-hero-cover img")?)
            .next()
            .and_then(|img| abs_url(&base, img, "src"))
            .and_then(|u| without_query(&u));
        let description = doc
            .select(&sel(".manga-hero-desc")?)
            .next()
            .map(|el| html_to_markdown(&el.inner_html(), base.as_str(), false))
            .filter(|d| !d.trim().is_empty());
        let genres: Vec<String> = doc
            .select(&sel(".manga-hero-tags a")?)
            .map(jsoup_text)
            .filter(|g| !g.is_empty())
            .collect();
        let details = SManga {
            url: manga.url,
            title: Some(title),
            thumbnail_url,
            description,
            genre: (!genres.is_empty()).then(|| genres.join(", ")),
            initialized: true,
            ..SManga::default()
        };
        let mut chapters = Vec::new();
        let ch_title_sel = sel(".chapter-list-title")?;
        for el in doc.select(&sel("#chapterList .chapter-list-item")?) {
            let Some(href) = abs_url(&base, el, "href") else {
                continue;
            };
            let Ok(parsed) = Url::parse(&href) else {
                continue;
            };
            let Some(raw_name) = el
                .select(&ch_title_sel)
                .next()
                .map(jsoup_text)
                .filter(|t| !t.is_empty())
            else {
                continue;
            };
            let name = if raw_name == "Đọc ngay" {
                "Oneshot".to_owned()
            } else {
                raw_name
            };
            chapters.push(SChapter {
                url: parsed.path().to_owned(),
                name,
                ..SChapter::default()
            });
        }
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
            manga.map(|m| format!("{BASE_URL}/truyen-hentai/{}", m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{BASE_URL}{}", c.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let mut pages = Vec::new();
        for img in doc.select(&sel("#reader img")?) {
            if let Some(src) = abs_url(&base, img, "src").and_then(|u| without_query(&u)) {
                pages.push(Page {
                    index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(src),
                    music_key: None,
                });
            }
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
        _progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}
