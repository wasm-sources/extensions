#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use url::Url;

const BASE: &str = "https://cosplaytele.com";
const POPULAR_LIMIT: usize = 20;
const CATEGORIES: &[(&str, &str)] = &[
    ("All", ""),
    ("Cosplay Nude", "category/nude"),
    ("Cosplay Ero", "category/no-nude"),
    ("Cosplay", "category/cosplay"),
];

#[derive(serde::Deserialize)]
struct PopularPost {
    title: Rendered,
    link: String,
    #[serde(rename = "_embedded")]
    embedded: Option<Embedded>,
}

#[derive(serde::Deserialize)]
struct Rendered {
    rendered: String,
}

#[derive(serde::Deserialize)]
struct Embedded {
    #[serde(rename = "wp:featuredmedia")]
    featured_media: Option<Vec<Media>>,
}

#[derive(serde::Deserialize)]
struct Media {
    source_url: String,
}

pub struct CosplayTele {
    info: SourceInfo,
    net: Net,
    tags: tokio::sync::OnceCell<Vec<(String, String)>>,
}

fn other(error: impl std::fmt::Display) -> SourceError {
    SourceError::Other(error.to_string())
}

fn sel(selector: &str) -> Result<Selector, SourceError> {
    Selector::parse(selector).map_err(other)
}

fn absolute(element: &ElementRef<'_>, attr: &str) -> Option<String> {
    let raw = element.value().attr(attr)?;
    if raw.starts_with("https://") || raw.starts_with("http://") {
        return Some(raw.to_owned());
    }
    Url::parse(BASE).ok()?.join(raw).ok().map(String::from)
}

fn text_of(element: &ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn path_of(url: &str) -> String {
    Url::parse(url).map_or_else(|_| url.to_owned(), |parsed| parsed.path().to_owned())
}

fn page_url(page: i32, query: &str) -> Result<Url, SourceError> {
    let mut url = Url::parse(&format!("{BASE}/page/{page}/")).map_err(other)?;
    if !query.is_empty() {
        url.query_pairs_mut().append_pair("s", query);
    }
    Ok(url)
}

fn category_url(value: &str, page: i32, query: &str) -> Result<Url, SourceError> {
    let mut url = Url::parse(BASE).map_err(other)?;
    let page = page.to_string();
    url.path_segments_mut()
        .map_err(|()| SourceError::Other("base URL cannot be a base".into()))?
        .extend(
            value
                .split('/')
                .filter(|segment| !segment.is_empty())
                .chain(["page", page.as_str()]),
        );
    if !query.is_empty() {
        url.query_pairs_mut().append_pair("s", query);
    }
    Ok(url)
}

fn paged(url: &Url, page: i32) -> Result<Url, SourceError> {
    let mut segments: Vec<String> = url
        .path_segments()
        .into_iter()
        .flatten()
        .filter(|segment| !segment.is_empty())
        .map(str::to_owned)
        .collect();
    let page = page.to_string();
    match segments.iter().position(|segment| segment == "page") {
        Some(index) => {
            if let Some(slot) = segments.get_mut(index + 1) {
                *slot = page;
            }
        }
        None => segments.extend(["page".to_owned(), page]),
    }
    let mut paged = url.clone();
    paged
        .path_segments_mut()
        .map_err(|()| SourceError::Other("base URL cannot be a base".into()))?
        .clear()
        .extend(&segments);
    Ok(paged)
}

fn tag_pairs<'a>(anchors: impl Iterator<Item = ElementRef<'a>>) -> Vec<(String, String)> {
    anchors
        .filter_map(|anchor| {
            let href = absolute(&anchor, "href")?;
            if !(href.contains("/tag/") || href.contains("/category/")) {
                return None;
            }
            let path = href
                .split_once(BASE)
                .map_or(href.as_str(), |(_, rest)| rest);
            let path = path.strip_prefix('/').unwrap_or(path);
            Some((text_of(&anchor), path.to_owned()))
        })
        .collect()
}

fn parse_tags(body: &str) -> Result<Vec<(String, String)>, SourceError> {
    let doc = Html::parse_document(body);
    Ok(tag_pairs(doc.select(&sel("#main a")?)))
}

fn merge_categories(tags: &[(String, String)]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = CATEGORIES
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    for (name, value) in tags.iter().filter(|(name, _)| !name.is_empty()) {
        match out.iter_mut().find(|(known, _)| known == name) {
            Some(slot) => slot.1.clone_from(value),
            None => out.push((name.clone(), value.clone())),
        }
    }
    out
}

fn parse_list(body: &str) -> Result<MangasPage, SourceError> {
    let doc = Html::parse_document(body);
    let boxes = sel("main div.box")?;
    let image = sel("img")?;
    let link = sel("h5 a")?;
    let next = sel(".next.page-number")?;
    let mangas = doc
        .select(&boxes)
        .map(|element| -> Result<SManga, SourceError> {
            let anchor = element
                .select(&link)
                .next()
                .ok_or_else(|| SourceError::Other("Title is mandatory".into()))?;
            Ok(SManga {
                url: path_of(&absolute(&anchor, "href").unwrap_or_default()),
                title: Some(text_of(&anchor)),
                thumbnail_url: element
                    .select(&image)
                    .next()
                    .and_then(|img| absolute(&img, "src")),
                ..SManga::default()
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next).next().is_some(),
    })
}

fn parse_date(datetime: &str) -> i64 {
    let day = datetime.split_once('T').map_or(datetime, |(day, _)| day);
    let midnight = NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0));
    let wib = FixedOffset::east_opt(7 * 3600);
    midnight
        .zip(wib)
        .and_then(|(midnight, zone)| midnight.and_local_timezone(zone).single())
        .map_or(0, |time| time.timestamp_millis())
}

fn parse_details(body: &str) -> Result<(SManga, i64), SourceError> {
    let doc = Html::parse_document(body);
    let title = doc
        .select(&sel(".entry-title")?)
        .next()
        .map(|element| text_of(&element))
        .ok_or_else(|| SourceError::Other("Title is mandatory".into()))?;
    let genres: Vec<String> = tag_pairs(doc.select(&sel("#main a")?))
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    let uploaded = doc
        .select(&sel("time.updated")?)
        .next()
        .and_then(|time| time.value().attr("datetime"))
        .map_or(0, parse_date);
    let manga = SManga {
        title: Some(title.clone()),
        description: Some(title),
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        status: 2,
        initialized: true,
        ..SManga::default()
    };
    Ok((manga, uploaded))
}

impl CosplayTele {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        let name = "CosplayTele";
        Self {
            net,
            tags: tokio::sync::OnceCell::new(),
            info: SourceInfo {
                id: 7_395_748_658_970_167_454,
                name: name.into(),
                lang: lang.into(),
                display_name: format!("{name} ({})", lang.to_uppercase()),
                supports_latest: true,
                is_configurable: false,
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }

    async fn fetch(&self, request: Request) -> Result<(String, String), SourceError> {
        let response = self.net.send(request).await?.success()?;
        Ok((
            response.url,
            String::from_utf8_lossy(&response.body).into_owned(),
        ))
    }

    async fn load_tags(&self) -> Result<&[(String, String)], SourceError> {
        self.tags
            .get_or_try_init(|| async {
                let url = format!("{BASE}/explore-categories/");
                let (_, body) = self.fetch(Request::get(&url)).await?;
                parse_tags(&body)
            })
            .await
            .map(Vec::as_slice)
    }

    async fn categories(&self) -> Result<Vec<(String, String)>, SourceError> {
        Ok(merge_categories(self.load_tags().await?))
    }

    async fn list(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let (_, body) = self.fetch(Request::get(url.as_str())).await?;
        parse_list(&body)
    }

    async fn by_url(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        let on_site = matches!(
            url.host_str(),
            Some("cosplaytele.com" | "www.cosplaytele.com")
        );
        let parts: Vec<&str> = url
            .path_segments()
            .into_iter()
            .flatten()
            .filter(|segment| !segment.is_empty())
            .collect();
        match parts.first() {
            Some(&kind) if on_site && matches!(kind, "category" | "tag") => {
                self.list(&paged(url, page)?).await
            }
            Some(_) if on_site => {
                let (_, body) = self.fetch(Request::get(url.as_str())).await?;
                let (mut manga, _) = parse_details(&body)?;
                manga.url = path_of(url.as_str());
                Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                })
            }
            _ => Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            }),
        }
    }
}

#[async_trait]
impl Source for CosplayTele {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let loaded = self.tags.get().is_some();
        let tags: &[(String, String)] = self.tags.get().map_or(&[], Vec::as_slice);
        let mut out = vec![
            Filter::Header {
                name: "NOTE: Only one filter will be applied!".into(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Category".into(),
                values: merge_categories(tags)
                    .into_iter()
                    .map(|(name, _)| name)
                    .collect(),
                default: 0,
            },
        ];
        if !loaded {
            let _preload = self.load_tags().await;
            out.push(Filter::Separator {
                name: String::new(),
            });
            out.push(Filter::Header {
                name: "Tap 'Reset' to load filters".into(),
            });
        }
        Ok(out)
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!(
            "{BASE}/wp-json/wordpress-popular-posts/v1/popular-posts"
        ))
        .map_err(other)?;
        let offset = usize::try_from(page).unwrap_or(0) * POPULAR_LIMIT;
        url.query_pairs_mut()
            .append_pair("offset", &offset.to_string())
            .append_pair("limit", &POPULAR_LIMIT.to_string())
            .append_pair("range", "last7days")
            .append_pair("embed", "true")
            .append_pair("_embed", "wp:featuredmedia")
            .append_pair("_fields", "title,link,_embedded,_links.wp:featuredmedia");
        let request = Request::get(url.as_str()).header("X-Requested-With", "XMLHttpRequest");
        let (_, body) = self.fetch(request).await?;
        let posts: Vec<PopularPost> = serde_json::from_str(&body).map_err(other)?;
        let mangas: Vec<SManga> = posts
            .into_iter()
            .map(|post| SManga {
                url: path_of(&post.link),
                title: Some(post.title.rendered),
                thumbnail_url: post
                    .embedded
                    .and_then(|embedded| embedded.featured_media)
                    .and_then(|media| media.into_iter().next())
                    .map(|media| media.source_url),
                ..SManga::default()
            })
            .collect();
        Ok(MangasPage {
            has_next_page: mangas.len() >= POPULAR_LIMIT,
            mangas,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(&page_url(page, "")?).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return self.by_url(&url, page).await;
        }
        let state = filters
            .iter()
            .find(|change| change.position == 2)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .filter(|state| *state != 0);
        if let Some(index) = state {
            let categories = self.categories().await?;
            let (_, value) = categories
                .get(index)
                .ok_or_else(|| SourceError::Other("Category filter out of range".into()))?;
            return self.list(&category_url(value, page, query)?).await;
        }
        self.list(&page_url(page, query)?).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _: Vec<SChapter>,
        _: bool,
        _: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE}{}", manga.url);
        let (final_url, body) = self.fetch(Request::get(&url)).await?;
        let (details, uploaded) = parse_details(&body)?;
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![SChapter {
                url: path_of(&final_url),
                name: "Gallery".into(),
                chapter_number: -1.0,
                date_upload: uploaded,
                ..SChapter::default()
            }],
            related: None,
        })
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{BASE}{}", chapter.url);
        let (_, body) = self.fetch(Request::get(&url)).await?;
        let doc = Html::parse_document(&body);
        let images = sel(".gallery-item img")?;
        Ok(doc
            .select(&images)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: absolute(&img, "src"),
                music_key: None,
            })
            .collect())
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE}{}", chapter.url)))
                .collect(),
        ))
    }
    async fn set_preference(&self, _: usize, _: PrefValue) -> Result<Vec<Preference>, SourceError> {
        Err(SourceError::Unsupported)
    }
    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }
    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<tokio::sync::mpsc::Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }
}

#[cfg(test)]
#[tokio::test]
async fn filters_load_on_reset() {
    let tape =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/cosplaytele/all/tape");
    let source = CosplayTele::new("all", Net::Tape(tape), Arc::new(|| 0));
    let before = source.filters().await.unwrap();
    assert!(matches!(before.last(), Some(Filter::Header { .. })));
    let after = source.filters().await.unwrap();
    assert!(matches!(after.last(), Some(Filter::Select { values, .. }) if values.len() > 4));
}
