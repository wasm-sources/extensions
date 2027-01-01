mod feed;
mod filters;
mod html;
mod markdown;
mod parse;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use serde::{Deserialize, Serialize};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::feed::{Blogger, Entry, manga_list};
use crate::filters::{category_query, filters as build_filters};
use crate::html::{abs_url, doc_base_url, first, jsoup_text, regex, required, select};
use crate::parse::{
    add_path_segment, api_url, apply_yokai_chapters, blogger_original_size, chapter_feed_url,
    extract_yokai_downloads, hibon_chapter_label, ini_otaku_cover_size, parse_details,
    parse_hibon_pages, parse_homo_details, parse_html_search, parse_pages, parse_popular,
    push_query, set_query_param,
};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const MAX_MANGA_RESULTS: i32 = 20;
const MAX_CHAPTER_RESULTS: usize = 150;
const POST_PATH_PATTERN: &str = r"^/[0-9]{4}/[0-9]{2}/[^/]+\.html$";

#[derive(Deserialize, Serialize)]
struct FeedUrl {
    url: String,
    old: bool,
    new: bool,
    category: String,
}

impl FeedUrl {
    fn is_valid(&self, site: &Site) -> bool {
        self.old == site.use_old_chapter_feed
            && self.new == site.use_new_chapter_feed
            && self.category == site.chapter_category
    }
}

pub struct ZeistManga {
    config: Site,
    info: SourceInfo,
    net: Net,
    now: Clock,
    recent_requests: Mutex<VecDeque<i64>>,
}

impl ZeistManga {
    #[must_use]
    pub fn new(config: Site, net: Net, now: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: config.supports_latest,
            is_configurable: false,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self {
            config,
            info,
            net,
            now,
            recent_requests: Mutex::new(VecDeque::new()),
        }
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.config.base_url, manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.config.base_url, chapter.url)
    }

    async fn wait_rate_limit(&self, url: &str) {
        if self.config.requests_per_period == 0 || matches!(self.net, Net::Tape(_)) {
            return;
        }
        if self.config.rate_limit_same_host {
            let same = Url::parse(url)
                .ok()
                .zip(self.base().ok())
                .is_some_and(|(a, b)| a.host_str() == b.host_str());
            if !same {
                return;
            }
        }
        let period = i64::try_from(self.config.rate_limit_period_ms).unwrap_or(1000);
        loop {
            let sleep_ms = {
                let Ok(mut queue) = self.recent_requests.lock() else {
                    return;
                };
                let now = (self.now)();
                while queue
                    .front()
                    .is_some_and(|&ts| now.saturating_sub(ts) >= period)
                {
                    queue.pop_front();
                }
                if queue.len() < self.config.requests_per_period {
                    queue.push_back(now);
                    None
                } else {
                    queue
                        .front()
                        .map(|&oldest| (period - now.saturating_sub(oldest)).max(1))
                }
            };
            match sleep_ms {
                Some(ms) => {
                    tokio::time::sleep(Duration::from_millis(u64::try_from(ms).unwrap_or(1))).await;
                }
                None => return,
            }
        }
    }

    async fn get(&self, url: String) -> Result<Response, SourceError> {
        self.wait_rate_limit(&url).await;
        self.net.send(Request::get(url)).await?.success()
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.get(url).await?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn get_blogger(&self, url: String) -> Result<Blogger, SourceError> {
        let response = self.get(url).await?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid blogger feed: {error}")))
    }

    async fn get_post_by_path(&self, path: &str) -> Result<Option<Entry>, SourceError> {
        let mut url = api_url(&self.config.base_url, "")?;
        push_query(&mut url, "path", path);
        let entries = self
            .get_blogger(url.into())
            .await?
            .feed
            .map_or_else(Vec::new, crate::feed::Feed::entries);
        Ok((entries.len() == 1)
            .then(|| entries.into_iter().next())
            .flatten())
    }

    async fn get_first_post(&self, url: Url) -> Result<Option<Entry>, SourceError> {
        let entries = self
            .get_blogger(url.into())
            .await?
            .feed
            .map_or_else(Vec::new, crate::feed::Feed::entries);
        Ok(entries.into_iter().next())
    }

    fn latest_updates_url(&self, page: i32) -> Result<Url, SourceError> {
        let start_index = MAX_MANGA_RESULTS * (page - 1) + 1;
        let mut url = api_url(&self.config.base_url, "")?;
        push_query(&mut url, "orderby", "published");
        push_query(
            &mut url,
            "max-results",
            &(MAX_MANGA_RESULTS + 1).to_string(),
        );
        push_query(&mut url, "start-index", &start_index.to_string());
        push_query(&mut url, "q", &category_query(&self.config, "", &[]));
        Ok(url)
    }

    async fn fetch_search_feed(&self, url: Url) -> Result<MangasPage, SourceError> {
        let blogger = self.get_blogger(url.into()).await?;
        let mut page = manga_list(blogger.feed, &self.config.base_url)?;
        if self.config.has(Quirk::IniOtakuCovers) {
            for manga in &mut page.mangas {
                if let Some(thumb) = &manga.thumbnail_url {
                    manga.thumbnail_url = Some(ini_otaku_cover_size(thumb)?);
                }
            }
        }
        if self.config.has(Quirk::HomoFeed) || self.config.has(Quirk::JenFeed) {
            for manga in &mut page.mangas {
                manga.title = manga.title.take().map(|t| t.trim().to_owned());
            }
        }
        Ok(page)
    }

    async fn get_chapter_list(
        &self,
        feed_url: &str,
        yokai_downloads: Vec<SChapter>,
    ) -> Result<Vec<SChapter>, SourceError> {
        let mut all_entries = Vec::new();
        loop {
            let mut url = Url::parse(feed_url).map_err(|error| {
                SourceError::Other(format!("invalid chapter feed url: {error}"))
            })?;
            set_query_param(
                &mut url,
                "start-index",
                &(all_entries.len() + 1).to_string(),
            );
            set_query_param(&mut url, "max-results", &MAX_CHAPTER_RESULTS.to_string());
            let feed = required(self.get_blogger(url.into()).await?.feed, "chapter API feed")?;
            let total = feed.total();
            let entries = feed.entries();
            let batch_empty = entries.is_empty();
            all_entries.extend(entries);
            if batch_empty || all_entries.len() >= total {
                break;
            }
        }
        let chapters: Vec<SChapter> = all_entries
            .iter()
            .filter(|entry| {
                entry
                    .labels()
                    .any(|label| label == self.config.chapter_category)
            })
            .map(|entry| {
                entry.chapter(
                    &self.config.base_url,
                    self.config.prefer_chapter_updated_date,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        if self.config.has(Quirk::YokaiChapters) {
            return apply_yokai_chapters(chapters, yokai_downloads);
        }
        Ok(chapters)
    }

    async fn hibon_chapters(&self, manga_url: &str) -> Result<Vec<SChapter>, SourceError> {
        let post = required(self.get_post_by_path(manga_url).await?, "hibon series post")?;
        let Some(label) = hibon_chapter_label(&self.config, &post)? else {
            let fragment = Html::parse_fragment(post.content()?);
            if first(fragment.root_element(), "#capitulo-one-shot img")?.is_some() {
                let mut chapter = post.chapter(&self.config.base_url, false)?;
                "One-shot".clone_into(&mut chapter.name);
                return Ok(vec![chapter]);
            }
            return Ok(Vec::new());
        };
        let mut url = Url::parse(&format!("{}/feeds/posts/summary/-/", self.config.base_url))
            .map_err(|error| SourceError::Other(format!("invalid summary url: {error}")))?;
        add_path_segment(&mut url, &label)?;
        url.set_query(Some("alt=json"));
        push_query(&mut url, "max-results", "500");
        let feed = required(
            self.get_blogger(url.into()).await?.feed,
            "hibon chapter feed",
        )?;
        let spaces_re = regex(r"\s+")?;
        feed.entries()
            .into_iter()
            .filter(|entry| !entry.labels().any(|l| l == "Series"))
            .map(|entry| {
                let mut chapter = entry.chapter(&self.config.base_url, false)?;
                chapter.name = spaces_re.replace_all(&chapter.name, " ").trim().to_owned();
                Ok(chapter)
            })
            .collect()
    }

    async fn hibon_manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let updated_manga = if fetch_details {
            let (doc, base) = self.get_doc(self.manga_url(&manga)).await?;
            let mut details = parse_details(&self.config, &doc, &base)?;
            details.url.clone_from(&manga.url);
            details.initialized = true;
            details
        } else {
            let mut kept = manga.clone();
            kept.initialized = true;
            kept
        };
        let updated_chapters = if fetch_chapters {
            self.hibon_chapters(&manga.url).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn homo_manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let post = required(self.get_post_by_path(&manga.url).await?, "homo series post")?;
        let base = self.base()?;
        let (details, feed_url) = {
            let doc = Html::parse_fragment(post.content()?);
            let mut details = parse_homo_details(&self.config, &post, &doc, &base)?;
            details.initialized = true;
            let feed_url = if fetch_chapters {
                Some(chapter_feed_url(
                    &self.config,
                    &doc,
                    manga.title.as_deref().unwrap_or_default(),
                )?)
            } else {
                None
            };
            (details, feed_url)
        };
        let updated_chapters = match feed_url {
            Some(url) => self.get_chapter_list(&url, Vec::new()).await?,
            None => chapters,
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn get_mangas_by_url(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        let base = self.base()?;
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if url.host_str() == base.host_str()
            && segments.len() == 3
            && *segments.first().ok_or(SourceError::NotFound)? == "search"
            && *segments.get(1).ok_or(SourceError::NotFound)? == "label"
        {
            if self.config.has(Quirk::HibonFeed) {
                let mut list_url = self.latest_updates_url(page)?;
                let existing = list_url
                    .query_pairs()
                    .find_map(|(k, v)| (k == "q").then(|| v.into_owned()))
                    .unwrap_or_default();
                set_query_param(
                    &mut list_url,
                    "q",
                    &format!(
                        "{existing} label:\"{}\"",
                        *segments.get(2).ok_or(SourceError::NotFound)?
                    ),
                );
                return self.fetch_search_feed(list_url).await;
            }
            if self.config.has(Quirk::HomoFeed) || self.config.has(Quirk::JenFeed) {
                return self
                    .search(
                        page,
                        &format!(
                            "label:\"{}\"",
                            *segments.get(2).ok_or(SourceError::NotFound)?
                        ),
                        &[],
                    )
                    .await;
            }
        }
        Ok(match self.get_manga_by_url(url).await? {
            Some(manga) => MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            },
            None => MangasPage::default(),
        })
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if self.config.has(Quirk::IniOtakuLinks) {
            return self.ini_otaku_manga_by_url(url).await;
        }
        if self.config.has(Quirk::AesirLinks) {
            return self.aesir_manga_by_url(url).await;
        }
        if self.config.has(Quirk::LightsaberLinks) {
            return self.lightsaber_manga_by_url(url).await;
        }
        if self.config.has(Quirk::HibonFeed) {
            return self.hibon_manga_by_url(url).await;
        }
        if self.config.has(Quirk::HomoFeed) {
            return self.homo_manga_by_url(url).await;
        }
        if self.config.has(Quirk::JenFeed) {
            return self.jen_manga_by_url(url).await;
        }
        let base = self.base()?;
        if strip_www(url.host_str()) != strip_www(base.host_str())
            || !regex(POST_PATH_PATTERN)?.is_match(url.path())
        {
            return Ok(None);
        }
        let Some(post) = self.get_post_by_path(url.path()).await? else {
            return Ok(None);
        };
        if post
            .labels()
            .any(|term| self.config.excluded_categories().any(|ex| ex == term))
        {
            return Ok(None);
        }
        Ok(Some(post.manga(&self.config.base_url)?))
    }

    async fn ini_otaku_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != self.base()?.host_str() {
            return Ok(None);
        }
        let label = {
            let (doc, base) = self.get_doc(url.to_string()).await?;
            if let Some(title_el) = first(doc.root_element(), "main h1[itemprop=name]")? {
                let title = jsoup_text(title_el);
                if !title.is_empty() {
                    let mut details = parse_details(&self.config, &doc, &base)?;
                    url.path().clone_into(&mut details.url);
                    details.title = Some(title);
                    return Ok(Some(details));
                }
            }
            let Some(link) = first(doc.root_element(), "header h1 > a[href*=/search/label/]")?
            else {
                return Ok(None);
            };
            let href = abs_url(&base, link, "href");
            let Some(label) = Url::parse(&href).ok().and_then(|u| {
                u.path_segments()
                    .and_then(|mut s| s.next_back().map(str::to_owned))
            }) else {
                return Ok(None);
            };
            label
        };
        let mut feed_url = api_url(&self.config.base_url, "")?;
        push_query(
            &mut feed_url,
            "q",
            &format!("label:\"{label}\" -label:{}", self.config.chapter_category),
        );
        let entries = self
            .get_blogger(feed_url.into())
            .await?
            .feed
            .map_or_else(Vec::new, crate::feed::Feed::entries);
        if entries.len() != 1 {
            return Ok(None);
        }
        let Some(entry) = entries.into_iter().next() else {
            return Ok(None);
        };
        let mut manga = entry.manga(&self.config.base_url)?;
        if let Some(thumb) = &manga.thumbnail_url {
            manga.thumbnail_url = Some(ini_otaku_cover_size(thumb)?);
        }
        Ok(Some(manga))
    }

    async fn aesir_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if strip_www(url.host_str()) != strip_www(base.host_str())
            || !regex(POST_PATH_PATTERN)?.is_match(url.path())
        {
            return Ok(None);
        }
        let mut post_url = api_url(&self.config.base_url, "")?;
        push_query(&mut post_url, "path", url.path());
        let Some(post) = self.get_first_post(post_url).await? else {
            return Ok(None);
        };
        let labels: Vec<&str> = post.labels().collect();
        if !labels.contains(&self.config.chapter_category.as_str()) {
            return Ok(Some(post.manga(&self.config.base_url)?));
        }
        let others: Vec<&str> = labels
            .into_iter()
            .filter(|l| *l != self.config.chapter_category)
            .collect();
        let [series_label] = others.as_slice() else {
            return Ok(None);
        };
        let mut series_url = api_url(&self.config.base_url, "Series")?;
        add_path_segment(&mut series_url, series_label)?;
        self.get_first_post(series_url)
            .await?
            .map(|entry| entry.manga(&self.config.base_url))
            .transpose()
    }

    async fn lightsaber_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != self.base()?.host_str()
            || !regex(POST_PATH_PATTERN)?.is_match(url.path())
        {
            return Ok(None);
        }
        let Some(post) = self.get_post_by_path(url.path()).await? else {
            return Ok(None);
        };
        let labels: Vec<&str> = post.labels().collect();
        if !labels.contains(&self.config.chapter_category.as_str()) {
            return Ok(Some(post.manga(&self.config.base_url)?));
        }
        let series_labels = labels
            .into_iter()
            .filter(|l| *l != self.config.chapter_category)
            .map(|l| format!("label:\"{l}\""))
            .collect::<Vec<_>>()
            .join(" ");
        let mut feed_url = api_url(&self.config.base_url, "")?;
        push_query(
            &mut feed_url,
            "q",
            &format!(
                "{{{series_labels}}} -label:\"{}\"",
                self.config.chapter_category
            ),
        );
        let entries = self
            .get_blogger(feed_url.into())
            .await?
            .feed
            .map_or_else(Vec::new, crate::feed::Feed::entries);
        if entries.len() != 1 {
            return Ok(None);
        }
        entries
            .into_iter()
            .next()
            .map(|entry| entry.manga(&self.config.base_url))
            .transpose()
    }

    async fn hibon_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != self.base()?.host_str()
            || !regex(POST_PATH_PATTERN)?.is_match(url.path())
        {
            return Ok(None);
        }
        let post = required(self.get_post_by_path(url.path()).await?, "hibon post")?;
        let labels: Vec<String> = post.labels().map(str::to_owned).collect();
        let series = if labels.iter().any(|l| l == "Series") {
            post
        } else {
            let others: Vec<&str> = labels
                .iter()
                .map(String::as_str)
                .filter(|l| *l != self.config.chapter_category && *l != "Project")
                .collect();
            let [label] = others.as_slice() else {
                return Ok(None);
            };
            let mut series_url = api_url(&self.config.base_url, "Series")?;
            add_path_segment(&mut series_url, label)?;
            let Some(found) = self.get_first_post(series_url).await? else {
                return Ok(None);
            };
            found
        };
        if !series.labels().any(|l| l == "Manga") {
            return Ok(None);
        }
        let manga = series.manga(&self.config.base_url)?;
        Ok(Some(
            self.hibon_manga_update(manga, Vec::new(), true, false)
                .await?
                .manga,
        ))
    }

    async fn homo_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != self.base()?.host_str()
            || !regex(POST_PATH_PATTERN)?.is_match(url.path())
        {
            return Ok(None);
        }
        let post = required(self.get_post_by_path(url.path()).await?, "homo post")?;
        let labels: Vec<String> = post.labels().map(str::to_owned).collect();
        let series = if labels.iter().any(|l| l == &self.config.chapter_category) {
            let query_labels = labels
                .iter()
                .filter(|l| {
                    *l != &self.config.chapter_category
                        && !self.config.included_categories.contains(l)
                })
                .map(|l| format!("label:\"{l}\""))
                .collect::<Vec<_>>()
                .join(" ");
            let mut feed_url = api_url(&self.config.base_url, "")?;
            push_query(
                &mut feed_url,
                "q",
                &format!("label:\"Series\" {{{query_labels}}}"),
            );
            push_query(&mut feed_url, "max-results", "150");
            let re = regex(&self.config.chapter_feed_regex)?;
            self.get_blogger(feed_url.into())
                .await?
                .feed
                .map_or_else(Vec::new, crate::feed::Feed::entries)
                .into_iter()
                .find(|entry| {
                    entry.content().ok().and_then(|c| {
                        re.captures(c)
                            .and_then(|caps| caps.get(1))
                            .map(|m| labels.iter().any(|l| l == m.as_str()))
                    }) == Some(true)
                })
        } else {
            Some(post)
        };
        let Some(series) = series else {
            return Ok(None);
        };
        if series
            .labels()
            .any(|term| self.config.excluded_categories().any(|ex| ex == term))
        {
            return Ok(None);
        }
        let doc = Html::parse_fragment(series.content()?);
        let base = self.base()?;
        let mut details = parse_homo_details(&self.config, &series, &doc, &base)?;
        details.initialized = true;
        Ok(Some(details))
    }

    async fn jen_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != self.base()?.host_str()
            || !regex(POST_PATH_PATTERN)?.is_match(url.path())
        {
            return Ok(None);
        }
        let post = required(self.get_post_by_path(url.path()).await?, "jen post")?;
        let labels: Vec<String> = post.labels().map(str::to_owned).collect();
        let series = if labels.iter().any(|l| l == &self.config.chapter_category) {
            let query_labels = labels
                .iter()
                .filter(|l| *l != &self.config.chapter_category)
                .map(|l| format!("label:\"{l}\""))
                .collect::<Vec<_>>()
                .join(" ");
            let mut feed_url = api_url(&self.config.base_url, "")?;
            push_query(
                &mut feed_url,
                "q",
                &format!("label:\"Series\" {{{query_labels}}}"),
            );
            self.get_blogger(feed_url.into())
                .await?
                .feed
                .map_or_else(Vec::new, crate::feed::Feed::entries)
                .into_iter()
                .find(|entry| {
                    entry.content().is_ok_and(|c| {
                        let frag = Html::parse_fragment(c);
                        first(frag.root_element(), ".chapter_get")
                            .ok()
                            .flatten()
                            .and_then(|el| el.attr("data-labelchapter"))
                            .is_some_and(|label| labels.iter().any(|l| l == label))
                    })
                })
        } else if labels.iter().any(|l| l == "Series") {
            Some(post)
        } else {
            None
        };
        let Some(series) = series else {
            return Ok(None);
        };
        let mut manga = series.manga(&self.config.base_url)?;
        manga.title = manga.title.map(|t| t.trim().to_owned());
        Ok(Some(manga))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url.to_owned()).await?.into_fetched())
    }
}

fn strip_www(host: Option<&str>) -> Option<&str> {
    host.map(|h| h.strip_prefix("www.").unwrap_or(h))
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for ZeistManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        if !self.config.supports_latest {
            return self.latest(page).await;
        }
        let url = self.base()?.to_string();
        let (doc, base) = self.get_doc(url).await?;
        parse_popular(&self.config, &doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = self.latest_updates_url(page)?;
        self.fetch_search_feed(url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            return self.get_mangas_by_url(&url, page).await;
        }
        let start_index = MAX_MANGA_RESULTS * (page - 1) + 1;
        if self.config.has(Quirk::HtmlKeywordSearch) && !query.trim().is_empty() {
            let mut url = Url::parse(&format!("{}/search", self.config.base_url))
                .map_err(|error| SourceError::Other(format!("invalid search url: {error}")))?;
            push_query(&mut url, "q", &category_query(&self.config, query, filters));
            push_query(
                &mut url,
                "max-results",
                &(MAX_MANGA_RESULTS + 1).to_string(),
            );
            push_query(&mut url, "start-index", &start_index.to_string());
            let (doc, base) = self.get_doc(url.into()).await?;
            return parse_html_search(&doc, &base);
        }
        let mut url = api_url(&self.config.base_url, "")?;
        push_query(&mut url, "q", &category_query(&self.config, query, filters));
        push_query(
            &mut url,
            "max-results",
            &(MAX_MANGA_RESULTS + 1).to_string(),
        );
        push_query(&mut url, "start-index", &start_index.to_string());
        self.fetch_search_feed(url).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters(&self.config))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if self.config.has(Quirk::HibonFeed) {
            return self
                .hibon_manga_update(manga, chapters, fetch_details, fetch_chapters)
                .await;
        }
        if self.config.has(Quirk::HomoFeed) {
            return self
                .homo_manga_update(manga, chapters, fetch_chapters)
                .await;
        }
        let cached = manga
            .memo
            .get("feedUrl")
            .and_then(|value| serde_json::from_value::<FeedUrl>(value.clone()).ok())
            .filter(|feed| feed.is_valid(&self.config));
        if let Some(feed_url) = cached
            && self.config.supports_chapter_feed
        {
            let updated_manga = if fetch_details {
                let (doc, base) = self.get_doc(self.manga_url(&manga)).await?;
                let mut details = parse_details(&self.config, &doc, &base)?;
                details.memo = manga.memo;
                details.initialized = true;
                details
            } else {
                let mut kept = manga;
                kept.initialized = true;
                kept
            };
            let updated_chapters = if fetch_chapters {
                self.get_chapter_list(&feed_url.url, Vec::new()).await?
            } else {
                chapters
            };
            return Ok(MangaUpdate {
                manga: updated_manga,
                chapters: updated_chapters,
                related: None,
            });
        }
        let (url, updated_manga, yokai_downloads) = {
            let (doc, base) = self.get_doc(self.manga_url(&manga)).await?;
            let url = chapter_feed_url(
                &self.config,
                &doc,
                manga.title.as_deref().unwrap_or_default(),
            )?;
            let mut updated_manga = parse_details(&self.config, &doc, &base)?;
            let mut memo = Map::new();
            let feed_meta = FeedUrl {
                url: url.clone(),
                old: self.config.use_old_chapter_feed,
                new: self.config.use_new_chapter_feed,
                category: self.config.chapter_category.clone(),
            };
            let encoded = serde_json::to_value(feed_meta)
                .map_err(|error| SourceError::Other(format!("memo encode failed: {error}")))?;
            memo.insert("feedUrl".to_owned(), encoded);
            updated_manga.memo = memo;
            updated_manga.initialized = true;
            let downloads = if fetch_chapters && self.config.has(Quirk::YokaiChapters) {
                extract_yokai_downloads(&doc, &base)?
            } else {
                Vec::new()
            };
            (url, updated_manga, downloads)
        };
        let updated_chapters = if fetch_chapters {
            self.get_chapter_list(&url, yokai_downloads).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|item| self.manga_url(item));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if self.config.has(Quirk::FeedPages) {
            let mut post_url = api_url(&self.config.base_url, "")?;
            push_query(&mut post_url, "path", &chapter.url);
            let post = required(self.get_first_post(post_url).await?, "chapter feed post")?;
            let doc = Html::parse_fragment(post.content()?);
            let base = self.base()?;
            return Ok(select(doc.root_element(), "img[src]")?
                .into_iter()
                .enumerate()
                .map(|(index, img)| Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(abs_url(&base, img, "src")),
                    music_key: None,
                })
                .collect());
        }
        if self.config.has(Quirk::HibonFeed) {
            let post = required(
                self.get_post_by_path(&chapter.url).await?,
                "hibon chapter post",
            )?;
            return parse_hibon_pages(post.content()?, &self.base()?);
        }
        if self.config.has(Quirk::HomoFeed) || self.config.has(Quirk::JenFeed) {
            let post = required(self.get_post_by_path(&chapter.url).await?, "chapter post")?;
            let doc = Html::parse_fragment(post.content()?);
            let base = self.base()?;
            return select(doc.root_element(), "img[src]")?
                .into_iter()
                .enumerate()
                .map(|(index, img)| {
                    Ok(Page {
                        index: i32::try_from(index).unwrap_or(i32::MAX),
                        url: String::new(),
                        image_url: Some(blogger_original_size(&abs_url(&base, img, "src"))?),
                        music_key: None,
                    })
                })
                .collect();
        }
        let (doc, base) = self.get_doc(self.chapter_url(chapter)).await?;
        parse_pages(&self.config, &doc, &base)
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
