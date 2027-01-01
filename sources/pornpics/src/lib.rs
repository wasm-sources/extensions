mod dto;
mod filters;
mod i18n;
mod languages;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use dto::{Category, MangaDto};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use filters::{FilterData, Kind};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use tokio::sync::{Mutex, OnceCell};
use url::Url;

const BASE: &str = "https://www.pornpics.com";
const PAGE_SIZE: i32 = 20;
const MANGA_SELECTOR: &str = "#main li.thumbwook > a.rel-link";
const DEFAULT_CATEGORY: &str = "/default";
const CATEGORY_PREF: &str = "PornPics::CATEGORY";
const CATEGORY_OPTIONS: &[(&str, &str)] = &[
    ("default", DEFAULT_CATEGORY),
    ("asian", "asian"),
    ("chinese", "chinese"),
    ("korean", "korean"),
    ("japanese", "japanese"),
    ("russian", "russian"),
    ("ukrainian", "ukrainian"),
    ("big-tits", "big-tits"),
    ("natural-tits", "natural-tits"),
    ("cosplay", "cosplay"),
    ("cute", "cute"),
    ("glasses", "glasses"),
    ("maid", "maid"),
    ("nurse", "nurse"),
    ("nun", "nun"),
    ("stockings", "stockings"),
    ("twins", "twins"),
];

type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct PornPics {
    info: SourceInfo,
    site: String,
    category: Mutex<String>,
    data: OnceCell<FilterData>,
    net: Net,
}

fn parse(url: &str) -> Result<Url, SourceError> {
    Url::parse(url).map_err(|error| SourceError::Other(error.to_string()))
}

fn path_of(url: &str) -> Result<String, SourceError> {
    let parsed = Url::parse(BASE)
        .and_then(|base| base.join(url))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(match parsed.query() {
        Some(query) => format!("{}?{query}", parsed.path()),
        None => parsed.path().to_owned(),
    })
}

fn get(url: &Url) -> Request {
    let mut request = Request::get(url.to_string());
    request.headers.push(("Cookie".into(), "pp_lang=".into()));
    request
}

fn css(selector: &str) -> Result<Selector, SourceError> {
    Selector::parse(selector)
        .map_err(|_error| SourceError::Other(format!("bad selector {selector}")))
}

fn missing() -> SourceError {
    SourceError::Other("missing element".into())
}

fn element_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn select_texts(element: ElementRef<'_>, selector: &str) -> Result<Vec<String>, SourceError> {
    Ok(element.select(&css(selector)?).map(element_text).collect())
}

fn first<'a>(element: ElementRef<'a>, selector: &str) -> Result<ElementRef<'a>, SourceError> {
    element.select(&css(selector)?).next().ok_or_else(missing)
}

fn abs(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    element
        .value()
        .attr(attr)
        .and_then(|value| base.join(value).ok())
        .map_or_else(String::new, String::from)
}

fn offset(page: i32) -> String {
    ((page - 1) * PAGE_SIZE).to_string()
}

fn listing_url(path: &str, recent: bool, page: i32) -> Result<Url, SourceError> {
    let mut path = format!("{BASE}/{}", path.trim_matches('/'));
    if recent {
        path.push_str("/recent");
    }
    path.push('/');
    let mut url = parse(&path)?;
    url.query_pairs_mut()
        .append_pair("limit", &PAGE_SIZE.to_string())
        .append_pair("offset", &offset(page));
    Ok(url)
}

fn parse_mangas(url: &Url, body: &str) -> Result<Vec<SManga>, SourceError> {
    let has = |name: &str| url.query_pairs().any(|(key, _)| key == name);
    let offset = url
        .query_pairs()
        .find(|(key, _)| key == "offset")
        .and_then(|(_, value)| value.parse::<i32>().ok())
        .unwrap_or_default();
    if has("q") || has("period") || offset > 0 {
        let list: Vec<MangaDto> =
            serde_json::from_str(body).map_err(|error| SourceError::Other(error.to_string()))?;
        return list
            .into_iter()
            .map(|dto| {
                Ok(SManga {
                    url: path_of(&dto.url)?,
                    title: Some(dto.title()),
                    thumbnail_url: Some(dto.thumbnail_url),
                    ..Default::default()
                })
            })
            .collect();
    }
    let doc = Html::parse_document(body);
    doc.select(&css(MANGA_SELECTOR)?)
        .map(|element| -> Result<SManga, SourceError> {
            let img = first(element, "img")?;
            Ok(SManga {
                url: path_of(&abs(url, element, "href"))?,
                title: Some(img.value().attr("alt").unwrap_or_default().to_owned()),
                thumbnail_url: Some(abs(url, img, "data-src")),
                ..Default::default()
            })
        })
        .collect()
}

impl PornPics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: languages::info(lang),
            site: if lang == "ja" { "jp" } else { lang }.into(),
            category: Mutex::new(DEFAULT_CATEGORY.into()),
            data: OnceCell::new(),
            net,
        }
    }

    fn zh(&self) -> bool {
        self.info.lang == "zh"
    }

    fn lang_path(&self) -> String {
        if self.info.lang == "en" {
            String::new()
        } else {
            format!("/{}", self.site)
        }
    }

    async fn fetch_text(&self, url: &Url) -> Result<String, SourceError> {
        Ok(self.net.send(get(url)).await?.success()?.text())
    }

    async fn listing(&self, url: Url) -> Result<MangasPage, SourceError> {
        let body = self.fetch_text(&url).await?;
        let mangas = parse_mangas(&url, &body)?;
        Ok(MangasPage {
            has_next_page: i32::try_from(mangas.len()).is_ok_and(|len| len >= PAGE_SIZE),
            mangas,
        })
    }

    async fn search_page(
        &self,
        query: &str,
        recent: bool,
        page: i32,
    ) -> Result<MangasPage, SourceError> {
        let mut url = parse(&format!("{BASE}/search/srch.php"))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("lang", &self.site);
            if recent {
                pairs.append_pair("date", "latest");
            }
            pairs
                .append_pair("limit", &PAGE_SIZE.to_string())
                .append_pair("offset", &offset(page))
                .append_pair("q", query);
        }
        self.listing(url).await
    }

    async fn mangas_page(&self, page: i32, popular: bool) -> Result<MangasPage, SourceError> {
        let option = self.category.lock().await.clone();
        if option != DEFAULT_CATEGORY {
            let path = format!("{}/{option}", self.lang_path());
            return self.listing(listing_url(&path, !popular, page)?).await;
        }
        let period = if popular { 1 } else { 2 };
        let mut url = parse(&format!("{BASE}/popular/api/galleries/list/"))?;
        url.query_pairs_mut()
            .append_pair("limit", &PAGE_SIZE.to_string())
            .append_pair("offset", &offset(page))
            .append_pair("lang", &self.site)
            .append_pair("period", &period.to_string())
            .append_pair("category_id", &(2585 + period).to_string());
        self.listing(url).await
    }

    async fn options(&self, path: &str) -> Result<Vec<Category>, SourceError> {
        let url = parse(&format!("{BASE}{}/{path}", self.lang_path()))?;
        let body = self.fetch_text(&url).await?;
        let doc = Html::parse_document(&body);
        Ok(doc
            .select(&css("#main-list .list-item:not(.view-all) > a")?)
            .map(|anchor| {
                let title = anchor.value().attr("title").unwrap_or_default();
                Category {
                    name: if title.is_empty() {
                        element_text(anchor)
                    } else {
                        title.to_owned()
                    },
                    link: anchor.value().attr("href").unwrap_or_default().to_owned(),
                }
            })
            .collect())
    }

    async fn filter_data(&self) -> Result<&FilterData, SourceError> {
        self.data
            .get_or_try_init(|| async {
                let (tags, categories): (Vec<Category>, Vec<Category>) = self
                    .options("tags/")
                    .await?
                    .into_iter()
                    .partition(|category| category.link.contains("/tags/"));
                Ok(FilterData {
                    categories,
                    tags,
                    pornstars: self.options("pornstars/list/").await?,
                    channels: self.options("channels/list/").await?,
                })
            })
            .await
    }

    async fn details(&self, manga: &SManga) -> Result<MangaUpdate, SourceError> {
        let url = parse(&format!("{BASE}{}", manga.url))?;
        let body = self.fetch_text(&url).await?;
        let doc = Html::parse_document(&body);
        let thumb = doc
            .select(&css(MANGA_SELECTOR)?)
            .next()
            .ok_or_else(missing)?;
        let img = first(thumb, "img")?;
        let info = doc.select(&css("div.gallery-info.to-gall-info")?).next();
        let title = doc.select(&css(".gallery-title h1")?).next().map_or_else(
            || img.value().attr("alt").unwrap_or_default().to_owned(),
            element_text,
        );
        let author = info
            .map(|info| {
                Ok::<_, SourceError>(
                    select_texts(info, "div.gallery-info__item:nth-child(2) a")?.join(", "),
                )
            })
            .transpose()?;
        let genres = info
            .map(|info| select_texts(info, "div.gallery-info__item:not(:nth-child(2)) a"))
            .transpose()?
            .unwrap_or_default();
        let description = info
            .map(|info| {
                Ok::<_, SourceError>(
                    select_texts(info, ".info-rate, .info-views")?
                        .into_iter()
                        .filter(|text| !text.is_empty())
                        .collect::<Vec<_>>()
                        .join(" "),
                )
            })
            .transpose()?;
        let updated = SManga {
            url: manga.url.clone(),
            title: Some(title),
            thumbnail_url: manga
                .thumbnail_url
                .clone()
                .or_else(|| Some(abs(&url, img, "data-src"))),
            author,
            description,
            genre: (!genres.is_empty()).then(|| genres.join(", ")),
            status: 2,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            ..Default::default()
        };
        let chapter = SChapter {
            url: path_of(&manga.url)?,
            name: i18n::text(self.zh(), "chapter.name.default").to_owned(),
            chapter_number: 0.0,
            ..Default::default()
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters: vec![chapter],
            related: None,
        })
    }
}

#[async_trait]
impl Source for PornPics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let zh = self.zh();
        let current = self.category.lock().await.clone();
        Ok(vec![Preference::ListPreference {
            key: Some(CATEGORY_PREF.to_owned()),
            title: Some(i18n::text(zh, "config-category-title").to_owned()),
            summary: Some(format!("{}\n%s", i18n::text(zh, "config-category-summary"))),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(DEFAULT_CATEGORY.to_owned()),
            entries: CATEGORY_OPTIONS
                .iter()
                .map(|(key, _)| i18n::text(zh, &format!("config-category-option-{key}")).to_owned())
                .collect(),
            entry_values: CATEGORY_OPTIONS
                .iter()
                .map(|(_, value)| (*value).to_owned())
                .collect(),
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let (0, PrefValue::Text(category)) = (position, value) {
            *self.category.lock().await = category;
        }
        self.preferences().await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let result = filters::list(self.zh(), self.data.get());
        let _preload = self.filter_data().await;
        Ok(result)
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.mangas_page(page, true).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.mangas_page(page, false).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let recent = filters::state(changes, 0) == 1;
        if !query.trim().is_empty() {
            return self.search_page(query, recent, page).await;
        }
        let data = self.filter_data().await.ok();
        let Some(choice) = data.and_then(|data| filters::selected(data, changes)) else {
            return self.mangas_page(page, !recent).await;
        };
        match choice.kind {
            Kind::PornStar | Kind::Channel => {
                self.search_page(&choice.name.to_lowercase(), recent, page)
                    .await
            }
            Kind::Category | Kind::Tag => {
                self.listing(listing_url(&choice.link, recent, page)?).await
            }
        }
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.details(&manga).await
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = parse(&format!("{BASE}{}", chapter.url))?;
        let body = self.fetch_text(&url).await?;
        let doc = Html::parse_document(&body);
        (0..)
            .zip(doc.select(&css(MANGA_SELECTOR)?))
            .map(|(index, element)| {
                Ok(Page {
                    index,
                    url: String::new(),
                    image_url: Some(abs(&url, element, "href")),
                    music_key: None,
                })
            })
            .collect()
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|m| format!("{BASE}{}", m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{BASE}{}", c.url)))
                .collect(),
        ))
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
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
}
