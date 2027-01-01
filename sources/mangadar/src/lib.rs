#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod parse;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, RateLimit, Request, Response};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangadar.com";
const SOURCE_ID: i64 = 3_975_276_517_041_363_504;
const SORT_POSITION: i32 = 0;
const TYPE_POSITION: i32 = 1;
const STATUS_POSITION: i32 = 2;
const GENRE_POSITION: i32 = 3;

const SORT_OPTIONS: &[(&str, &str)] = &[("الأخيرة", "latest"), ("الأكثر شعبية", "popular")];
const TYPE_OPTIONS: &[(&str, &str)] = &[
    ("الكل", ""),
    ("مانغا", "manga"),
    ("مانهوا", "manhwa"),
    ("مانهوا صيني", "manhua"),
];
const STATUS_OPTIONS: &[(&str, &str)] =
    &[("الكل", ""), ("مستمر", "ongoing"), ("مكتمل", "completed")];
const GENRE_OPTIONS: &[(&str, &str)] = &[
    ("الكل", ""),
    ("أكشن", "action"),
    ("مغامرة", "adventure"),
    ("كوميديا", "comedy"),
    ("دراما", "drama"),
    ("خيال", "fantasy"),
    ("رعب", "horror"),
    ("رومانسي", "romance"),
    ("شونين", "shounen"),
    ("سينين", "seinen"),
    ("مدرسي", "school"),
    ("خارق للطبيعة", "supernatural"),
    ("تاريخي", "historical"),
    ("إيسيكاي", "isekai"),
    ("تناسخ", "reincarnation"),
    ("نفسي", "psychological"),
    ("تشويق", "suspense"),
    ("خيال حضري", "urban-fantasy"),
    ("الفنون القتالية", "martial-arts"),
    ("سفر عبر الزمن", "time-travel"),
    ("غموض", "mystery"),
    ("حائز على جوائز", "award-winning"),
    ("شريرة", "villainess"),
    ("خيال علمي", "sci-fi"),
    ("بقاء", "survival"),
    ("شريحة من الحياة", "slice-of-life"),
];

pub struct Mangadar {
    info: SourceInfo,
    net: Net,
    rate: RateLimit,
}

impl Mangadar {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangaDar".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MangaDar ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            rate: RateLimit::default(),
        }
    }

    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        if !matches!(self.net, Net::Tape(_)) {
            self.rate.wait(2, 1);
        }
        self.net.send(request).await?.success()
    }

    async fn fetch_document(&self, url: &str) -> Result<(String, Url), SourceError> {
        let response = self.send(Request::get(url)).await?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((response.text(), base))
    }

    async fn listing(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (body, base) = self.fetch_document(url).await?;
        parse::listing(&body, &base)
    }

    async fn search_text(&self, query: &str) -> Result<MangasPage, SourceError> {
        let mut url = parse_url(&format!("{BASE_URL}/wp-admin/admin-ajax.php"))?;
        url.query_pairs_mut()
            .append_pair("action", "mangaverse_search")
            .append_pair("q", query);
        let response = self.send(Request::get(url.as_str())).await?;
        parse::search_results(&response.body)
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let slug = url
            .path_segments()
            .and_then(|mut segments| segments.rfind(|segment| !segment.is_empty()))
            .unwrap_or_default();
        if slug.trim().is_empty() || slug == "page" {
            return Ok(None);
        }
        let (body, _) = self.fetch_document(url.as_str()).await?;
        Ok(Some(parse::details(&body)?))
    }
}

fn parse_url(raw: &str) -> Result<Url, SourceError> {
    Url::parse(raw).map_err(|error| SourceError::Other(error.to_string()))
}

fn catalog_url(page: i32, query: &[(&str, &str)]) -> Result<Url, SourceError> {
    let mut url = parse_url(&format!("{BASE_URL}/manga/"))?;
    if page > 1 {
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?
            .push("page")
            .push(&page.to_string());
    }
    if !query.is_empty() {
        url.query_pairs_mut().extend_pairs(query.iter().copied());
    }
    Ok(url)
}

fn select_filter(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

fn select_index(filters: &[FilterChange], position: i32, count: usize) -> usize {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|index| *index < count)
        .unwrap_or(0)
}

fn option_value(options: &[(&str, &'static str)], index: usize) -> &'static str {
    options.get(index).map_or("", |(_, value)| value)
}

fn absolute_url(query: &str) -> Option<Url> {
    Url::parse(query.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

#[async_trait]
impl Source for Mangadar {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            select_filter("الترتيب", SORT_OPTIONS),
            select_filter("النوع", TYPE_OPTIONS),
            select_filter("الحالة", STATUS_OPTIONS),
            select_filter("التصنيف", GENRE_OPTIONS),
        ])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(&format!("{BASE_URL}/manga/page/{page}/"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(catalog_url(page, &[("sort", "new")])?.as_str())
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            let mangas = self.manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        if !query.trim().is_empty() {
            return self.search_text(query).await;
        }
        let sort = option_value(
            SORT_OPTIONS,
            select_index(filters, SORT_POSITION, SORT_OPTIONS.len()),
        );
        let kind = option_value(
            TYPE_OPTIONS,
            select_index(filters, TYPE_POSITION, TYPE_OPTIONS.len()),
        );
        let status = option_value(
            STATUS_OPTIONS,
            select_index(filters, STATUS_POSITION, STATUS_OPTIONS.len()),
        );
        let genre = option_value(
            GENRE_OPTIONS,
            select_index(filters, GENRE_POSITION, GENRE_OPTIONS.len()),
        );
        let query: Vec<(&str, &str)> = [
            ("sort", sort),
            ("type", kind),
            ("status", status),
            ("genre", genre),
        ]
        .into_iter()
        .filter(|(_, value)| !value.is_empty())
        .collect();
        self.listing(catalog_url(page, &query)?.as_str()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}/manga/{}", manga.url);
        let (body, _) = self.fetch_document(&url).await?;
        let details = parse::details(&body)?;
        let chapters = parse::chapters(&body)?;
        Ok(MangaUpdate {
            manga: SManga {
                url: manga.url,
                initialized: true,
                ..details
            },
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/manga/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{BASE_URL}{}", chapter.url);
        let (body, _) = self.fetch_document(&url).await?;
        parse::pages(&body)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.send(Request::get(&url)).await?.into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.send(Request::get(url)).await?.into_fetched())
    }
}
