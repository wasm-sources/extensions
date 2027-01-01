#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, RwLock};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDateTime, TimeZone};
use ext_common::api::{
    ChapterStats, ContentRating, ExtraInfo, Fetched, Filter, FilterChange, MangaStats, MangaUpdate,
    MangasPage, Page, PrefValue, Preference, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::markdown::html_to_markdown;
use ext_common::metadata::comic_type_language;
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{Element, ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

const BASE: &str = "https://mimihentai.net";
const VIETNAM_OFFSET_SECONDS: i32 = 7 * 60 * 60;
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

static GATE_PASSWORD_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"input\.value = '([^']+)'").ok());
static LIVEWIRE_TOKEN_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"livewire_token = '([^']+)'").ok());
static COUNT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(\d[\d.,]*)\s*(?:([KMB])\b)?").ok());

#[derive(Deserialize)]
struct LivewireComponent {
    fingerprint: Value,
    #[serde(rename = "serverMemo")]
    server_memo: Value,
}

#[derive(Serialize)]
struct LivewireUpdate {
    fingerprint: Value,
    #[serde(rename = "serverMemo")]
    server_memo: Value,
    updates: Vec<Value>,
}

pub struct MiMiHentai {
    info: SourceInfo,
    net: Net,
    base: RwLock<String>,
    rate: ext_common::RateLimit,
    genres: std::sync::Mutex<Option<Vec<(String, String)>>>,
}

fn css(s: &str) -> Result<Selector, SourceError> {
    Selector::parse(s).map_err(|e| SourceError::Other(e.to_string()))
}

fn text(e: ElementRef<'_>) -> String {
    e.text()
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn absolute(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    el.attr(attr)
        .and_then(|s| base.join(s).ok())
        .map_or_default(Into::into)
}

fn image(base: &Url, el: ElementRef<'_>) -> String {
    let data = absolute(base, el, "data-src");
    if data.is_empty() {
        absolute(base, el, "src")
    } else {
        data
    }
}

fn path(base: &Url, el: ElementRef<'_>) -> String {
    el.attr("href")
        .and_then(|s| base.join(s).ok())
        .map_or_default(|u| u.path().to_owned())
}

fn select(name: &str, values: &[&str]) -> Filter {
    Filter::Select {
        name: name.into(),
        values: values.iter().map(|s| (*s).into()).collect(),
        default: 0,
    }
}

fn parse_count(raw: &str) -> Option<i64> {
    let captures = COUNT_RE.as_ref()?.captures(raw)?;
    let number = captures.get(1)?.as_str();
    let suffix = captures.get(2).map(|m| m.as_str().to_ascii_uppercase());
    let multiplier = match suffix.as_deref() {
        Some("K") => 1_000.0,
        Some("M") => 1_000_000.0,
        Some("B") => 1_000_000_000.0,
        _ => {
            let digits: String = number.chars().filter(char::is_ascii_digit).collect();
            return digits.parse::<i64>().ok();
        }
    };
    let scaled = number.replace(',', ".").parse::<f64>().ok()? * multiplier;
    if !scaled.is_finite() {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "count value is finite"
    )]
    Some(scaled.round() as i64)
}

fn parse_datetime(raw: &str) -> i64 {
    let Some(offset) = FixedOffset::east_opt(VIETNAM_OFFSET_SECONDS) else {
        return 0;
    };
    NaiveDateTime::parse_from_str(raw.trim(), "%Y-%m-%d %H:%M:%S")
        .ok()
        .and_then(|dt| offset.from_local_datetime(&dt).single())
        .map_or(0, |dt| dt.timestamp_millis())
}

fn abbr_count(el: ElementRef<'_>) -> Option<i64> {
    el.attr("abbreviation")
        .and_then(|v| v.parse::<i64>().ok())
        .or_else(|| parse_count(&text(el)))
}

fn linked_names(doc: &Html, segment: &str) -> Result<Vec<String>, SourceError> {
    let sel = css(&format!("div.title a[href*='/{segment}/']"))?;
    let mut out = Vec::new();
    for el in doc.select(&sel) {
        let name = text(el);
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    Ok(out)
}

fn extract_gatekeeper(
    response: &ext_common::Response,
) -> Option<(LivewireComponent, String, String)> {
    let ct = response.header("content-type").unwrap_or_default();
    if !ct.to_ascii_lowercase().contains("html") {
        return None;
    }
    let html = response.text();
    if !html.contains("enter-secret") {
        return None;
    }
    let doc = Html::parse_document(&html);
    let form_sel = Selector::parse("form").ok()?;
    let form = doc.select(&form_sel).find(|el| {
        el.attr("wire:initial-data")
            .is_some_and(|v| v.contains("enter-secret"))
    })?;
    let raw_data = form.attr("wire:initial-data")?;
    let component: LivewireComponent = serde_json::from_str(raw_data).ok()?;
    let password = GATE_PASSWORD_RE
        .as_ref()?
        .captures(&html)?
        .get(1)?
        .as_str()
        .to_owned();
    let token = LIVEWIRE_TOKEN_RE
        .as_ref()?
        .captures(&html)?
        .get(1)?
        .as_str()
        .to_owned();
    Some((component, password, token))
}

impl MiMiHentai {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            net,
            base: RwLock::new(BASE.into()),
            rate: ext_common::RateLimit::default(),
            genres: std::sync::Mutex::new(None),
            info: SourceInfo {
                id: 8_070_257_113_818_912_648,
                name: "MiMiHentai".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("MiMiHentai ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }

    fn base(&self) -> String {
        self.base.read().map_or_else(|_| BASE.into(), |s| s.clone())
    }

    fn same_host(&self, url: &Url) -> bool {
        url.has_host() && Url::parse(&self.base()).is_ok_and(|base| base.host() == url.host())
    }

    async fn get(&self, url: &str) -> Result<ext_common::Response, SourceError> {
        let local = Url::parse(url).is_ok_and(|u| self.same_host(&u));
        if local && matches!(self.net, Net::Host(_)) {
            self.rate.wait(14, 60);
        }
        let r = self.net.send(Request::get(url)).await?;
        if local && r.code == 429 {
            return Err(SourceError::Other("Bạn đang request quá nhanh!".into()));
        }
        if local && let Some((component, password, token)) = extract_gatekeeper(&r) {
            let payload = LivewireUpdate {
                fingerprint: component.fingerprint,
                server_memo: component.server_memo,
                updates: vec![
                    json!({
                        "type": "syncInput",
                        "payload": {"id": "password", "name": "password", "value": password}
                    }),
                    json!({
                        "type": "callMethod",
                        "payload": {"id": "submit", "method": "submit", "params": []}
                    }),
                ],
            };
            let body =
                serde_json::to_vec(&payload).map_err(|e| SourceError::Other(e.to_string()))?;
            let submit = Request::post(
                format!("{}/livewire/message/enter-secret", self.base()),
                body,
            )
            .header("Content-Type", "application/json")
            .header("X-CSRF-TOKEN", token)
            .header("X-Livewire", "true")
            .header("X-Requested-With", "XMLHttpRequest");
            let _submitted = self.net.send(submit).await?;
            let retried = self.net.send(Request::get(url)).await?;
            if extract_gatekeeper(&retried).is_some() {
                return Err(SourceError::Other(
                    "Không vượt qua được Gatekeeper, hãy mở WebView".into(),
                ));
            }
            return retried.success();
        }
        r.success()
    }

    async fn doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let r = self.get(&url).await?;
        let base = Url::parse(&r.url).map_err(|e| SourceError::Other(e.to_string()))?;
        Ok((Html::parse_document(&r.text()), base))
    }

    async fn list(&self, url: String, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.doc(url).await?;
        let h = css("h1")?;
        let img = css("img")?;
        let mangas = doc
            .select(&css("a.group")?)
            .filter_map(|a| {
                let title = a.select(&h).next().map(text).filter(|s| !s.is_empty())?;
                Some(SManga {
                    url: path(&base, a),
                    title: Some(title),
                    thumbnail_url: a.select(&img).next().map(|e| image(&base, e)),
                    ..SManga::default()
                })
            })
            .collect();
        let has_next_page = doc
            .select(&css(&format!("a[href*='page={}']", page + 1))?)
            .next()
            .is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    pub async fn related_manga(&self, manga: &SManga) -> Result<Vec<SManga>, SourceError> {
        let (doc, base) = self.doc(format!("{}{}", self.base(), manga.url)).await?;
        let Some(container) = doc
            .select(&css("h2")?)
            .find(|e| text(*e) == "Có thể bạn thích")
            .and_then(|e| e.parent())
            .and_then(ElementRef::wrap)
            .and_then(|e| e.next_siblings().find_map(ElementRef::wrap))
        else {
            return Ok(Vec::new());
        };
        let links = css("a.group[href*='/truyen/']")?;
        let titles = css("h1")?;
        let images = css("img")?;
        let mut result: Vec<SManga> = Vec::new();
        for card in container.select(&css("li:not(.glide__slide--clone)")?) {
            if let Some(link) = card.select(&links).next()
                && let Some(title) = link
                    .select(&titles)
                    .next()
                    .map(text)
                    .filter(|s| !s.is_empty())
            {
                let url = path(&base, link);
                if !result.iter().any(|m| m.url == url) {
                    result.push(SManga {
                        url,
                        title: Some(title),
                        thumbnail_url: link.select(&images).next().map(|e| image(&base, e)),
                        ..SManga::default()
                    });
                }
            }
        }
        Ok(result)
    }
}

fn parse_extra_info(doc: &Html) -> Result<Vec<ExtraInfo>, SourceError> {
    let mut extra_info = Vec::new();
    let teams = linked_names(doc, "nhom-dich")?;
    if !teams.is_empty() {
        extra_info.push(ExtraInfo {
            label: "Nhóm dịch".to_owned(),
            value: teams.join(", "),
        });
    }
    let characters = linked_names(doc, "nhan-vat")?;
    if !characters.is_empty() {
        extra_info.push(ExtraInfo {
            label: "Nhân vật".to_owned(),
            value: characters.join(", "),
        });
    }
    if let Some(count) = doc
        .select(&css("h1")?)
        .find(|h| text(*h).contains("Danh sách chapter"))
        .and_then(|h| h.next_sibling_element())
        .and_then(|el| {
            let t = text(el);
            t.split(' ')
                .next()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
    {
        extra_info.push(ExtraInfo {
            label: "Số chương".to_owned(),
            value: count,
        });
    }
    Ok(extra_info)
}

fn parse_details(doc: &Html, base: &Url, url: &str) -> Result<SManga, SourceError> {
    let title = doc
        .select(&css("div.title p")?)
        .next()
        .map(text)
        .ok_or_else(|| SourceError::Other("title not found".into()))?;
    let body = doc.select(&css("body")?).next().map_or_default(text);
    let mut genres = Vec::new();
    for el in doc.select(&css("a[href*='/the-loai/']")?) {
        let name = text(el);
        if !name.is_empty() && !genres.contains(&name) {
            genres.push(name);
        }
    }
    let alt_titles = doc
        .select(&css("div.title > div[title]")?)
        .next()
        .map_or_default(|el| {
            let mut out = Vec::new();
            for part in text(el).split(" | ") {
                let trimmed = part.trim();
                if !trimmed.is_empty()
                    && !trimmed.eq_ignore_ascii_case(&title)
                    && !out.iter().any(|existing: &String| existing == trimmed)
                {
                    out.push(trimmed.to_owned());
                }
            }
            out
        });
    let views = doc
        .select(&css("[style*=buttons] .abbreviation-number")?)
        .next()
        .and_then(abbr_count);
    let span_xl = css("span.text-xl")?;
    let followers = doc
        .select(&css("button")?)
        .find(|b| b.attr("wire:click") == Some("toggleFavorite"))
        .and_then(|b| b.select(&span_xl).next())
        .and_then(|el| parse_count(&text(el)));
    let description = doc
        .select(&css("[style*=synopsis] .md-md-container")?)
        .next()
        .map(|el| html_to_markdown(&el.inner_html(), base.as_str(), false))
        .filter(|s| !s.trim().is_empty());
    let extra_info = parse_extra_info(doc)?;
    Ok(SManga {
        url: url.to_owned(),
        title: Some(title),
        alt_titles,
        thumbnail_url: doc
            .select(&css("img.rounded.shadow-md.w-full")?)
            .next()
            .map(|e| image(base, e)),
        author: doc.select(&css("a[href*='/tac-gia/']")?).next().map(text),
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        original_language: genres
            .iter()
            .find_map(|g| comic_type_language(g))
            .map(str::to_owned),
        genres,
        content_rating: Some(ContentRating::Adults),
        stats: MangaStats {
            views,
            likes: None,
            followers,
        },
        description,
        extra_info,
        status: if body.contains("Đã hoàn thành") {
            2
        } else {
            i32::from(body.contains("Đang tiến hành"))
        },
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapters(
    doc: &Html,
    base: &Url,
    scanlators: &[String],
) -> Result<Vec<SChapter>, SourceError> {
    let h = css("h1")?;
    let time = css("span.timeago")?;
    let abbr = css(".abbreviation-number")?;
    let scanlator = (!scanlators.is_empty()).then(|| scanlators.join(", "));
    Ok(doc
        .select(&css("div.chapter-list a")?)
        .map(|a| {
            let date_upload = a
                .parent()
                .and_then(ElementRef::wrap)
                .and_then(|p| p.select(&time).next())
                .and_then(|t| t.attr("datetime"))
                .map_or(0, parse_datetime);
            let views = a
                .parent()
                .and_then(|p| p.parent())
                .and_then(ElementRef::wrap)
                .and_then(|gp| gp.select(&abbr).next())
                .and_then(abbr_count);
            SChapter {
                url: path(base, a),
                name: a
                    .select(&h)
                    .next()
                    .map(text)
                    .or_else(|| a.attr("title").filter(|s| !s.is_empty()).map(str::to_owned))
                    .unwrap_or_else(|| text(a)),
                scanlator: scanlator.clone(),
                scanlators: scanlators.to_vec(),
                date_upload,
                stats: ChapterStats { views, likes: None },
                ..SChapter::default()
            }
        })
        .collect())
}

#[async_trait]
impl Source for MiMiHentai {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let base = self.base();
        Ok(vec![Preference::EditTextPreference {
            key: Some("overrideBaseUrl".into()),
            title: Some("Tên miền tự chọn".into()),
            summary: Some(base.clone()),
            visible: true,
            enabled: true,
            current_value: Some(base),
            default: Some(BASE.into()),
            dialog_title: Some("Tên miền tự chọn".into()),
            dialog_message: Some("Bỏ trống để sử dụng giá trị mặc định".into()),
            text: None,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(s) = value
            && let Ok(mut base) = self.base.write()
        {
            let next = if s.trim().is_empty() {
                BASE.into()
            } else {
                s.trim().trim_end_matches('/').to_owned()
            };
            let url = Url::parse(&next).map_err(|e| SourceError::Other(e.to_string()))?;
            if !matches!(url.scheme(), "http" | "https") || !url.has_host() {
                return Err(SourceError::Other("Invalid base URL".into()));
            }
            if *base != next {
                *base = next;
                if let Ok(mut genres) = self.genres.lock() {
                    *genres = None;
                }
            }
        }
        self.preferences().await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let genres = self.genres.lock().ok().and_then(|g| g.clone());
        let mut filters = vec![
            select("Sắp xếp", &["Mới cập nhật", "Xem nhiều", "A-Z"]),
            select("Trạng thái", &["Tất cả", "Đang tiến hành", "Đã hoàn thành"]),
        ];
        if let Some(genres) = genres {
            if !genres.is_empty() {
                filters.push(Filter::Group {
                    name: "Thể loại".into(),
                    filters: genres
                        .into_iter()
                        .map(|(name, _)| Filter::CheckBox {
                            name,
                            default: false,
                        })
                        .collect(),
                });
            }
        } else {
            if let Ok((doc, _)) = self.doc(format!("{}/tim-kiem", self.base())).await {
                let mut genres = Vec::new();
                for label in doc.select(&css("label")?) {
                    if let Some(id) = label
                        .attr("@click")
                        .and_then(|s| s.strip_prefix("toggleGenre('"))
                        .and_then(|s| s.strip_suffix("')"))
                        .filter(|id| !id.is_empty() && !id.contains('\''))
                    {
                        let name = text(label);
                        if !name.is_empty() && !genres.iter().any(|(_, existing)| existing == id) {
                            genres.push((name, id.to_owned()));
                        }
                    }
                }
                if let Ok(mut cache) = self.genres.lock() {
                    *cache = Some(genres);
                }
            }
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: "Tap 'Reset' to load filters".into(),
            });
        }
        Ok(filters)
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(
            format!("{}/danh-sach?sort=-views&page={page}", self.base()),
            page,
        )
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(format!("{}/danh-sach?page={page}", self.base()), page)
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && self.same_host(&url)
        {
            let parts: Vec<_> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
            if parts.len() >= 2 && *parts.first().ok_or(SourceError::NotFound)? == "truyen" {
                let m = SManga {
                    url: format!("/truyen/{}", *parts.get(1).ok_or(SourceError::NotFound)?),
                    ..SManga::default()
                };
                let result = self.manga_update(m, vec![], true, false).await?;
                return Ok(MangasPage {
                    mangas: vec![result.manga],
                    has_next_page: false,
                });
            }
        }
        if filters
            .iter()
            .any(|f| f.position == 2 && f.group_change.is_some())
            && self.genres.lock().is_ok_and(|cache| cache.is_none())
        {
            self.filters().await?;
        }
        let mut url = Url::parse(&format!("{}/tim-kiem", self.base()))
            .map_err(|e| SourceError::Other(e.to_string()))?;
        {
            let mut q = url.query_pairs_mut();
            if !query.trim().is_empty() {
                q.append_pair("keyword", query);
            }
            q.append_pair("page", &page.to_string());
            let selected = |position| {
                filters
                    .iter()
                    .find(|f| f.position == position)
                    .and_then(|f| f.select_state)
                    .and_then(|i| usize::try_from(i).ok())
                    .unwrap_or_default()
            };
            q.append_pair(
                "sort",
                ["-updated_at", "-views", "name"]
                    .get(selected(0))
                    .unwrap_or(&"-updated_at"),
            );
            if let Some(status) = ["", "1", "2"].get(selected(1)).filter(|s| !s.is_empty()) {
                q.append_pair("filter[status]", status);
            }
            if let Ok(cache) = self.genres.lock()
                && let Some(genres) = cache.as_ref()
            {
                let ids = genres
                    .iter()
                    .enumerate()
                    .filter_map(|(i, (_, id))| {
                        let change = filters
                            .iter()
                            .filter(|f| f.position == 2)
                            .filter_map(|f| f.group_change.as_ref())
                            .find(|c| usize::try_from(c.position) == Ok(i))?;
                        (change.check_box_state == Some(true)).then_some(id.as_str())
                    })
                    .collect::<Vec<_>>();
                if !ids.is_empty() {
                    q.append_pair("filter[accept_genres]", &ids.join(","));
                }
            }
        }
        self.list(url.to_string(), page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _fetch: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.doc(format!("{}{}", self.base(), manga.url)).await?;
        let teams = linked_names(&doc, "nhom-dich")?;
        let updated = parse_details(&doc, &base, &manga.url)?;
        let chapters = parse_chapters(&doc, &base, &teams)?;
        Ok(MangaUpdate {
            manga: updated,
            chapters,
            related: None,
        })
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.doc(format!("{}{}", self.base(), chapter.url)).await?;
        Ok((0..)
            .zip(doc.select(&css("img.lazy")?))
            .map(|(index, e)| Page {
                index,
                url: String::new(),
                image_url: Some(image(&base, e)),
                music_key: None,
            })
            .collect())
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.base();
        Ok((
            manga.map(|m| format!("{base}{}", m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{base}{}", c.url)))
                .collect(),
        ))
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".into()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<tokio::sync::mpsc::Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.get(&self.image_url(page).await?).await?.into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url).await?.into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vietnam_datetime() {
        assert_eq!(parse_datetime("2025-12-23 00:00:00"), 1_766_422_800_000);
        assert_eq!(parse_datetime("invalid"), 0);
    }

    #[test]
    fn parses_counts() {
        assert_eq!(parse_count("1.5K"), Some(1_500));
        assert_eq!(parse_count("12,345"), Some(12_345));
    }
}
