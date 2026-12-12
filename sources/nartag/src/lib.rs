#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Datelike, Duration, Local, Months, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://rncalation.online";
const SOURCE_ID: i64 = 2_973_017_642_163_731_007;
const PEEK_BYTES: usize = 4096;

const SORT_LABELS: &[&str] = &[
    "Más reciente",
    "Actualizado",
    "Más visto",
    "Mejor valorado",
    "A-Z",
];
const SORT_VALUES: &[&str] = &["latest", "updated", "views", "rating", "title"];
const TYPE_VALUES: &[&str] = &["Todos", "Manga", "Manhwa", "Manhua", "Other"];
const STATUS_VALUES: &[&str] = &["Todos", "Ongoing", "Completed", "Hiatus", "Cancelled"];
const GENRES: &[&str] = &[
    "Todos",
    "Acción",
    "Adventure",
    "Aventura",
    "ciencia ficción",
    "Comedia",
    "Cultivación",
    "Drama",
    "Fantasia",
    "Fantasía",
    "Harem",
    "Love",
    "Manhua",
    "Reencarnacion",
    "Romance",
    "Sistema",
    "Supernatural",
    "+15",
];
const STATUS_BADGES: &[&str] = &["emisión", "completado", "pausa", "cancelado"];

pub struct Rncalation {
    info: SourceInfo,
    net: Net,
    now: Clock,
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

fn without_domain(raw: &str) -> String {
    Url::parse(raw).map_or_else(
        |_| raw.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

fn strip_accents(text: &str) -> String {
    text.replace('í', "i")
        .replace('á', "a")
        .replace('é', "e")
        .replace('ó', "o")
        .replace('ú', "u")
        .replace('ñ', "n")
}

fn absolute_date(text: &str) -> i64 {
    let cleaned = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let Ok(date) = NaiveDate::parse_from_str(&cleaned, "%b %d, %Y") else {
        return 0;
    };
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn relative_date(cleaned: &str, now_ms: i64) -> i64 {
    let digits: String = cleaned.chars().filter(char::is_ascii_digit).collect();
    let Ok(number) = digits.parse::<i64>() else {
        return 0;
    };
    let now = Local.timestamp_millis_opt(now_ms).single();
    let Some(now) = now else {
        return 0;
    };
    if cleaned.contains("hora") {
        return (now - Duration::hours(number)).timestamp_millis();
    }
    if cleaned.contains("sem") {
        return (now - Duration::days(number * 7)).timestamp_millis();
    }
    if cleaned.contains("dia") {
        return (now - Duration::days(number)).timestamp_millis();
    }
    if cleaned.contains("mes") {
        let months = u32::try_from(number).unwrap_or(0);
        return now
            .checked_sub_months(Months::new(months))
            .map_or(0, |datetime| datetime.timestamp_millis());
    }
    if cleaned.contains("ano") {
        let years = i32::try_from(number).unwrap_or(0);
        return now
            .with_year(now.year().saturating_sub(years))
            .map_or(0, |datetime| datetime.timestamp_millis());
    }
    0
}

fn parse_date(text: &str, now_ms: i64) -> i64 {
    let cleaned = strip_accents(&text.to_lowercase());
    if !cleaned.starts_with("hace") {
        return absolute_date(text);
    }
    relative_date(&cleaned, now_ms)
}

fn peek_text(body: &[u8]) -> String {
    let end = body.len().min(PEEK_BYTES);
    String::from_utf8_lossy(&body[..end]).into_owned()
}

impl Rncalation {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Rncalation".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Rncalation ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn send(&self, url: String) -> Result<Response, SourceError> {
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
            url: without_domain(&abs_url(base, card, "href")),
            title: Some(jsoup_text(title)),
            thumbnail_url: card
                .select(&img_sel)
                .next()
                .map(|img| abs_url(base, img, "src")),
            ..SManga::default()
        });
    }
    let has_next_page = doc
        .select(&selector("a.lib-page-btn--nav:last-child")?)
        .next()
        .is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

struct Badges {
    status: i32,
    genre: String,
}

fn parse_badges(doc: &Html) -> Result<Badges, SourceError> {
    let spans = selector("span.inline-flex.items-center.rounded")?;
    let texts: Vec<String> = doc.select(&spans).map(jsoup_text).collect();
    let lowered: Vec<String> = texts.iter().map(|text| text.to_lowercase()).collect();
    let status = if lowered.iter().any(|badge| {
        badge.contains("emisión") || badge.contains("curso") || badge.contains("ongoing")
    }) {
        1
    } else if lowered
        .iter()
        .any(|badge| badge.contains("completado") || badge.contains("completed"))
    {
        2
    } else if lowered
        .iter()
        .any(|badge| badge.contains("pausa") || badge.contains("hiatus"))
    {
        6
    } else if lowered
        .iter()
        .any(|badge| badge.contains("cancelado") || badge.contains("cancelled"))
    {
        5
    } else {
        0
    };
    let genre = texts
        .iter()
        .zip(lowered.iter())
        .filter(|(_, lower)| !STATUS_BADGES.contains(&lower.as_str()))
        .map(|(text, _)| text.clone())
        .collect::<Vec<_>>()
        .join(", ");
    Ok(Badges { status, genre })
}

fn parse_details(doc: &Html, manga: &SManga) -> Result<SManga, SourceError> {
    let mut details = manga.clone();
    let paragraphs = selector("div.comic-page-wrap p[class*=text-]")?;
    details.description = Some(
        doc.select(&paragraphs)
            .find(|paragraph| paragraph.attr("^data-astro-cid").is_some())
            .map_or_default(jsoup_text),
    );

    let badges = parse_badges(doc)?;
    details.status = badges.status;
    details.genre = Some(badges.genre);

    if let Some(group) = doc.select(&selector("a[href^='/groups/']")?).next() {
        let name = jsoup_text(group);
        if !name.is_empty() {
            details.author = Some(name.clone());
            details.artist = Some(name);
        }
    }

    let rows = selector(".flex.items-baseline.justify-between.gap-2")?;
    let label_sel = selector("span.text-\\[var\\(--color-text3\\)\\]")?;
    let value_sel = selector("span.text-\\[var\\(--color-text2\\)\\]")?;
    for row in doc.select(&rows) {
        let label = row.select(&label_sel).next().map(jsoup_text);
        let value = row.select(&value_sel).next().map(jsoup_text);
        match label.as_deref() {
            Some("Autor") => details.author = value,
            Some("Arte") => details.artist = value,
            _ => {}
        }
    }
    Ok(details)
}

struct ChapterPage {
    chapters: Vec<SChapter>,
}

fn parse_chapter_page(doc: &Html, base: &Url, now_ms: i64) -> Result<ChapterPage, SourceError> {
    let date_sel = selector(".text-\\[0\\.65rem\\]")?;
    let mut chapters = Vec::new();
    for (index, link) in doc.select(&selector("a[data-chapter-id]")?).enumerate() {
        let number = link
            .attr("data-chapter-num")
            .and_then(|value| value.trim().parse::<f32>().ok());
        #[expect(
            clippy::cast_precision_loss,
            reason = "the fallback mirrors Kotlin's num.toFloat() index"
        )]
        let fallback = index as f32;
        let chapter_number = number.unwrap_or(fallback);
        let label = link.attr("data-chapter-label").unwrap_or_default().trim();
        let name = if label.is_empty() {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "Kotlin truncates the chapter number with toInt()"
            )]
            let whole = chapter_number as i64;
            format!("Capítulo {whole}")
        } else {
            label.to_owned()
        };
        let date = link.select(&date_sel).next().map(|span| {
            let text = jsoup_text(span);
            parse_date(&text, now_ms)
        });
        chapters.push(SChapter {
            url: without_domain(&abs_url(base, link, "href")),
            name,
            chapter_number,
            date_upload: date.unwrap_or(0),
            ..SChapter::default()
        });
    }
    Ok(ChapterPage { chapters })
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
        Ok(vec![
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
                values: TYPE_VALUES
                    .iter()
                    .map(|label| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Estado".to_owned(),
                values: STATUS_VALUES
                    .iter()
                    .map(|label| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Géneros".to_owned(),
                values: GENRES.iter().map(|genre| (*genre).to_owned()).collect(),
                default: 0,
            },
        ])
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_listing(format!("{BASE_URL}/library?sort=views&page={page}"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_listing(format!("{BASE_URL}/library?sort=updated&page={page}"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/library"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &page.to_string());
            if !query.is_empty() {
                pairs.append_pair("q", query);
            }
            let sort = SORT_VALUES
                .get(selected_state(filters, 0))
                .copied()
                .unwrap_or("latest");
            pairs.append_pair("sort", sort);
            if let Some(kind) = TYPE_VALUES.get(selected_state(filters, 1)).copied()
                && selected_state(filters, 1) > 0
            {
                pairs.append_pair("type", kind);
            }
            if let Some(status) = STATUS_VALUES.get(selected_state(filters, 2)).copied()
                && selected_state(filters, 2) > 0
            {
                pairs.append_pair("status", status);
            }
            if let Some(genre) = GENRES.get(selected_state(filters, 3)).copied()
                && selected_state(filters, 3) > 0
            {
                pairs.append_pair("genre", genre);
            }
        }
        self.fetch_listing(url.to_string()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let updated = if fetch_details {
            let (doc, _base) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
            parse_details(&doc, &manga)?
        } else {
            manga.clone()
        };
        let chapters = if fetch_chapters {
            self.fetch_chapters(&manga).await?
        } else {
            chapters
        };
        let mut updated = updated;
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters,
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
        let request = {
            let (doc, base) = self.get_doc(chapter_url.clone()).await?;
            let Some(request) = reader_request(&doc, &base, &chapter_url)? else {
                return parse_pages(&doc, &base);
            };
            request
        };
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
            let _ = tx.send(100).await;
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

fn selected_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0)
}

impl Rncalation {
    async fn fetch_chapters(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let slug = manga
            .url
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_owned();
        let now_ms = (self.now)();
        let mut all = Vec::new();
        let mut page: i64 = 1;
        loop {
            let response = self
                .send(format!("{BASE_URL}/comics/{slug}/chapters?page={page}"))
                .await?
                .success()?;
            let base =
                Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
            let doc = Html::parse_document(&response.text());
            let parsed = parse_chapter_page(&doc, &base, now_ms)?;
            let current = header_number(&response, "x-page");
            let total = header_number(&response, "x-pages");
            let empty = parsed.chapters.is_empty();
            all.extend(parsed.chapters);
            if empty {
                break;
            }
            let (Some(current), Some(total)) = (current, total) else {
                break;
            };
            if current >= total {
                break;
            }
            page += 1;
        }
        Ok(all)
    }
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
    fn parses_absolute_english_dates() {
        assert!(absolute_date("Oct 29, 2026") > 0);
        assert_eq!(absolute_date("nonsense"), 0);
    }

    #[test]
    fn parses_relative_spanish_dates() {
        let now = 1_800_000_000_000;
        assert_eq!(relative_date("hace 2 dias", now), now - 2 * 86_400_000);
        assert_eq!(relative_date("hace 3 semanas", now), now - 21 * 86_400_000);
        assert_eq!(relative_date("hace 1 hora", now), now - 3_600_000);
        assert!(relative_date("hace 1 mes", now) < now);
        assert!(relative_date("hace 1 año", now) < now);
        assert_eq!(relative_date("hace mucho", now), 0);
    }

    #[test]
    fn relative_dates_replace_accents_first() {
        let now = 1_800_000_000_000;
        assert_eq!(parse_date("Hace 2 días", now), now - 2 * 86_400_000);
        assert_eq!(
            parse_date("Oct 29, 2026", now),
            absolute_date("Oct 29, 2026")
        );
    }

    #[test]
    fn strips_the_base_url_from_listing_urls() {
        assert_eq!(
            without_domain("https://rncalation.online/comics/foo"),
            "/comics/foo"
        );
    }
}
