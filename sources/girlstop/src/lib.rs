#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;
use url::form_urlencoded;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://en.girlstop.info";
const SOURCE_ID: i64 = 1_368_670_128_695_001_652;
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/136.0.0.0 Safari/537.36";
const DAY_MS: i64 = 86_400_000;

static TITLE_SUFFIX_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(" - nude galleries.*").ok());

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("─── POPULAR ───", "filter.php?srt=viw"),
    ("Popular: Week", "filter.php?srt=viw"),
    ("Popular: 2 Weeks", "filter.php?srt=viw&week2"),
    ("Popular: Month", "filter.php?srt=viw&month"),
    ("Popular: 3 Months", "filter.php?srt=viw&month3"),
    ("Popular: Half Year", "filter.php?srt=viw&month6"),
    ("─── BEST ───", "filter.php?srt=pop"),
    ("Best: Relevance", "filter.php?srt=pop"),
    ("Best: 2 Weeks", "filter.php?srt=pop&week2"),
    ("Best: Month", "filter.php?srt=pop&month"),
    ("Best: 3 Months", "filter.php?srt=pop&month3"),
    ("Best: Half Year", "filter.php?srt=pop&month6"),
    ("─── SANDBOX ───", "index.php?new=d"),
    ("Sandbox: New", "index.php?new=d"),
    ("Sandbox: Random All", "filter.php?srt=promo"),
    ("Sandbox: Random By New Authors", "filter.php?srt=promonew"),
    ("Sandbox: Best", "filter.php?srt=dpop"),
    ("─── POPULAR MODELS ───", "models.php?popular"),
    ("Models: Day", "models.php?popular"),
    ("Models: Week", "models.php?popular&week"),
    ("Models: Month", "models.php?popular&month"),
    ("Models: Favorites", "models.php?popular&favorite"),
    ("Models: Sets", "models.php?popular&sets"),
];

pub struct GirlsTop {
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

fn absolute_date(text: &str) -> i64 {
    let cleaned = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let date = NaiveDate::parse_from_str(&cleaned, "%d %b %Y")
        .or_else(|_| NaiveDate::parse_from_str(&cleaned, "%e %b %Y"));
    let Ok(date) = date else {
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

fn parse_date(text: Option<&str>, now_ms: i64) -> i64 {
    let Some(raw) = text else {
        return 0;
    };
    if raw.trim().is_empty() {
        return 0;
    }
    let lower = raw.to_lowercase();
    if lower.contains("today") || lower.contains("just now") || lower.contains("recently") {
        return now_ms;
    }
    if lower.contains("yesterday") {
        return now_ms - DAY_MS;
    }
    absolute_date(raw)
}

fn strip_title_suffix(title: &str) -> String {
    TITLE_SUFFIX_RE.as_ref().map_or_else(
        || title.to_owned(),
        |re| re.replace_all(title, "").trim().to_owned(),
    )
}

impl GirlsTop {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "GirlsTop".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("GirlsTop ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response: Response = self.net.send(request(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_listing(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        extract_mangas(&doc, &base)
    }
}

fn request(url: String) -> Request {
    Request::get(url).header("User-Agent", USER_AGENT)
}

fn extract_mangas(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cards = selector(".thumbs .thumb")?;
    let link_sel = selector(".post_title a")?;
    let picture_sel = selector("picture img")?;
    let mangas = doc
        .select(&cards)
        .map(|card| {
            let link = card.select(&link_sel).next().ok_or_else(|| {
                SourceError::Other("Missing .post_title a in the thumb".to_owned())
            })?;
            Ok(SManga {
                title: Some(jsoup_text(link)),
                url: without_domain(&abs_url(base, link, "href")),
                thumbnail_url: card
                    .select(&picture_sel)
                    .next()
                    .map(|img| abs_url(base, img, "src")),
                ..SManga::default()
            })
        })
        .collect::<Result<Vec<_>, SourceError>>()?;
    let has_next_page = doc.select(&selector("li.next a")?).next().is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn parse_details(doc: &Html, base: &Url, is_model: bool) -> Result<SManga, SourceError> {
    let mut manga = SManga::default();
    if is_model {
        let heading = doc
            .select(&selector("h1.index")?)
            .next()
            .ok_or_else(|| SourceError::Other("Missing h1.index".to_owned()))?;
        manga.title = Some(strip_title_suffix(&jsoup_text(heading)));
        manga.description = doc.select(&selector("#modeldesc")?).next().map(jsoup_text);
        manga.thumbnail_url = doc
            .select(&selector(".model-cover img")?)
            .next()
            .map(|img| abs_url(base, img, "src"));
        manga.status = 1;
        return Ok(manga);
    }
    let heading = doc
        .select(&selector("h1")?)
        .next()
        .ok_or_else(|| SourceError::Other("Missing h1".to_owned()))?;
    manga.title = Some(jsoup_text(heading));
    manga.author = doc
        .select(&selector(".ps-desc a[href*='user.php']")?)
        .next()
        .map(jsoup_text);
    let tags_sel = selector(".ps-tags a")?;
    manga.genre = Some(
        doc.select(&tags_sel)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", "),
    );
    let desc_sel = selector(".ps-desc")?;
    let mut description = String::new();
    for block in doc.select(&desc_sel) {
        description.push_str(&jsoup_text(block));
        description.push('\n');
    }
    manga.description = Some(description.trim().to_owned());
    manga.thumbnail_url = doc
        .select(&selector(".tiles-wrap img")?)
        .next()
        .map(|img| abs_url(base, img, "src"));
    manga.status = 2;
    Ok(manga)
}

fn page_chapters(
    doc: &Html,
    base: &Url,
    now_ms: i64,
) -> Result<(Vec<SChapter>, String), SourceError> {
    let cards = selector(".thumbs .thumb")?;
    let link_sel = selector(".post_title a")?;
    let row_sel = selector("tr")?;
    let cell_sel = selector("td")?;
    let mut chapters = Vec::new();
    for card in doc.select(&cards) {
        let link = card
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("Missing .post_title a in the thumb".to_owned()))?;
        let approved = card.select(&row_sel).find(|row| {
            row.select(&cell_sel)
                .next()
                .is_some_and(|cell| jsoup_text(cell).contains("Approved"))
        });
        let date = approved
            .and_then(|row| row.select(&cell_sel).last())
            .map(jsoup_text);
        chapters.push(SChapter {
            url: without_domain(&abs_url(base, link, "href")),
            name: jsoup_text(link),
            date_upload: parse_date(date.as_deref(), now_ms),
            ..SChapter::default()
        });
    }
    let next = doc
        .select(&selector("li.next a")?)
        .next()
        .and_then(|link| link.attr("href"))
        .unwrap_or_default()
        .to_owned();
    Ok((chapters, next))
}

impl GirlsTop {
    async fn fetch_chapter_list(
        &self,
        first_html: &str,
        first_base: &Url,
    ) -> Result<Vec<SChapter>, SourceError> {
        let now_ms = (self.now)();
        let mut chapters = Vec::new();
        let mut pending = Some((first_html.to_owned(), first_base.clone()));
        let mut next_url: Option<String> = None;
        loop {
            let (html, base) = if let Some(pair) = pending.take() {
                pair
            } else {
                let Some(url) = next_url.take() else {
                    break;
                };
                let response = self.net.send(request(url)).await?.success()?;
                let base = Url::parse(&response.url)
                    .map_err(|error| SourceError::Other(error.to_string()))?;
                (response.text(), base)
            };
            let doc = Html::parse_document(&html);
            let (list, next) = page_chapters(&doc, &base, now_ms)?;
            chapters.extend(list);
            if next.is_empty() {
                break;
            }
            next_url = Some(format!("{BASE_URL}/{next}"));
        }
        Ok(chapters)
    }
}

#[async_trait]
impl Source for GirlsTop {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Search query ignores filters".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Sort By".to_owned(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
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
        let url = if page == 1 {
            format!("{BASE_URL}/filter.php?srt=viw")
        } else {
            format!("{BASE_URL}/filter.php?srt=viw&page={}", page - 1)
        };
        self.fetch_listing(url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = if page == 1 {
            format!("{BASE_URL}/index.php")
        } else {
            format!("{BASE_URL}/index.php?page={}", page - 1)
        };
        self.fetch_listing(url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            let body: String = form_urlencoded::Serializer::new(String::new())
                .append_pair("text", query)
                .finish();
            let request = Request::post(format!("{BASE_URL}/models.php"), body.into_bytes())
                .header("User-Agent", USER_AGENT)
                .header("Content-Type", "application/x-www-form-urlencoded");
            let response = self.net.send(request).await?.success()?;
            let doc = Html::parse_document(&response.text());
            let base = base_url(&doc, &response.url)?;
            return extract_mangas(&doc, &base);
        }
        let state = filters
            .iter()
            .rev()
            .find(|change| change.position == 2)
            .and_then(|change| change.select_state)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(0);
        let sort_path = SORT_OPTIONS
            .get(state)
            .map_or("filter.php?srt=viw", |(_, path)| *path);
        let url = if page == 1 {
            format!("{BASE_URL}/{sort_path}")
        } else {
            format!("{BASE_URL}/{sort_path}&page={}", page - 1)
        };
        self.fetch_listing(url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if manga.url.contains("psto.php") {
            let gallery_url = manga.url.clone();
            let details = if fetch_details {
                let (doc, base) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
                parse_details(&doc, &base, false)?
            } else {
                manga
            };
            let gallery = SChapter {
                url: gallery_url,
                name: "Gallery".to_owned(),
                chapter_number: 1.0,
                ..SChapter::default()
            };
            let mut details = details;
            details.initialized = true;
            return Ok(MangaUpdate {
                manga: details,
                chapters: vec![gallery],
                related: None,
            });
        }
        let (details, text, base) = {
            let response = self
                .net
                .send(request(format!("{BASE_URL}{}", manga.url)))
                .await?
                .success()?;
            let is_model = response.url.contains("models.php");
            let text = response.text();
            let doc = Html::parse_document(&text);
            let base = base_url(&doc, &response.url)?;
            let details = parse_details(&doc, &base, is_model)?;
            (details, text, base)
        };
        let chapters = if fetch_chapters {
            self.fetch_chapter_list(&text, &base).await?
        } else {
            chapters
        };
        let mut details = details;
        details.initialized = true;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        Ok(doc
            .select(&selector("a.fullimg")?)
            .enumerate()
            .map(|(index, link)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, link, "href")),
                music_key: None,
            })
            .collect())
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
        let fetched = self.net.send(request(url)).await?.success()?.into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(request(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_the_base_url_like_set_url_without_domain() {
        assert_eq!(
            without_domain("https://en.girlstop.info/psto.php?id=1"),
            "/psto.php?id=1"
        );
        assert_eq!(without_domain("/models.php?name=X"), "/models.php?name=X");
    }

    #[test]
    fn parses_english_dates() {
        assert!(absolute_date("29 Nov 2026") > 0);
        assert!(absolute_date("5 nov 2026") > 0);
        assert_eq!(absolute_date("nonsense"), 0);
    }

    #[test]
    fn relative_dates_use_the_clock() {
        let now = 1_800_000_000_000;
        assert_eq!(parse_date(Some("Today"), now), now);
        assert_eq!(parse_date(Some("yesterday"), now), now - DAY_MS);
        assert_eq!(parse_date(None, now), 0);
        assert_eq!(parse_date(Some("   "), now), 0);
    }

    #[test]
    fn trims_the_model_title_suffix() {
        assert_eq!(
            strip_title_suffix("Cali A - nude galleries and more"),
            "Cali A"
        );
        assert_eq!(strip_title_suffix("Cali A"), "Cali A");
    }
}
