#[cfg(target_arch = "wasm32")]
mod wasm;

mod filters;
mod html;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::{filter_list, search_state, sort_value};
use crate::html::{
    abs_url, abs_url_without_domain, background_url, card_manga, doc_base_url, jsoup_text,
    parse_selector,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manhwa18.com";
const SOURCE_ID: i64 = 28_198_508_135_984_457;
const STATUS_ON_HIATUS: i32 = 6;

pub struct Manhwa18 {
    info: SourceInfo,
    net: Net,
}

impl Manhwa18 {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Manhwa18".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Manhwa18 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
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

    async fn parse_manga_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let card_selector = parse_selector(".thumb-item-flow")?;
        let next_selector = parse_selector(".pagination_wrap a.next")?;
        let mut mangas = Vec::new();
        for card in doc.select(&card_selector) {
            mangas.push(card_manga(card, &base)?);
        }
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_selector).next().is_some(),
        })
    }
}

fn listing_url(sort: &str, page: i32) -> String {
    format!("{BASE_URL}/tim-kiem?sort={sort}&page={page}")
}

fn encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(*byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn search_url(page: i32, query: &str, changes: &[FilterChange]) -> String {
    let state = search_state(changes);
    let mut url = format!("{BASE_URL}/tim-kiem?");
    let mut separator = "";
    if !query.is_empty() {
        let _formatted = write!(url, "{separator}q={}", encode_component(query));
        separator = "&";
    }
    let _formatted = write!(url, "{separator}sort={}", sort_value(state.sort));
    separator = "&";
    if state.status != 0 {
        let _formatted = write!(url, "{separator}status={}", state.status);
        separator = "&";
    }
    let accepted = state.accepted_genres();
    if !accepted.is_empty() {
        let _formatted = write!(url, "{separator}accept_genres={accepted}");
        separator = "&";
    }
    let _formatted = write!(url, "{separator}page={page}");
    url
}

fn status_code(value: &str) -> i32 {
    match value.to_lowercase().replace(' ', "").as_str() {
        "ongoing" => 1,
        "completed" => 2,
        "onhold" => STATUS_ON_HIATUS,
        _ => 0,
    }
}

static DATE_PATTERN: &str = "%d/%m/%Y";

fn parse_date(raw: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(raw, DATE_PATTERN) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn parse_details(doc: &Html, manga: &SManga) -> Result<SManga, SourceError> {
    let title_selector = parse_selector(".series-name a, .au-bento h1, .au-crumb a:last-child")?;
    let cover_selector = parse_selector(".series-cover .img-in-ratio")?;
    let summary_selector = parse_selector(".summary-content")?;
    let item_selector = parse_selector(".series-information .info-item")?;
    let name_selector = parse_selector(".info-name")?;
    let value_selector = parse_selector(".info-value")?;
    let genre_link_selector = parse_selector(".info-value a")?;
    let fan_translator_selector = parse_selector(".fantrans-value a")?;

    let title = doc
        .select(&title_selector)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing the series title".to_owned()))?;
    let thumbnail_url = doc.select(&cover_selector).next().and_then(background_url);
    let description = doc.select(&summary_selector).next().map(jsoup_text);

    let mut author: Option<String> = None;
    let mut genre: Option<String> = None;
    let mut status = 0;
    for item in doc.select(&item_selector) {
        let Some(name) = item.select(&name_selector).next().map(jsoup_text) else {
            continue;
        };
        let Some(value) = item.select(&value_selector).next().map(jsoup_text) else {
            continue;
        };
        let lower = name.to_lowercase();
        if lower.contains("author") {
            author = Some(value);
        } else if lower.contains("genre") {
            genre = Some(
                item.select(&genre_link_selector)
                    .map(jsoup_text)
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        } else if lower.contains("status") {
            status = status_code(&value);
        }
    }
    if author.as_ref().is_none_or(String::is_empty) {
        author = doc.select(&fan_translator_selector).next().map(jsoup_text);
    }

    Ok(SManga {
        url: manga.url.clone(),
        title: Some(title),
        thumbnail_url,
        description,
        author,
        genre,
        status,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let item_selector = parse_selector("div.au-chgrid a.au-chtile, ul.list-chapters > a")?;
    let au_date_selector = parse_selector(".au-chtile-date")?;
    let chapter_time_selector = parse_selector(".chapter-time")?;

    let mut chapters = Vec::new();
    for link in doc.select(&item_selector) {
        let name = link
            .attr("data-name")
            .filter(|name| !name.is_empty())
            .or_else(|| link.attr("title"))
            .unwrap_or_default()
            .to_owned();
        let time = link
            .select(&au_date_selector)
            .next()
            .map(jsoup_text)
            .and_then(|text| {
                text.split_once('·')
                    .map(|(_, after)| after.trim().to_owned())
            })
            .or_else(|| {
                link.select(&chapter_time_selector)
                    .next()
                    .map(jsoup_text)
                    .and_then(|text| {
                        text.split_once('-')
                            .map(|(_, after)| after.trim().to_owned())
                    })
            });
        chapters.push(SChapter {
            url: abs_url_without_domain(base, link, "href"),
            name,
            date_upload: time.as_deref().map_or(0, parse_date),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

#[async_trait]
impl Source for Manhwa18 {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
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
        self.parse_manga_list(&listing_url("top", page)).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.parse_manga_list(&listing_url("update", page)).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.parse_manga_list(&search_url(page, query, filters))
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        let details = parse_details(&doc, &manga)?;
        let chapters = parse_chapters(&doc, &base)?;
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&Self::chapter_url(chapter)).await?;
        let image_selector = parse_selector("#chapter-content img.lazy")?;
        Ok(doc
            .select(&image_selector)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "data-src")).filter(|url| !url.is_empty()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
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
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_urls_carry_the_sort_and_page() {
        assert_eq!(
            listing_url("top", 2),
            "https://manhwa18.com/tim-kiem?sort=top&page=2"
        );
        assert_eq!(
            listing_url("update", 1),
            "https://manhwa18.com/tim-kiem?sort=update&page=1"
        );
    }

    #[test]
    fn search_urls_follow_the_original_parameter_order() {
        assert_eq!(
            search_url(1, "", &[]),
            "https://manhwa18.com/tim-kiem?sort=update&page=1"
        );
        assert_eq!(
            search_url(2, "love", &[]),
            "https://manhwa18.com/tim-kiem?q=love&sort=update&page=2"
        );
        assert_eq!(
            search_url(
                1,
                "",
                &[FilterChange {
                    position: 0,
                    select_state: Some(2),
                    ..FilterChange::default()
                }]
            ),
            "https://manhwa18.com/tim-kiem?sort=top&page=1"
        );
    }

    #[test]
    fn search_urls_add_the_status_and_genres_when_set() {
        assert_eq!(
            search_url(
                1,
                "a b",
                &[
                    FilterChange {
                        position: 0,
                        select_state: Some(1),
                        ..FilterChange::default()
                    },
                    FilterChange {
                        position: 1,
                        select_state: Some(2),
                        ..FilterChange::default()
                    },
                    FilterChange {
                        position: 2,
                        group_change: Some(Box::new(FilterChange {
                            position: 0,
                            check_box_state: Some(true),
                            ..FilterChange::default()
                        })),
                        ..FilterChange::default()
                    },
                ]
            ),
            "https://manhwa18.com/tim-kiem?q=a%20b&sort=new&status=2&accept_genres=4&page=1"
        );
    }

    #[test]
    fn status_codes_match_the_site_labels() {
        assert_eq!(status_code("On going"), 1);
        assert_eq!(status_code("Completed"), 2);
        assert_eq!(status_code("On hold"), STATUS_ON_HIATUS);
        assert_eq!(status_code("Dropped"), 0);
    }

    #[test]
    fn dates_land_on_local_midnight() {
        let millis = parse_date("26/11/2026");
        let local = Local
            .timestamp_millis_opt(millis)
            .single()
            .expect("valid date");
        assert_eq!(
            local.format("%Y-%m-%d %H:%M:%S").to_string(),
            "2026-11-26 00:00:00"
        );
        assert_eq!(parse_date("not a date"), 0);
    }

    #[test]
    fn chapters_read_the_title_and_time() {
        let doc = Html::parse_fragment(
            "<ul class=\"list-chapters\">\
               <a href=\"https://manhwa18.com/manga/x/chapter-1\" title=\"Chapter 1\">\
                 <li><div class=\"chapter-time\">6524 view - 26/11/2026</div></li>\
               </a>\
             </ul>",
        );
        let base = Url::parse("https://manhwa18.com/manga/x").expect("base url");
        let chapters = parse_chapters(&doc, &base).expect("chapters");
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().url, "/manga/x/chapter-1");
        assert_eq!(chapters.first().unwrap().name, "Chapter 1");
        assert_eq!(
            chapters.first().unwrap().date_upload,
            parse_date("26/11/2026")
        );
    }
}
