mod genres;
use ext_common::nextjs;
#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::{Html, Selector};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::mpsc::Sender;

const BASE: &str = "https://silentquill.net";
pub struct SilentQuill {
    info: SourceInfo,
    net: Net,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
}
impl SilentQuill {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            info: SourceInfo {
                id: 3_696_994_059_835_859_589,
                name: "SilentQuill".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("SilentQuill ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
            net,
            now,
        }
    }
    async fn get(&self, url: &str, rsc: bool) -> Result<Response, SourceError> {
        let req = Request::get(url);
        self.net
            .send(if rsc {
                req.header("Rsc", "1")
                    .header("X-Requested-With", "XMLHttpRequest")
            } else {
                req
            })
            .await?
            .success()
    }
    async fn list(&self, url: &str, page: i32, popular: bool) -> Result<MangasPage, SourceError> {
        let response = self.get(url, true).await?;
        let container: Option<Value> = extract(
            &response,
            if popular {
                popular_container
            } else {
                search_container
            },
        )?;
        let Some(container) = container else {
            return Ok(MangasPage::default());
        };
        let grid = if popular {
            Some(&container)
        } else {
            find(&container, &|v| {
                v["className"]
                    .as_str()
                    .is_some_and(|s| s.contains("grid-cols"))
            })
        };
        let mangas = grid
            .and_then(|v| v["children"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|card| {
                let img = find(card, &|v| v["src"].is_string() && v["alt"].is_string())?;
                let href = find(card, &|v| v["href"].is_string())?["href"].as_str()?;
                let path = url::Url::parse(&format!("{BASE}{href}")).ok()?;
                Some(SManga {
                    url: path.path_segments()?.nth(1)?.to_owned(),
                    title: img["alt"].as_str().map(str::to_owned),
                    thumbnail_url: Some(format!("{BASE}{}", img["src"].as_str()?)),
                    ..SManga::default()
                })
            })
            .collect();
        let next = format!("page={}", page + 1);
        Ok(MangasPage {
            mangas,
            has_next_page: !popular
                && find(&container, &|v| {
                    v["href"].as_str().is_some_and(|s| s.contains(&next))
                })
                .is_some(),
        })
    }
}
fn find<'a>(v: &'a Value, predicate: &dyn Fn(&Value) -> bool) -> Option<&'a Value> {
    if v.is_object() && predicate(v) {
        return Some(v);
    }
    match v {
        Value::Object(m) => m.values().find_map(|x| find(x, predicate)),
        Value::Array(a) => a.iter().find_map(|x| find(x, predicate)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}
fn popular_container(v: &Value) -> bool {
    v["className"]
        .as_str()
        .is_some_and(|s| s.contains("grid-cols-4"))
        && find(v, &|x| x["href"].is_string()).is_some()
}
fn search_container(v: &Value) -> bool {
    v.is_object() && find(v, &|x| x["src"].is_string() && x["alt"].is_string()).is_some()
}
fn extract(
    response: &Response,
    predicate: fn(&Value) -> bool,
) -> Result<Option<Value>, SourceError> {
    nextjs::extract_optional(
        response.header("content-type").unwrap_or_default(),
        &response.body,
        predicate,
    )
}
fn selected<'a>(filters: &[FilterChange], pos: i32, options: &'a [(&str, &'a str)]) -> &'a str {
    let index = filters
        .iter()
        .find(|f| f.position == pos)
        .and_then(|f| f.select_state)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(0);
    options.get(index).map_or("", |x| x.1)
}
fn select(doc: &Html, selector: &str) -> Vec<String> {
    Selector::parse(selector).ok().map_or_else(Vec::new, |s| {
        doc.select(&s)
            .map(|e| {
                e.text()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect()
    })
}
fn chapter_url(c: &SChapter) -> String {
    format!(
        "{BASE}/series/{}/{}/",
        c.memo
            .get("mangaSlug")
            .unwrap_or(&serde_json::Value::Null)
            .as_str()
            .unwrap_or_default(),
        c.memo
            .get("slug")
            .unwrap_or(&serde_json::Value::Null)
            .as_str()
            .unwrap_or_default()
    )
}
fn chapter(v: &Value, manga: &str, now: i64) -> SChapter {
    let no = v["chapter_no"].as_str().unwrap_or_default();
    let number = no
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect::<String>()
        .parse()
        .unwrap_or(-1.0);
    let words: Vec<_> = v["time_ago"]
        .as_str()
        .unwrap_or_default()
        .split_whitespace()
        .collect();
    let amount = words
        .first()
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let date = chrono::DateTime::from_timestamp_millis(now)
        .and_then(
            |d| match words.get(1).copied().unwrap_or("").trim_end_matches('s') {
                "minute" => d.checked_sub_signed(chrono::Duration::minutes(amount)),
                "hour" => d.checked_sub_signed(chrono::Duration::hours(amount)),
                "day" => d.checked_sub_signed(chrono::Duration::days(amount)),
                "week" => d.checked_sub_signed(chrono::Duration::weeks(amount)),
                "month" => d.checked_sub_months(chrono::Months::new(u32::try_from(amount).ok()?)),
                "year" => d.checked_sub_months(chrono::Months::new(
                    u32::try_from(amount.checked_mul(12)?).ok()?,
                )),
                _ => None,
            },
        )
        .map_or(0, |d| d.timestamp_millis());
    SChapter {
        url: v["id"].to_string(),
        name: format!("Chapter {no}"),
        chapter_number: number,
        date_upload: date,
        memo: json!({"slug": v["slug"], "mangaSlug": manga})
            .as_object()
            .cloned()
            .unwrap_or_default(),
        ..SChapter::default()
    }
}
#[async_trait]
impl Source for SilentQuill {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok([("Status", genres::STATUSES), ("Genres", genres::GENRES)]
            .into_iter()
            .map(|(name, values)| Filter::Select {
                name: name.into(),
                values: values.iter().map(|v| v.0.into()).collect(),
                default: 0,
            })
            .collect())
    }
    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }
    async fn set_preference(&self, _: usize, _: PrefValue) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }
    async fn popular(&self, _: i32) -> Result<MangasPage, SourceError> {
        self.list(&format!("{BASE}/"), 1, true).await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search(page, "", &[]).await
    }
    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = url::Url::parse(&format!("{BASE}/search/"))
            .map_err(|e| SourceError::Other(e.to_string()))?;
        {
            let mut q = url.query_pairs_mut();
            let status = selected(filters, 0, genres::STATUSES);
            let genre = selected(filters, 1, genres::GENRES);
            if !status.is_empty() {
                q.append_pair("status", status);
            }
            if !genre.is_empty() {
                q.append_pair("genre", genre);
            }
            q.append_pair("q", query)
                .append_pair("page", &page.to_string());
        }
        self.list(url.as_str(), page, false).await
    }
    async fn manga_update(
        &self,
        manga: SManga,
        _: Vec<SChapter>,
        _: bool,
        _: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .get(&format!("{BASE}/series/{}/", manga.url), false)
            .await?;
        let doc = Html::parse_document(&String::from_utf8_lossy(&response.body));
        let title = select(&doc, "h1")
            .into_iter()
            .next()
            .ok_or_else(nextjs::missing_payload)?;
        let author = select(&doc, "p.mt-2.text-sm.text-ink-dim")
            .into_iter()
            .next();
        let mut parts = author
            .as_deref()
            .unwrap_or_default()
            .splitn(2, " · art by ");
        let a = parts.next().filter(|s| !s.is_empty()).map(str::to_owned);
        let artist = parts.next().filter(|s| !s.is_empty()).map(str::to_owned);
        let state = select(&doc, "dt + dd");
        let status = match state.first().map(|s| s.to_lowercase()).as_deref() {
            Some("ongoing") => 1,
            Some("completed") => 2,
            _ => 0,
        };
        let thumbnail = Selector::parse("main img[src^='/img/']")
            .ok()
            .and_then(|s| {
                doc.select(&s)
                    .next()
                    .and_then(|e| e.value().attr("src"))
                    .map(|s| format!("{BASE}{s}"))
            });
        let genres = select(&doc, "a[href^='/search/?genre=']");
        let details = SManga {
            title: Some(title),
            author: a,
            artist,
            description: select(&doc, "div.reader-content").into_iter().next(),
            genre: (!genres.is_empty()).then(|| genres.join(", ")),
            status,
            thumbnail_url: thumbnail,
            initialized: true,
            ..SManga::default()
        };
        let data = extract(&response, |v| {
            v.as_array().is_some_and(|a| {
                !a.is_empty()
                    && a.iter()
                        .all(|x| x.get("chapter_no").is_some() && x.get("time_ago").is_some())
            })
        })?;
        let mut chapters: Vec<_> = data
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|v| chapter(v, &manga.url, (self.now)()))
            .collect();
        chapters.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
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
            manga.map(|m| format!("{BASE}/series/{}/", m.url)),
            chapters.iter().map(|c| Some(chapter_url(c))).collect(),
        ))
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self.get(&chapter_url(chapter), true).await?;
        let data = extract(&response, |v| v["pages"].is_array())?;
        Ok(data
            .as_ref()
            .and_then(|v| v["pages"].as_array())
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(i, v)| {
                Some(Page {
                    index: i32::try_from(i).ok()?,
                    url: String::new(),
                    image_url: Some(format!("{BASE}{}", v["url"].as_str()?)),
                    music_key: None,
                })
            })
            .collect())
    }
    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".into()))
    }
    async fn fetch_image(
        &self,
        page: &Page,
        _: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        Ok(self
            .get(&self.image_url(page).await?, false)
            .await?
            .into_fetched())
    }
    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url, false).await?.into_fetched())
    }
}
