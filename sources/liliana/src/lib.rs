pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, FixedOffset, Months, TimeDelta};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, TriState, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

use crate::sites::{Quirk, Site};

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

static NUMBER_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\d+").ok());

#[derive(Clone, Debug, Default)]
struct FilterData {
    genre_name: String,
    genres: Vec<(String, String)>,
    chapter_count_name: String,
    chapter_counts: Vec<(String, String)>,
    status_name: String,
    statuses: Vec<(String, String)>,
    gender_name: String,
    genders: Vec<(String, String)>,
    sort_name: String,
    sorts: Vec<(String, String)>,
}

#[derive(Deserialize)]
struct SearchResponseDto {
    list: Vec<SearchMangaDto>,
}

#[derive(Deserialize)]
struct SearchMangaDto {
    cover: String,
    name: String,
    url: String,
}

#[derive(Deserialize)]
struct PageListResponseDto {
    #[serde(default)]
    status: bool,
    #[serde(default)]
    msg: Option<String>,
    html: String,
}

pub struct Liliana {
    config: Site,
    info: SourceInfo,
    net: Net,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    mirror: Mutex<usize>,
    filter_data: Mutex<Option<FilterData>>,
}

impl Liliana {
    #[must_use]
    pub fn new(site: Site, net: Net, now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        let is_configurable = site.mirrors.len() > 1;
        let display_name = format!("{} ({})", site.name, site.lang.to_uppercase());
        let info = SourceInfo {
            id: site.id,
            name: site.name.clone(),
            lang: site.lang.clone(),
            supports_latest: true,
            is_configurable,
            display_name,
            base_url: Some(site.base_url.clone()),
            home_url: Some(site.base_url.clone()),
        };
        Self {
            config: site,
            info,
            net,
            now,
            mirror: Mutex::new(0),
            filter_data: Mutex::new(None),
        }
    }

    fn current_base_url(&self) -> String {
        if self.config.mirrors.len() > 1
            && let Ok(guard) = self.mirror.lock()
            && let Some(url) = self.config.mirrors.get(*guard)
        {
            return url.trim_end_matches('/').to_owned();
        }
        self.config.base_url.trim_end_matches('/').to_owned()
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let req = Request::get(url).header("Referer", format!("{}/", self.current_base_url()));
        let resp = self.net.send(req).await?.success()?;
        let base = Url::parse(&resp.url)
            .map_err(|e| SourceError::Other(format!("invalid url {}: {e}", resp.url)))?;
        Ok((Html::parse_document(&resp.text()), base))
    }

    fn is_nettruyen(&self) -> bool {
        self.config.has_quirk(Quirk::NetTruyenLayout)
    }

    fn parse_manga_list(&self, doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
        if self.is_nettruyen() {
            let item_sel = sel("div.items div.item")?;
            let link_sel = sel("figcaption h3 a")?;
            let img_sel = sel("div.image img")?;
            let next_sel = sel("ul.pagination li.active + li a")?;
            let mut mangas = Vec::new();
            for el in doc.select(&item_sel) {
                let Some(link) = el.select(&link_sel).next() else {
                    continue;
                };
                let url = strip_domain(&abs_url(base, link, "href"));
                let title = Some(jsoup_text(link));
                let thumbnail_url = el
                    .select(&img_sel)
                    .next()
                    .map(|img| abs_url(base, img, "data-original"))
                    .filter(|s| !s.is_empty());
                mangas.push(SManga {
                    url,
                    title,
                    thumbnail_url,
                    ..SManga::default()
                });
            }
            let has_next_page = doc.select(&next_sel).next().is_some();
            return Ok(MangasPage {
                mangas,
                has_next_page,
            });
        }

        let item_sel = sel("div#main div.grid > div")?;
        let link_sel = sel(".text-center a")?;
        let img_sel = sel("img")?;
        let next_sel = sel(".blog-pager > span.pagecurrent + span")?;
        let mut mangas = Vec::new();
        for el in doc.select(&item_sel) {
            let Some(link) = el.select(&link_sel).next() else {
                continue;
            };
            let url = strip_domain(&abs_url(base, link, "href"));
            let title = Some(jsoup_text(link));
            let thumbnail_url = el.select(&img_sel).next().map(|img| img_attr(img, base));
            mangas.push(SManga {
                url,
                title,
                thumbnail_url,
                ..SManga::default()
            });
        }
        let has_next_page = doc.select(&next_sel).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn parse_details(&self, doc: &Html, base: &Url) -> Result<SManga, SourceError> {
        if self.is_nettruyen() {
            let title = doc
                .select(&sel("article#item-detail h1.title-detail")?)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing h1.title-detail".to_owned()))?;
            let thumbnail_url = doc
                .select(&sel("div.col-image img")?)
                .next()
                .map(|img| abs_url(base, img, "src"))
                .filter(|s| !s.is_empty());
            let author = doc
                .select(&sel("li.author p.col-xs-8")?)
                .next()
                .map(jsoup_text)
                .filter(|s| !s.is_empty() && s != "未詳");
            let genres: Vec<String> = doc
                .select(&sel("li.kind p.col-xs-8 a")?)
                .map(jsoup_text)
                .collect();
            let genre = if genres.is_empty() {
                None
            } else {
                Some(genres.join(", "))
            };
            let status_text = doc
                .select(&sel("li.status p.col-xs-8")?)
                .next()
                .map(jsoup_text);
            let description = doc
                .select(&sel("div.detail-content > p")?)
                .next()
                .map(jsoup_text)
                .filter(|s| !s.is_empty());
            return Ok(SManga {
                url: String::new(),
                title: Some(title),
                author,
                artist: None,
                description,
                genre,
                status: parse_status(status_text.as_deref()),
                thumbnail_url,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: true,
                memo: serde_json::Map::new(),
                ..Default::default()
            });
        }

        let title = doc
            .select(&sel(".a2 header h1")?)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing .a2 header h1".to_owned()))?;
        let description = doc.select(&sel("div#syn-target")?).next().map(jsoup_text);
        let thumbnail_url = doc
            .select(&sel(".a1 > figure img")?)
            .next()
            .map(|img| img_attr(img, base));
        let genres: Vec<String> = doc
            .select(&sel(".a2 div > a[rel='tag'].label")?)
            .map(jsoup_text)
            .collect();
        let genre = Some(genres.join(", "));
        let author = doc
            .select(&sel("div.y6x11p i.fas.fa-user + span.dt")?)
            .next()
            .map(jsoup_text)
            .filter(|s| !s.eq_ignore_ascii_case("updating"));
        let status_text = doc
            .select(&sel("div.y6x11p i.fas.fa-rss + span.dt")?)
            .next()
            .map(jsoup_text);

        Ok(SManga {
            url: String::new(),
            title: Some(title),
            author,
            artist: None,
            description,
            genre,
            status: parse_status(status_text.as_deref()),
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: serde_json::Map::new(),
            ..Default::default()
        })
    }

    fn parse_chapters(&self, doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
        if self.is_nettruyen() {
            let row_sel = sel("#nt_listchapter li.row")?;
            let link_sel = sel("div.chapter a")?;
            let date_sel = sel("div.col-xs-4")?;
            let now_ms = (self.now)();
            let mut chapters = Vec::new();
            for row in doc.select(&row_sel) {
                let Some(link) = row.select(&link_sel).next() else {
                    continue;
                };
                let date_text = row.select(&date_sel).next().map(jsoup_text);
                chapters.push(SChapter {
                    url: strip_domain(&abs_url(base, link, "href")),
                    name: jsoup_text(link),
                    date_upload: parse_ja_relative_date(date_text.as_deref(), now_ms),
                    chapter_number: -1.0,
                    scanlator: None,
                    memo: serde_json::Map::new(),
                    ..Default::default()
                });
            }
            return Ok(chapters);
        }

        let item_sel = sel("ul > li.chapter")?;
        let link_sel = sel("a")?;
        let time_sel = sel("time[datetime]")?;
        let mut chapters = Vec::new();
        for el in doc.select(&item_sel) {
            let Some(link) = el.select(&link_sel).next() else {
                continue;
            };
            let date_upload = el
                .select(&time_sel)
                .next()
                .and_then(|t| t.attr("datetime"))
                .and_then(|s| s.trim().parse::<i64>().ok())
                .map_or(0, |secs| secs * 1000);
            chapters.push(SChapter {
                url: strip_domain(&abs_url(base, link, "href")),
                name: jsoup_text(link),
                date_upload,
                chapter_number: -1.0,
                scanlator: None,
                memo: serde_json::Map::new(),
                ..Default::default()
            });
        }
        Ok(chapters)
    }

    fn parse_page_list(&self, html: &str, chapter_url: &Url) -> Result<Vec<Page>, SourceError> {
        let doc = Html::parse_fragment(html);
        if self.is_nettruyen() {
            let img_sel = sel("div.page-chapter img")?;
            let pages = doc
                .select(&img_sel)
                .enumerate()
                .map(|(i, img)| {
                    let orig = abs_url(chapter_url, img, "data-original");
                    let url = if orig.is_empty() {
                        abs_url(chapter_url, img, "src")
                    } else {
                        orig
                    };
                    Page {
                        index: i32::try_from(i).unwrap_or(i32::MAX),
                        url: String::new(),
                        image_url: Some(url),
                        music_key: None,
                    }
                })
                .collect();
            return Ok(pages);
        }

        let indexed_sel = sel("div.separator[data-index]")?;
        let a_sel = sel("a")?;
        if doc.select(&indexed_sel).next().is_none() {
            let sep_sel = sel("div.separator")?;
            let pages = doc
                .select(&sep_sel)
                .filter_map(|div| {
                    div.select(&a_sel)
                        .next()
                        .map(|a| abs_url(chapter_url, a, "href"))
                })
                .filter(|u| is_page_image_url(u))
                .enumerate()
                .map(|(i, image_url)| Page {
                    index: i32::try_from(i).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                })
                .collect();
            Ok(pages)
        } else {
            let mut pages = Vec::new();
            for div in doc.select(&indexed_sel) {
                let Some(a) = div.select(&a_sel).next() else {
                    continue;
                };
                let image_url = abs_url(chapter_url, a, "href");
                if !is_page_image_url(&image_url) {
                    continue;
                }
                let index = div
                    .attr("data-index")
                    .and_then(|s| s.trim().parse::<i32>().ok())
                    .ok_or_else(|| SourceError::Other("invalid data-index".to_owned()))?;
                pages.push(Page {
                    index,
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                });
            }
            pages.sort_by_key(|p| p.index);
            Ok(pages)
        }
    }

    async fn post_search(&self, query: &str) -> Result<MangasPage, SourceError> {
        let base_url = self.current_base_url();
        let host = Url::parse(&base_url)
            .ok()
            .and_then(|u| u.host_str().map(ToOwned::to_owned))
            .unwrap_or_default();
        let form = form_urlencoded::Serializer::new(String::new())
            .append_pair("search", query)
            .finish();
        let req = Request::post(format!("{base_url}/ajax/search"), form.into_bytes())
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Accept", "application/json, text/javascript, */*; q=0.01")
            .header("Host", host)
            .header("X-Requested-With", "XMLHttpRequest")
            .header("Referer", format!("{base_url}/"));
        let resp = self.net.send(req).await?.success()?;
        let dto: SearchResponseDto = serde_json::from_str(&resp.text())
            .map_err(|e| SourceError::Other(format!("invalid search json: {e}")))?;
        let mangas = dto
            .list
            .into_iter()
            .map(|m| SManga {
                url: strip_domain(&m.url),
                title: Some(m.name),
                thumbnail_url: Some(format!("{base_url}{}", m.cover)),
                ..SManga::default()
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base_url = self.current_base_url();
        let Ok(base) = Url::parse(&base_url) else {
            return Ok(None);
        };
        let host_ok = url.host_str() == base.host_str()
            || self.config.mirrors.iter().any(|m| {
                Url::parse(m)
                    .ok()
                    .and_then(|u| u.host_str().map(ToOwned::to_owned))
                    .as_deref()
                    == url.host_str()
            });
        if !host_ok {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.first().copied() != Some("manga") {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).copied().filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let manga_url = format!("/manga/{slug}");
        let (doc, doc_base) = self.get_doc(format!("{base_url}{manga_url}")).await?;
        if self.is_nettruyen() && doc.select(&sel("article#item-detail")?).next().is_none() {
            return Ok(None);
        }
        let mut manga = self.parse_details(&doc, &doc_base)?;
        manga.url = manga_url;
        Ok(Some(manga))
    }

    async fn ensure_filter_data(&self) -> Result<FilterData, SourceError> {
        if let Ok(guard) = self.filter_data.lock()
            && let Some(data) = guard.as_ref()
        {
            return Ok(data.clone());
        }
        let (doc, _) = self
            .get_doc(format!("{}/filter", self.current_base_url()))
            .await?;
        let data = if self.is_nettruyen() {
            parse_nettruyen_filters(&doc)?
        } else {
            parse_default_filters(&doc)?
        };
        if let Ok(mut guard) = self.filter_data.lock() {
            *guard = Some(data.clone());
        }
        Ok(data)
    }

    fn current_preferences(&self) -> Vec<Preference> {
        if self.config.mirrors.len() <= 1 {
            return Vec::new();
        }
        let mirror_idx = self.mirror.lock().map_or(0, |g| *g);
        let entry_values = (0..self.config.mirrors.len())
            .map(|i| i.to_string())
            .collect();
        vec![Preference::ListPreference {
            key: Some("preferred_mirror".to_owned()),
            title: Some("Preferred Mirror".to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(mirror_idx.to_string()),
            default: Some("0".to_owned()),
            entries: self.config.mirrors.clone(),
            entry_values,
        }]
    }
}

#[async_trait]
impl Source for Liliana {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let base_url = self.current_base_url();
        let url = if self.is_nettruyen() {
            format!("{base_url}/all-manga/{page}/?sort=views")
        } else {
            format!("{base_url}/ranking/week/{page}")
        };
        let (doc, base) = self.get_doc(url).await?;
        self.parse_manga_list(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let base_url = self.current_base_url();
        let url = if self.is_nettruyen() {
            format!("{base_url}/all-manga/{page}/?sort=latest-updated")
        } else {
            format!("{base_url}/all-manga/{page}/?sort=last_update&status=0")
        };
        let (doc, base) = self.get_doc(url).await?;
        self.parse_manga_list(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(parsed) = Url::parse(query.trim())
            && matches!(parsed.scheme(), "http" | "https")
        {
            return match self.get_manga_by_url(&parsed).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }

        if !query.trim().is_empty() && self.config.uses_post_search {
            return self.post_search(query).await;
        }

        let base_url = self.current_base_url();
        let mut url = Url::parse(&base_url)
            .map_err(|e| SourceError::Other(format!("invalid base url {base_url}: {e}")))?;

        if query.trim().is_empty() {
            url.set_path(&format!("/filter/{page}/"));
            if !filters.is_empty()
                && let Ok(data) = self.ensure_filter_data().await
            {
                apply_filters(&mut url, &data, filters);
            }
        } else {
            url.set_path(&format!("/search/{page}/"));
            url.query_pairs_mut().append_pair("keyword", query);
        }

        let (doc, base) = self.get_doc(url.into()).await?;
        self.parse_manga_list(&doc, &base)
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let cached = self.filter_data.lock().ok().and_then(|g| g.clone());
        let Some(data) = cached else {
            let _preload = self.ensure_filter_data().await;
            return Ok(vec![Filter::Header {
                name: "Tap 'Reset' to load filters".to_owned(),
            }]);
        };
        let mut out = vec![
            Filter::Header {
                name: "NOTE: Ignored if using text search!".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
        ];
        if !data.genres.is_empty() {
            out.push(Filter::Group {
                name: data.genre_name,
                filters: data
                    .genres
                    .into_iter()
                    .map(|(name, _)| Filter::TriState {
                        name,
                        default: TriState::Ignore,
                    })
                    .collect(),
            });
        }
        if !data.chapter_counts.is_empty() {
            out.push(Filter::Select {
                name: data.chapter_count_name,
                values: data.chapter_counts.into_iter().map(|(n, _)| n).collect(),
                default: 0,
            });
        }
        if !data.statuses.is_empty() {
            out.push(Filter::Select {
                name: data.status_name,
                values: data.statuses.into_iter().map(|(n, _)| n).collect(),
                default: 0,
            });
        }
        if !data.genders.is_empty() {
            out.push(Filter::Select {
                name: data.gender_name,
                values: data.genders.into_iter().map(|(n, _)| n).collect(),
                default: 0,
            });
        }
        if !data.sorts.is_empty() {
            out.push(Filter::Select {
                name: data.sort_name,
                values: data.sorts.into_iter().map(|(n, _)| n).collect(),
                default: 0,
            });
        }
        Ok(out)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_url = format!("{}{}", self.current_base_url(), manga.url);
        let (doc, base) = self.get_doc(manga_url).await?;
        let mut details = self.parse_details(&doc, &base)?;
        details.url = manga.url;
        let chapters = self.parse_chapters(&doc, &base)?;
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
        let base_url = self.current_base_url();
        let manga_url = manga.map(|m| format!("{base_url}{}", m.url));
        let chapter_urls = chapters
            .iter()
            .map(|c| Some(format!("{base_url}{}", c.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let base_url = self.current_base_url();
        let chapter_url_str = format!("{base_url}{}", chapter.url);
        let (chapter_id, chapter_url) = {
            let (doc, url) = self.get_doc(chapter_url_str.clone()).await?;
            let script_sel = sel("script")?;
            let script = doc
                .select(&script_sel)
                .map(|el| el.text().collect::<String>())
                .find(|s| s.contains("const CHAPTER_ID"))
                .ok_or_else(|| SourceError::Other("Failed to get chapter id".to_owned()))?;
            let id = script
                .split_once("const CHAPTER_ID = ")
                .map(|(_, rest)| rest.split(';').next().unwrap_or(rest).trim().to_owned())
                .ok_or_else(|| SourceError::Other("Failed to get chapter id".to_owned()))?;
            (id, url)
        };

        let host = Url::parse(&base_url)
            .ok()
            .and_then(|u| u.host_str().map(ToOwned::to_owned))
            .unwrap_or_default();
        let req = Request::get(format!("{base_url}/ajax/image/list/chap/{chapter_id}"))
            .header("Accept", "application/json, text/javascript, */*; q=0.01")
            .header("Host", host)
            .header("Referer", chapter_url_str)
            .header("X-Requested-With", "XMLHttpRequest");

        let resp = self.net.send(req).await?.success()?;
        let data: PageListResponseDto = serde_json::from_str(&resp.text())
            .map_err(|e| SourceError::Other(format!("invalid page list json: {e}")))?;
        if !data.status {
            return Err(SourceError::Other(
                data.msg.unwrap_or_else(|| "Unknown error".to_owned()),
            ));
        }
        self.parse_page_list(&data.html, &chapter_url)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing page image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(u) if !u.is_empty() => u.clone(),
            _ => self.image_url(page).await?,
        };
        let host = Url::parse(&url)
            .ok()
            .and_then(|u| u.host_str().map(ToOwned::to_owned))
            .unwrap_or_default();
        let req = Request::get(url)
            .header("Accept", "image/avif,image/webp,*/*")
            .header("Host", host);
        let fetched = self.net.send(req).await?.success()?.into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.current_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && self.config.mirrors.len() > 1
            && let PrefValue::Text(v) = value
            && let Ok(mut guard) = self.mirror.lock()
        {
            let idx = v
                .parse::<usize>()
                .unwrap_or(0)
                .min(self.config.mirrors.len() - 1);
            *guard = idx;
        }
        Ok(self.current_preferences())
    }
}

fn sel(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|e| SourceError::Other(format!("invalid selector {css}: {e:?}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(v) if !v.is_empty() => {
            if v.starts_with("http://") || v.starts_with("https://") {
                v.to_owned()
            } else {
                base.join(v).map_or_default(Into::into)
            }
        }
        _ => String::new(),
    }
}

fn img_attr(el: ElementRef<'_>, base: &Url) -> String {
    if el.attr("data-lazy-src").is_some() {
        abs_url(base, el, "data-lazy-src")
    } else if el.attr("data-src").is_some() {
        abs_url(base, el, "data-src")
    } else {
        abs_url(base, el, "src")
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(q) = parsed.query() {
                out.push('?');
                out.push_str(q);
            }
            if let Some(f) = parsed.fragment() {
                out.push('#');
                out.push_str(f);
            }
            out
        },
    )
}

fn parse_status(text: Option<&str>) -> i32 {
    match text.map(str::to_lowercase).as_deref() {
        Some("ongoing" | "đang tiến hành" | "進行中") => STATUS_ONGOING,
        Some("completed" | "hoàn thành" | "完了") => STATUS_COMPLETED,
        Some("on-hold" | "tạm ngưng" | "保留") => STATUS_ON_HIATUS,
        Some("canceled" | "đã huỷ" | "キャンセル") => STATUS_CANCELLED,
        _ => STATUS_UNKNOWN,
    }
}

fn is_page_image_url(url: &str) -> bool {
    let lower = url.to_lowercase();
    let without_query = lower.split_once('?').map_or(lower.as_str(), |(p, _)| p);
    let path = without_query
        .split_once('#')
        .map_or(without_query, |(p, _)| p);
    !std::path::Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
        && !lower.contains("loading_comments")
}

fn parse_ja_relative_date(text: Option<&str>, now_ms: i64) -> i64 {
    let Some(raw) = text else {
        return 0;
    };
    let Some(amount) = NUMBER_RE
        .as_ref()
        .and_then(|re| re.find(raw))
        .and_then(|m| m.as_str().parse::<u32>().ok())
    else {
        return 0;
    };
    let Some(tz) = FixedOffset::east_opt(9 * 3600) else {
        return 0;
    };
    let Some(utc) = DateTime::from_timestamp_millis(now_ms) else {
        return 0;
    };
    let now = utc.with_timezone(&tz);
    let amount_i64 = i64::from(amount);
    let dt = if raw.contains('秒') {
        Some(now - TimeDelta::seconds(amount_i64))
    } else if raw.contains('分') {
        Some(now - TimeDelta::minutes(amount_i64))
    } else if raw.contains("時間") {
        Some(now - TimeDelta::hours(amount_i64))
    } else if raw.contains("週間") {
        Some(now - TimeDelta::weeks(amount_i64))
    } else if raw.contains('日') {
        Some(now - TimeDelta::days(amount_i64))
    } else if raw.contains('月') {
        now.checked_sub_months(Months::new(amount))
    } else if raw.contains('年') {
        now.checked_sub_months(Months::new(amount.saturating_mul(12)))
    } else {
        None
    };
    dt.map_or(0, |d| d.timestamp_millis())
}

fn parse_default_filters(doc: &Html) -> Result<FilterData, SourceError> {
    let genre_name = doc
        .select(&sel("div.advanced-genres > h3")?)
        .next()
        .map_or_default(jsoup_text);
    let span_sel = sel("span")?;
    let genres = doc
        .select(&sel("div.advanced-genres > div > .advance-item")?)
        .filter_map(|el| {
            let id = el.select(&span_sel).next()?.attr("data-genre")?.to_owned();
            Some((jsoup_text(el), id))
        })
        .collect();
    Ok(FilterData {
        genre_name,
        genres,
        chapter_count_name: select_label(doc, ".select-div > label.select-count")?,
        chapter_counts: select_options(doc, "#select-count > option")?,
        status_name: select_label(doc, ".select-div > label.select-status")?,
        statuses: select_options(doc, "#select-status > option")?,
        gender_name: select_label(doc, ".select-div > label.select-gender")?,
        genders: select_options(doc, "#select-gender > option")?,
        sort_name: select_label(doc, ".select-div > label.select-sort")?,
        sorts: select_options(doc, "#select-sort > option")?,
    })
}

fn parse_nettruyen_filters(doc: &Html) -> Result<FilterData, SourceError> {
    let genre_name = doc
        .select(&sel("div.form-group > label")?)
        .next()
        .map_or_default(jsoup_text);
    let span_sel = sel("span[data-id]")?;
    let genres = doc
        .select(&sel("div.genre-item")?)
        .filter_map(|el| {
            let id = el.select(&span_sel).next()?.attr("data-id")?.to_owned();
            Some((jsoup_text(el), id))
        })
        .collect();
    Ok(FilterData {
        genre_name,
        genres,
        chapter_count_name: select_label(doc, "label[for=select-minchapter]")?,
        chapter_counts: select_options(doc, "#select-minchapter > option")?,
        status_name: select_label(doc, "label[for=select-status]")?,
        statuses: select_options(doc, "#select-status > option")?,
        gender_name: select_label(doc, "label[for=select-gender]")?,
        genders: select_options(doc, "#select-gender > option")?,
        sort_name: select_label(doc, "label[for=select-sort]")?,
        sorts: select_options(doc, "#select-sort > option")?,
    })
}

fn select_label(doc: &Html, css: &str) -> Result<String, SourceError> {
    Ok(doc.select(&sel(css)?).next().map_or_default(jsoup_text))
}

fn select_options(doc: &Html, css: &str) -> Result<Vec<(String, String)>, SourceError> {
    Ok(doc
        .select(&sel(css)?)
        .map(|el| {
            (
                jsoup_text(el),
                el.attr("value").unwrap_or_default().to_owned(),
            )
        })
        .collect())
}

fn apply_filters(url: &mut Url, data: &FilterData, changes: &[FilterChange]) {
    let mut pos = 2i32;
    let mut qp = url.query_pairs_mut();

    if !data.genres.is_empty() {
        let mut inc = Vec::new();
        let mut exc = Vec::new();
        for ch in changes {
            if ch.position == pos
                && let Some(sub) = ch.group_change.as_deref()
                && let Ok(idx) = usize::try_from(sub.position)
                && let Some((_, id)) = data.genres.get(idx)
            {
                match sub.tri_state {
                    Some(TriState::Include) => inc.push(id.as_str()),
                    Some(TriState::Exclude) => exc.push(id.as_str()),
                    _ => {}
                }
            }
        }
        qp.append_pair("genres", &inc.join(","));
        qp.append_pair("notGenres", &exc.join(","));
        pos += 1;
    }

    for (options, param) in [
        (&data.chapter_counts, "chapter_count"),
        (&data.statuses, "status"),
        (&data.genders, "sex"),
        (&data.sorts, "sort"),
    ] {
        if options.is_empty() {
            continue;
        }
        let idx = changes
            .iter()
            .find(|c| c.position == pos)
            .and_then(|c| c.select_state)
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(0);
        if let Some((_, val)) = options.get(idx) {
            qp.append_pair(param, val);
        }
        pos += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_svg_and_loading_comments_pages() {
        assert!(is_page_image_url("https://cdn.example/01.jpg"));
        assert!(!is_page_image_url(
            "https://cdn.example/placeholder.svg?v=1"
        ));
        assert!(!is_page_image_url(
            "https://cdn.example/loading_comments.gif"
        ));
    }

    #[test]
    fn parses_japanese_relative_dates() {
        let now = 1_750_000_000_000;
        assert_eq!(parse_ja_relative_date(Some("5分前"), now), now - 5 * 60_000);
        assert_eq!(
            parse_ja_relative_date(Some("2時間前"), now),
            now - 2 * 3_600_000
        );
        assert_eq!(
            parse_ja_relative_date(Some("3日前"), now),
            now - 3 * 86_400_000
        );
        assert_eq!(parse_ja_relative_date(Some("不明"), now), 0);
    }

    #[test]
    fn parses_statuses_across_languages() {
        assert_eq!(parse_status(Some("Ongoing")), STATUS_ONGOING);
        assert_eq!(parse_status(Some("Đang tiến hành")), STATUS_ONGOING);
        assert_eq!(parse_status(Some("完了")), STATUS_COMPLETED);
        assert_eq!(parse_status(Some("保留")), STATUS_ON_HIATUS);
        assert_eq!(parse_status(Some("Đã huỷ")), STATUS_CANCELLED);
        assert_eq!(parse_status(None), STATUS_UNKNOWN);
    }
}
