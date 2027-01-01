#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.vixenlogic.com";
const SOURCE_ID: i64 = 2_247_457_324_301_240_357;
const THUMBNAIL_URL: &str =
    "https://www.vixenlogic.com/wp-content/uploads/2026/06/VL_Cover_Toocheke.png";

pub struct VixenLogic {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl VixenLogic {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Vixen Logic".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Vixen Logic ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    fn create_manga() -> SManga {
        SManga {
            url: "/".to_owned(),
            title: Some("Vixen Logic".to_owned()),
            thumbnail_url: Some(THUMBNAIL_URL.to_owned()),
            artist: None,
            author: Some("tootaloo and foxboy83".to_owned()),
            description: None,
            genre: None,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[async_trait]
impl Source for VixenLogic {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: vec![Self::create_manga()],
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        _query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: vec![Self::create_manga()],
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        manga.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/archives/")).await?;
        let chapters = parse_chapters(&doc, &base, (self.now)())?;
        Ok(MangaUpdate {
            manga,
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
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/{}", chapter.url)).await?;
        let images = selector("#comic p a img")?;
        Ok(doc
            .select(&images)
            .enumerate()
            .map(|(index, image)| {
                let absolute = abs_url(&base, image, "src");
                let image_url = if absolute.is_empty() {
                    image.attr("src").unwrap_or_default().to_owned()
                } else {
                    absolute
                };
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                }
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn parse_chapters(doc: &Html, base: &Url, now_ms: i64) -> Result<Vec<SChapter>, SourceError> {
    let items = selector(".comic-item")?;
    let title = selector(".comic-title")?;
    let date = selector(".comic-post-date")?;
    Ok(doc
        .select(&items)
        .map(|item| {
            let name = item
                .select(&title)
                .next()
                .map_or_else(String::new, jsoup_text);
            let date_text = item
                .select(&date)
                .next()
                .map_or_else(String::new, jsoup_text);
            let url = item
                .parent()
                .and_then(ElementRef::wrap)
                .map_or_else(String::new, |link| {
                    strip_domain(&abs_url(base, link, "href"))
                });
            SChapter {
                url,
                name,
                chapter_number: -1.0,
                scanlator: None,
                date_upload: parse_date(&date_text, now_ms),
                memo: Map::new(),
                ..Default::default()
            }
        })
        .collect())
}

fn parse_date(raw: &str, now_ms: i64) -> i64 {
    match raw.to_lowercase().as_str() {
        "today" => local_date(now_ms).map_or(0, utc_midnight),
        "yesterday" => local_date(now_ms)
            .and_then(|date| date.pred_opt())
            .map_or(0, utc_midnight),
        _ => NaiveDate::parse_from_str(raw, "%b %d, %Y").map_or(0, utc_midnight),
    }
}

fn local_date(now_ms: i64) -> Option<NaiveDate> {
    Local
        .timestamp_millis_opt(now_ms)
        .single()
        .map(|date| date.date_naive())
}

fn utc_midnight(date: NaiveDate) -> i64 {
    date.and_hms_opt(0, 0, 0).map_or(0, |midnight| {
        Utc.from_utc_datetime(&midnight).timestamp_millis()
    })
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_resolve_to_utc_midnight() {
        assert_eq!(parse_date("Jan 01, 2020", 0), 1_577_836_800_000);
        assert_eq!(parse_date("not a date", 0), 0);
    }

    #[test]
    fn relative_dates_use_the_local_day() {
        let now = Local
            .with_ymd_and_hms(2026, 12, 7, 15, 30, 0)
            .single()
            .unwrap()
            .timestamp_millis();
        let today = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
        assert_eq!(parse_date("today", now), utc_midnight(today));
        assert_eq!(
            parse_date("Yesterday", now),
            utc_midnight(today.pred_opt().unwrap())
        );
    }

    #[test]
    fn parse_chapters_reads_the_archive() {
        let html = Html::parse_document(
            r#"<ul id="comic-list">
                 <li><a href="https://www.vixenlogic.com/comic/sample-1/">
                   <div class="comic-item">
                     <div class="comic-info">
                       <p class="comic-title"><span class="comic-number"></span> 0001 &#8211; A Sample Title</p>
                       <p class="comic-list-item-details"><span class="comic-post-date"> Jan 01, 2020 </span></p>
                     </div>
                   </div>
                 </a></li>
               </ul>"#,
        );
        let base = Url::parse("https://www.vixenlogic.com/archives/").unwrap();
        let chapters = parse_chapters(&html, &base, 0).unwrap();
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().url, "/comic/sample-1/");
        assert_eq!(chapters.first().unwrap().name, "0001 – A Sample Title");
        assert_eq!(chapters.first().unwrap().date_upload, 1_577_836_800_000);
    }
}
