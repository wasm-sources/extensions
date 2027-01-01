#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::{Net, RateLimit, Request, Response};
use scraper::{ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://rncalation.online";
const SOURCE_ID: i64 = 2_973_017_642_163_731_007;
const PEEK_BYTES: usize = 4096;
const RATE_PERMITS: usize = 2;
const RATE_WINDOW_SECS: u64 = 1;
const SHOW_LOCKED_PREF: &str = "show_locked_chapters";
const FILTER_HINT_ES: &str = "Pulse 'Restablecer' para cargar los filtros";

const LOCKED_CHAPTERS_ES: &str = "Todos los capítulos están bloqueados: activa \"Mostrar capítulos bloqueados\" en los ajustes de la fuente";
const LOCKED_READER_ES: &str = "Capítulo bloqueado: desbloquéalo con el anuncio en WebView";
const SORT_LABELS: &[&str] = &["Más visto", "Actualizado", "Mejor valorado", "A-Z"];
const SORT_VALUES: &[&str; 4] = &["views", "updated", "rating", "title"];
const TYPE_OPTIONS: &[&str] = &["Manga", "Manhwa", "Manhua", "Doujinshi", "Other"];
const STATUS_OPTIONS: &[&str] = &["Ongoing", "Completed", "Hiatus", "Cancelled"];
const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

pub struct Rncalation {
    info: SourceInfo,
    net: Net,
    rate: RateLimit,
    show_locked: Mutex<bool>,
    genres: Mutex<Option<Vec<String>>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CutyStartRequest {
    chapter_id: i64,
}

#[derive(Deserialize)]
struct CutyStartResponse {
    hash: Option<String>,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(sel) = Selector::parse("base[href]")
        && let Some(el) = doc.select(&sel).next()
        && let Some(href) = el.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn encoded_path(raw: &str) -> String {
    Url::parse(raw).map_or_else(|_| raw.to_owned(), |parsed| parsed.path().to_owned())
}

fn encode_component(raw: &str) -> String {
    url::form_urlencoded::byte_serialize(raw.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

fn encode_query(pairs: &[(&str, String)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| format!("{}={}", encode_component(key), encode_component(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn query_value(raw: &str, key: &str) -> Option<String> {
    Url::parse(raw)
        .ok()?
        .query_pairs()
        .find(|(name, _)| name.as_ref() == key)
        .map(|(_, value)| value.into_owned())
}

fn locked_chapter_url(manga_url: &str, chapter_id: &str) -> String {
    format!(
        "{}?{}",
        manga_url.trim_end_matches('/'),
        encode_query(&[("chapter", chapter_id.to_owned())])
    )
}

fn parse_instant(raw: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|parsed| parsed.timestamp_millis())
}

fn rating_value(text: &str) -> Option<f64> {
    let inner = text
        .strip_prefix('(')
        .and_then(|rest| rest.strip_suffix(')'))
        .unwrap_or(text);
    inner.parse::<f64>().ok().filter(|value| value.is_finite())
}

fn rating_stars(rating: f64) -> String {
    let halves = (0..=10_u8)
        .find(|step| f64::from(*step) >= rating - 0.5)
        .unwrap_or(10);
    let full = usize::from(halves / 2);
    let half = usize::from(halves % 2);
    let empty = 5 - usize::from(halves.div_ceil(2));
    format!(
        "{}{}{}",
        "★".repeat(full),
        "✬".repeat(half),
        "☆".repeat(empty)
    )
}

fn rating_text(rating: f64) -> String {
    let number = format!("{rating:.2}");
    let trimmed = number.trim_end_matches('0').trim_end_matches('.');
    format!("{} {trimmed}", rating_stars(rating))
}

fn parse_status(text: Option<&str>) -> i32 {
    let Some(lowered) = text.map(str::to_lowercase) else {
        return STATUS_UNKNOWN;
    };
    if lowered.contains("emisión") || lowered.contains("curso") {
        STATUS_ONGOING
    } else if lowered.contains("completado") || lowered.contains("finalizado") {
        STATUS_COMPLETED
    } else if lowered.contains("pausa") {
        STATUS_ON_HIATUS
    } else if lowered.contains("cancelado") {
        STATUS_CANCELLED
    } else {
        STATUS_UNKNOWN
    }
}

fn peek_text(body: &[u8]) -> String {
    let end = body.len().min(PEEK_BYTES);
    String::from_utf8_lossy(body.get(..end).unwrap_or(body)).into_owned()
}

fn first_match<'a>(root: ElementRef<'a>, sel: &Selector) -> Option<ElementRef<'a>> {
    if sel.matches(&root) {
        return Some(root);
    }
    root.select(sel).next()
}

fn closest<'a>(row: ElementRef<'a>, sel: &Selector) -> Option<ElementRef<'a>> {
    std::iter::once(row)
        .chain(row.ancestors().filter_map(ElementRef::wrap))
        .find(|el| sel.matches(el))
}

impl Rncalation {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Rncalation".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Rncalation ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            rate: RateLimit::default(),
            show_locked: Mutex::new(false),
            genres: Mutex::new(None),
        }
    }

    fn throttle(&self) {
        self.rate.wait(RATE_PERMITS, RATE_WINDOW_SECS);
    }

    async fn send(&self, url: String) -> Result<Response, SourceError> {
        self.throttle();
        let response = self.net.send(Request::get(url.clone())).await?;
        let shielded = response
            .header("set-cookie")
            .is_some_and(|cookie| cookie.starts_with("mv_ck="))
            && peek_text(&response.body).contains("mv-verifying");
        if shielded {
            return self.net.send(Request::get(url)).await;
        }
        Ok(response)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.send(url).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_listing(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        parse_listing(&doc, &base)
    }

    async fn library(
        &self,
        page: i32,
        query: &str,
        sort: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut pairs: Vec<(&str, String)> = Vec::new();
        if !query.is_empty() {
            pairs.push(("q", query.to_owned()));
        }
        if let Some(kind) = option_at(selected_state(filters, 1), TYPE_OPTIONS) {
            pairs.push(("type", kind));
        }
        if let Some(status) = option_at(selected_state(filters, 2), STATUS_OPTIONS) {
            pairs.push(("status", status));
        }
        if let Some(genre) = self.genre_at(selected_state(filters, 3)) {
            pairs.push(("genre", genre));
        }
        pairs.push(("sort", sort.to_owned()));
        if page > 1 {
            pairs.push(("page", page.to_string()));
        }
        self.fetch_listing(format!("{BASE_URL}/library?{}", encode_query(&pairs)))
            .await
    }

    fn cached_genres(&self) -> Option<Vec<String>> {
        self.genres
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn genre_at(&self, state: usize) -> Option<String> {
        let index = state.checked_sub(1)?;
        self.cached_genres()?.get(index).cloned()
    }

    async fn load_genres(&self) -> Result<(), SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}/library")).await?;
        let links = selector("a[href*='genre=']")?;
        let mut genres: Vec<String> = Vec::new();
        for link in doc.select(&links) {
            let Some(genre) = query_value(&abs_url(&base, link, "href"), "genre") else {
                continue;
            };
            if !genres.contains(&genre) {
                genres.push(genre);
            }
        }
        *self.genres.lock().unwrap_or_else(PoisonError::into_inner) = Some(genres);
        Ok(())
    }

    async fn reader_url(&self, chapter_url: &str) -> Result<String, SourceError> {
        let parsed =
            Url::parse(chapter_url).map_err(|error| SourceError::Other(error.to_string()))?;
        let Some((_, chapter_id)) = parsed
            .query_pairs()
            .find(|(key, _)| key.as_ref() == "chapter")
        else {
            return Ok(chapter_url.to_owned());
        };
        let chapter_id: i64 = chapter_id
            .parse()
            .map_err(|_error| SourceError::Other("invalid chapter id".to_owned()))?;
        let body = serde_json::to_vec(&CutyStartRequest { chapter_id })
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let request = Request::post(format!("{BASE_URL}/api/chapters/cuty/start"), body)
            .header("Content-Type", "application/json")
            .header("Referer", chapter_url);
        self.throttle();
        let response = self.net.send(request).await?.success()?;
        let started: CutyStartResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let hash = started
            .hash
            .ok_or_else(|| SourceError::Other(LOCKED_READER_ES.to_owned()))?;
        Ok(format!("{BASE_URL}/leer/{hash}"))
    }

    fn show_locked(&self) -> bool {
        *self
            .show_locked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    async fn fetch_chapters(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let show_locked = self.show_locked();
        let manga_path = manga.url.trim_end_matches('/');
        let mut all = Vec::new();
        let mut hidden_locked = false;
        let mut page: i64 = 1;
        loop {
            let response = self
                .send(format!("{BASE_URL}{manga_path}/chapters?page={page}"))
                .await?
                .success()?;
            let doc = Html::parse_document(&response.text());
            let base = base_url(&doc, &response.url)?;
            let current = header_number(&response, "x-page");
            let total = header_number(&response, "x-pages");
            hidden_locked |= collect_chapters(&doc, &base, &manga.url, show_locked, &mut all)?;
            let (Some(current), Some(total)) = (current, total) else {
                break;
            };
            page += 1;
            if current >= total {
                break;
            }
        }
        if all.is_empty() && hidden_locked {
            return Err(SourceError::Other(LOCKED_CHAPTERS_ES.to_owned()));
        }
        Ok(all)
    }
}

fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let images = selector("img.page-img, .page-wrap img")?;
    Ok(doc
        .select(&images)
        .enumerate()
        .map(|(index, element)| {
            let source = abs_url(base, element, "data-src");
            Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(if source.is_empty() {
                    abs_url(base, element, "src")
                } else {
                    source
                }),
                music_key: None,
            }
        })
        .collect())
}

fn reader_request(
    doc: &Html,
    base: &Url,
    chapter_url: &str,
) -> Result<Option<Request>, SourceError> {
    let Some(form) = doc.select(&selector("form#rk_redirect")?).next() else {
        return Ok(None);
    };
    let action = base
        .join(form.attr("action").unwrap_or_default())
        .map_err(|e| SourceError::Other(e.to_string()))?;
    if !matches!(action.scheme(), "http" | "https") {
        return Err(SourceError::Other("Invalid reader URL".into()));
    }
    let mut body = url::form_urlencoded::Serializer::new(String::new());
    for input in form.select(&selector("input[name]")?) {
        body.append_pair(
            input.attr("name").unwrap_or_default(),
            input.attr("value").unwrap_or_default(),
        );
    }
    Ok(Some(
        Request::post(action.as_str(), body.finish().into_bytes())
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Referer", chapter_url),
    ))
}

fn parse_listing(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cards = selector(".lib-grid a.comic-card")?;
    let badge = selector("span.absolute.top-2.left-2")?;
    let title_sel = selector("p.leading-snug")?;
    let img_sel = selector("img")?;
    let mut mangas = Vec::new();
    for card in doc.select(&cards) {
        let kind = card.select(&badge).next().map(jsoup_text);
        if kind.is_some_and(|kind| kind.to_lowercase().contains("novel")) {
            continue;
        }
        let title = card
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("Missing p.leading-snug".to_owned()))?;
        mangas.push(SManga {
            url: encoded_path(&abs_url(base, card, "href")),
            title: Some(jsoup_text(title)),
            thumbnail_url: card
                .select(&img_sel)
                .next()
                .map(|img| abs_url(base, img, "src")),
            ..SManga::default()
        });
    }
    let has_next_page = doc
        .select(&selector("nav.lib-pagination > a:last-child")?)
        .next()
        .is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn info_rows(doc: &Html) -> Result<HashMap<String, Option<String>>, SourceError> {
    let rows = selector(".flex.items-baseline.justify-between.gap-2")?;
    let mut info = HashMap::new();
    for row in doc.select(&rows) {
        let mut children = row.children().filter_map(ElementRef::wrap);
        let Some(label) = children.next() else {
            continue;
        };
        info.insert(jsoup_text(label), children.next().map(jsoup_text));
    }
    Ok(info)
}

fn parse_details(doc: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
    let title_sel = selector("div.comic-page-wrap h1")?;
    let thumb_sel = selector("div.comic-page-wrap img[fetchpriority=high]")?;
    let rating_sel = selector("#global-rating-badge")?;
    let summary_sel = selector("#comic-description")?;
    let badge_sel = selector("span.inline-flex.items-center.rounded")?;
    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let info = info_rows(doc)?;
    let status_text = info.get("Estado").cloned().flatten();

    let mut details = manga.clone();
    let mut md = MarkdownDescription::default();
    if let Some(rating) = doc
        .select(&rating_sel)
        .next()
        .and_then(|badge| rating_value(&jsoup_text(badge)))
    {
        details.rating = ext_common::metadata::rating_from_scale(rating, 10.0, None);
        md.info(&rating_text(rating));
    }
    if let Some(summary) = doc.select(&summary_sel).next() {
        md.description_html(&summary.inner_html(), base.as_str(), false);
    }

    let mut genres: Vec<String> = doc
        .select(&badge_sel)
        .map(jsoup_text)
        .filter(|text| status_text.as_deref() != Some(text.as_str()))
        .collect();
    if let Some(list) = info.get("Géneros").cloned().flatten() {
        genres.extend(list.split(',').map(|genre| genre.trim().to_owned()));
    }

    details.title = Some(title);
    details.thumbnail_url = doc
        .select(&thumb_sel)
        .next()
        .map(|img| abs_url(base, img, "src"));
    details.status = parse_status(status_text.as_deref());
    details.author = info.get("Autor").cloned().flatten();
    details.artist = info.get("Arte").cloned().flatten();
    details.description = md.build();
    details.genre = Some(genres.join(", "));
    Ok(details)
}

fn collect_chapters(
    doc: &Html,
    base: &Url,
    manga_url: &str,
    show_locked: bool,
    out: &mut Vec<SChapter>,
) -> Result<bool, SourceError> {
    let rows = selector("a[data-chapter-id], button[data-chapter-id][data-cuty-unlock='1']")?;
    let version_sel = selector("[data-chgroup-version-row]")?;
    let group_sel = selector("[data-cl-group]")?;
    let date_sel = selector("[data-ts]")?;
    let mut hidden = false;
    for row in doc.select(&rows) {
        let locked = row.value().name() == "button";
        if locked && !show_locked {
            hidden = true;
            continue;
        }
        let label = row
            .attr("data-chapter-label")
            .ok_or_else(|| SourceError::Other("missing data-chapter-label".to_owned()))?;
        let version_row = closest(row, &version_sel);
        let container = version_row.unwrap_or(row);
        let url = if locked {
            locked_chapter_url(manga_url, row.attr("data-chapter-id").unwrap_or_default())
        } else {
            encoded_path(&abs_url(base, row, "href"))
        };
        out.push(SChapter {
            url,
            name: label.to_owned(),
            content_access: if locked {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            number: row
                .attr("data-chapter-num")
                .and_then(|s| s.parse().ok())
                .map(ext_common::metadata::chapter_number_string),
            chapter_number: row
                .attr("data-chapter-num")
                .and_then(|value| value.parse::<f32>().ok())
                .unwrap_or(-1.0),
            scanlator: version_row
                .and_then(|version| first_match(version, &group_sel))
                .map(jsoup_text),
            date_upload: first_match(container, &date_sel)
                .and_then(|el| el.attr("data-ts"))
                .and_then(parse_instant)
                .unwrap_or(0),
            ..SChapter::default()
        });
    }
    Ok(hidden)
}

fn header_number(response: &Response, header: &str) -> Option<i64> {
    response
        .header(header)
        .and_then(|value| value.trim().parse::<i64>().ok())
}

#[async_trait]
impl Source for Rncalation {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut out = vec![
            Filter::Select {
                name: "Ordenar por".to_owned(),
                values: SORT_LABELS
                    .iter()
                    .map(|label| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Tipo".to_owned(),
                values: select_values(TYPE_OPTIONS),
                default: 0,
            },
            Filter::Select {
                name: "Estado".to_owned(),
                values: select_values(STATUS_OPTIONS),
                default: 0,
            },
        ];
        if let Some(genres) = self.cached_genres() {
            out.push(Filter::Select {
                name: "Géneros".to_owned(),
                values: std::iter::once("Todos".to_owned()).chain(genres).collect(),
                default: 0,
            });
            return Ok(out);
        }
        let _preload = self.load_genres().await;
        out.push(Filter::Separator {
            name: String::new(),
        });
        out.push(Filter::Header {
            name: FILTER_HINT_ES.to_owned(),
        });
        Ok(out)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::SwitchPreference {
            key: Some(SHOW_LOCKED_PREF.to_owned()),
            title: Some("Mostrar capítulos bloqueados".to_owned()),
            summary: Some("Capítulos que se desbloquean con un anuncio".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.show_locked()),
            default: false,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let (0, PrefValue::Bool(val)) = (position, value) {
            *self
                .show_locked
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = val;
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.library(page, "", SORT_VALUES[0], &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.library(page, "", SORT_VALUES[1], &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = SORT_VALUES
            .get(selected_state(filters, 0))
            .copied()
            .unwrap_or(SORT_VALUES[0]);
        self.library(page, query, sort, filters).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut updated = if fetch_details {
            let (doc, base) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
            parse_details(&doc, &base, &manga)?
        } else {
            manga.clone()
        };
        let chapters = if fetch_chapters {
            self.fetch_chapters(&manga).await?
        } else {
            chapters
        };
        updated.initialized = true;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = format!("{BASE_URL}{}", chapter.url);
        let reader_url = self.reader_url(&chapter_url).await?;
        let request = {
            let (doc, base) = self.get_doc(reader_url.clone()).await?;
            let Some(request) = reader_request(&doc, &base, &reader_url)? else {
                return parse_pages(&doc, &base);
            };
            request
        };
        self.throttle();
        let response = self.net.send(request).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = base_url(&doc, &response.url)?;
        parse_pages(&doc, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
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

fn select_values(options: &[&str]) -> Vec<String> {
    std::iter::once("Todos")
        .chain(options.iter().copied())
        .map(str::to_owned)
        .collect()
}

fn option_at(state: usize, options: &[&str]) -> Option<String> {
    let index = state.checked_sub(1)?;
    options.get(index).map(|value| (*value).to_owned())
}

fn selected_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reader_form_preserves_named_inputs_and_resolves_the_action() {
        let base = Url::parse("https://example.org/chapter/1").unwrap();
        let doc = Html::parse_document(
            r#"<form id="rk_redirect" action="../read"><input name="a" value="x &amp; y"><input name="a" value="2"><input></form>"#,
        );
        let request = reader_request(&doc, &base, base.as_str()).unwrap().unwrap();
        assert_eq!(request.url, "https://example.org/read");
        assert_eq!(request.body.unwrap(), b"a=x+%26+y&a=2");
    }

    #[test]
    fn ratings_show_stars_and_the_number_without_trailing_zeros() {
        assert_eq!(rating_text(9.8), "★★★★★ 9.8");
        assert_eq!(rating_text(7.0), "★★★✬☆ 7");
        assert_eq!(rating_value("(8.5)"), Some(8.5));
        assert_eq!(rating_value("(8.5"), None);
    }

    #[test]
    fn chapter_dates_come_from_the_iso_timestamp() {
        assert_eq!(parse_instant("1970-01-01T00:00:01.500Z"), Some(1_500));
        assert_eq!(parse_instant("not a date"), None);
    }

    #[test]
    fn locked_chapters_link_to_the_series_with_the_chapter_id() {
        assert_eq!(
            locked_chapter_url("/comics/foo/", "ab-1"),
            "/comics/foo?chapter=ab-1"
        );
    }

    #[test]
    fn library_queries_keep_their_order_and_encode_spaces() {
        let pairs = [
            ("q", "a b".to_owned()),
            ("sort", "views".to_owned()),
            ("page", "2".to_owned()),
        ];
        assert_eq!(encode_query(&pairs), "q=a%20b&sort=views&page=2");
    }

    #[test]
    fn status_text_maps_to_the_site_states() {
        assert_eq!(parse_status(Some("En emisión")), STATUS_ONGOING);
        assert_eq!(parse_status(Some("Finalizado")), STATUS_COMPLETED);
        assert_eq!(parse_status(Some("Cancelado")), STATUS_CANCELLED);
        assert_eq!(parse_status(None), STATUS_UNKNOWN);
    }

    #[test]
    fn listing_urls_drop_the_origin_and_query() {
        assert_eq!(
            encoded_path("https://rncalation.online/comics/foo?x=1"),
            "/comics/foo"
        );
    }
}
