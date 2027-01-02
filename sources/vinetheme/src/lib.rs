pub mod sites;

mod description;
mod dto;
mod filters;
mod layout;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response, nextjs};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    ApiSeries, ChapterDetailDto, DetailDto, JsonLdBookDto, JsonLdScriptDto, MangaDto, RelatedDto,
};
use crate::filters::Filters;
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const HIDE_LOCKED_PREF: &str = "pref_hide_locked_chapters";
const PAGE_SIZE: &str = "24";

pub struct VineTheme {
    site: Site,
    info: SourceInfo,
    net: Net,
    hide_locked: Mutex<bool>,
}

impl VineTheme {
    #[must_use]
    pub fn new(site: Site, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: site.id,
            name: site.name.clone(),
            lang: site.lang.clone(),
            supports_latest: true,
            is_configurable: true,
            display_name: format!("{} ({})", site.name, site.lang.to_uppercase()),
            base_url: Some(site.base_url.clone()),
            home_url: Some(site.base_url.clone()),
        };
        Self {
            site,
            info,
            net,
            hide_locked: Mutex::new(true),
        }
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.site.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn series_url(&self, slug: &str) -> String {
        format!("{}/series/comic/{slug}", self.site.base_url)
    }

    fn hides_locked(&self) -> bool {
        match self.hide_locked.lock() {
            Ok(guard) => *guard,
            Err(_) => true,
        }
    }

    fn manga_url(&self, manga: &SManga) -> String {
        self.series_url(memo_text(&manga.memo, "slug").unwrap_or(""))
    }

    fn chapter_url(&self, chapter: &SChapter) -> Result<String, SourceError> {
        let slug = memo_text(&chapter.memo, "slug").ok_or_else(|| missing("chapter slug"))?;
        let number = memo_text(&chapter.memo, "number").ok_or_else(|| missing("chapter number"))?;
        Ok(format!("{}/chapter/{number}", self.series_url(slug)))
    }

    async fn rsc(&self, url: &str) -> Result<Response, SourceError> {
        let request = Request::get(with_rsc(url))
            .header("RSC", "1")
            .header("X-Requested-With", "XMLHttpRequest");
        self.net.send(request).await?.success()
    }

    async fn list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let request = Request::get(url).header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?.success()?;
        let data: ApiSeries = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid series json: {error}")))?;
        let base = self.base()?;
        Ok(MangasPage {
            mangas: data
                .data
                .iter()
                .map(|manga| manga.to_smanga(&base, None, "", None))
                .collect(),
            has_next_page: data.meta.is_some_and(|meta| meta.has_more),
        })
    }

    async fn browse(&self, sort: &str, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{}/api/series?sort={sort}&contentMode=comics&page={page}&limit={PAGE_SIZE}",
            self.site.base_url
        );
        self.list(&url).await
    }

    fn search_url(&self, query: &str) -> Result<Url, SourceError> {
        let mut url = Url::parse(&format!("{}/api/series", self.site.base_url))
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs
                .append_pair("limit", PAGE_SIZE)
                .append_pair("contentMode", "comics");
            if !query.is_empty() {
                pairs.append_pair("q", query);
            }
        }
        Ok(url)
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
        let (Some(&"series"), Some(&"comic"), Some(slug)) =
            (segments.first(), segments.get(1), segments.get(2))
        else {
            return Ok(None);
        };
        if slug.is_empty() {
            return Ok(None);
        }
        let response = self.rsc(&self.series_url(slug)).await?;
        let Some(detail) = extract::<DetailDto>(&response, dto::detail_predicate)? else {
            return Ok(None);
        };
        let author = author(&response)?;
        Ok(Some(detail.series.to_smanga(&base, None, slug, author)))
    }

    async fn all_chapters(
        &self,
        manga: &SManga,
        details: Option<&DetailDto>,
        existing: Vec<SChapter>,
    ) -> Result<Vec<SChapter>, SourceError> {
        let Some(details) = details else {
            return Ok(Vec::new());
        };
        let hide = self.hides_locked();
        let slug = memo_text(&manga.memo, "slug").unwrap_or("");
        let partial = !existing.is_empty() && details.total_pages > 1;
        let mut raw = details.chapters.clone();
        if existing.is_empty() && details.total_pages > 1 {
            for page in 2..=details.total_pages {
                let url = format!("{}?sort=desc&page={page}", self.series_url(slug));
                let response = self.rsc(&url).await?;
                if let Some(more) = extract::<DetailDto>(&response, dto::detail_predicate)? {
                    raw.extend(more.chapters);
                }
            }
        }
        let team = details
            .series
            .team
            .as_ref()
            .and_then(|team| team.name.as_deref());
        let mut chapters: Vec<SChapter> = raw
            .iter()
            .filter(|chapter| !(chapter.is_locked && hide))
            .map(|chapter| chapter.to_schapter(slug, team, &self.site.base_url))
            .collect();
        if partial {
            let newest = details
                .chapters
                .iter()
                .map(|chapter| chapter.number)
                .reduce(f64::max)
                .unwrap_or(f64::MAX);
            chapters.extend(existing.into_iter().filter(|chapter| {
                !(hide && is_locked(&chapter.memo)) && sort_number(chapter) <= newest
            }));
        }
        let mut seen = HashSet::new();
        chapters.retain(|chapter| seen.insert(chapter.url.clone()));
        chapters.sort_by(|a, b| sort_number(b).total_cmp(&sort_number(a)));
        Ok(chapters)
    }

    pub async fn related_manga(&self, manga: &SManga) -> Result<Vec<SManga>, SourceError> {
        let slug = memo_text(&manga.memo, "slug").unwrap_or("");
        let response = self
            .rsc(&format!("{}?sort=desc", self.series_url(slug)))
            .await?;
        let related = extract::<RelatedDto>(&response, dto::related_predicate)?;
        let base = self.base()?;
        Ok(related
            .map_or_else(Vec::new, |related| related.similar_series)
            .into_iter()
            .filter(MangaDto::is_comic)
            .map(|manga| manga.to_smanga(&base, None, "", None))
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

    fn preference_list(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF.to_owned()),
            title: Some("Hide locked chapters".to_owned()),
            summary: Some("Hide chapters that require coins to read".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.hides_locked()),
            default: true,
        }]
    }
}

#[async_trait]
impl Source for VineTheme {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse("popular", page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse("updated", page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            return Ok(MangasPage {
                mangas: self.get_manga_by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        let mut url = self.search_url(query)?;
        Filters::default()
            .apply(&self.net, &self.site.base_url, &mut url, filters)
            .await?;
        url.query_pairs_mut().append_pair("page", &page.to_string());
        self.list(url.as_str()).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Filters::default()
            .list(&self.net, &self.site.base_url)
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = memo_text(&manga.memo, "slug").unwrap_or("");
        let response = self
            .rsc(&format!("{}?sort=desc", self.series_url(slug)))
            .await?;
        let details = extract::<DetailDto>(&response, dto::detail_predicate)?;
        let updated = if fetch_details {
            let mut next = match &details {
                Some(details) => {
                    let base = self.base()?;
                    let author = author(&response)?;
                    details
                        .series
                        .to_smanga(&base, memo_text(&manga.memo, "slug"), "", author)
                }
                None => manga.clone(),
            };
            next.initialized = true;
            next
        } else {
            manga.clone()
        };
        let chapters = if fetch_chapters {
            self.all_chapters(&manga, details.as_ref(), chapters)
                .await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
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
            .map(|chapter| self.chapter_url(chapter).map(Some))
            .collect::<Result<_, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if is_locked(&chapter.memo) {
            return Err(SourceError::Other("This chapter is locked".to_owned()));
        }
        let url = self.chapter_url(chapter)?;
        let id = memo_text(&chapter.memo, "id").ok_or_else(|| missing("chapter id"))?;
        let response = self.rsc(&url).await?;
        let pages: Vec<Value> = extract::<ChapterDetailDto>(&response, dto::chapter_predicate)?
            .map_or_else(Vec::new, |detail| detail.chapter.pages);
        let base = self.site.base_url.as_str();
        let base_url = self.base()?;
        let key = if pages.iter().any(is_fragment) {
            Some(layout::layout_key(&self.net, base, id, &url).await?)
        } else {
            None
        };
        let mut out = Vec::with_capacity(pages.len());
        for (index, page) in pages.iter().enumerate() {
            let image = match &key {
                Some(key) if is_fragment(page) => layout::layout_url(base, page, key)?,
                _ => absolute_image(&base_url, page)?,
            };
            out.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image),
                music_key: None,
            });
        }
        Ok(out)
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
        let url = self.image_url(page).await?;
        let fetched = if is_layout_url(&url) {
            layout::assemble(&self.net, &url).await?
        } else {
            self.fetch_to_file(&url).await?
        };
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preference_list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(hide) = value
            && let Ok(mut guard) = self.hide_locked.lock()
        {
            *guard = hide;
        }
        Ok(self.preference_list())
    }
}

fn extract<T: DeserializeOwned>(
    response: &Response,
    predicate: fn(&Value) -> bool,
) -> Result<Option<T>, SourceError> {
    nextjs::extract_optional(
        response.header("content-type").unwrap_or_default(),
        &response.body,
        predicate,
    )
}

fn author(response: &Response) -> Result<Option<String>, SourceError> {
    let Some(script) = extract::<JsonLdScriptDto>(response, dto::json_ld_predicate)? else {
        return Ok(None);
    };
    let book: JsonLdBookDto = serde_json::from_str(&script.html)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(book.author.and_then(|person| person.name))
}

fn absolute_image(base: &Url, page: &Value) -> Result<String, SourceError> {
    let image = page["imageUrl"]
        .as_str()
        .ok_or_else(|| missing("page image"))?;
    base.join(image)
        .map(|url| url.to_string())
        .map_err(|error| SourceError::Other(error.to_string()))
}

fn is_fragment(page: &Value) -> bool {
    page["fragmentMap"].is_string()
}

fn is_layout_url(url: &str) -> bool {
    url.split_once('#')
        .is_some_and(|(_, fragment)| fragment.starts_with('{'))
}

fn is_locked(memo: &Map<String, Value>) -> bool {
    memo.get("isLocked").and_then(Value::as_bool) == Some(true)
}

fn memo_text<'a>(memo: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    memo.get(key)?.as_str()
}

fn missing(field: &str) -> SourceError {
    SourceError::Other(format!("missing {field}"))
}

fn with_rsc(url: &str) -> String {
    if url.contains('?') {
        format!("{url}&_rsc")
    } else {
        format!("{url}?_rsc")
    }
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn sort_number(chapter: &SChapter) -> f64 {
    if let Some(parsed) = chapter
        .number
        .as_deref()
        .and_then(|raw| raw.parse::<f64>().ok())
        .filter(|value| value.is_finite())
    {
        return parsed;
    }
    if chapter.chapter_number.is_finite() && chapter.chapter_number >= 0.0 {
        f64::from(chapter.chapter_number)
    } else {
        f64::NEG_INFINITY
    }
}
