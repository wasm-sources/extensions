#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{Datelike, Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{Element, ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.grrlpowercomic.com";
const NAME: &str = "Grrl Power Comic";
const SOURCE_ID: i64 = 1_991_252_499_508_931_836;
const COMIC_AUTHOR: &str = "David Barrack";
const STARTING_YEAR: i32 = 2010;
const PREF_AUTHORS_NOTES: &str = "showAuthorsNotes";
const TEXT_INTERCEPTOR_HOST: &str = "tachiyomi-lib-textinterceptor";
const DESCRIPTION: &str = "Grrl Power is a comic about a crazy nerdette that becomes a superheroine. Humor, action, cheesecake, beefcake, 'explosions, and maybe some drama. Possibly ninjas.";
const THUMBNAIL: &str = "https://static.tvtropes.org/pmwiki/pub/images/rsz_grrl_power.png";

pub struct Grrlpower {
    info: SourceInfo,
    net: Net,
    now: Clock,
    show_authors_notes: Mutex<bool>,
}

impl Grrlpower {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            show_authors_notes: Mutex::new(false),
        }
    }

    fn current_year(&self) -> i32 {
        let now_ms = (self.now)();
        Local
            .timestamp_millis_opt(now_ms)
            .single()
            .map_or(2026, |date| date.year())
    }

    fn show_authors_notes(&self) -> bool {
        self.show_authors_notes.lock().is_ok_and(|guard| *guard)
    }

    fn preferences_list(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(PREF_AUTHORS_NOTES.to_owned()),
            title: Some("Show author's notes".to_owned()),
            summary: Some(
                "Enable to see the author's notes at the end of chapters (if they're there)."
                    .to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(self.show_authors_notes()),
            default: false,
        }]
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((document, base))
    }

    async fn fetch_chapters(&self) -> Result<Vec<SChapter>, SourceError> {
        let date_selector = Selector::parse(".archive-date")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mut chapters = Vec::new();
        for year in STARTING_YEAR..=self.current_year() {
            let (document, base) = self
                .get_doc(&format!("{BASE_URL}/archive/?archive_year={year}"))
                .await?;
            for date in document.select(&date_selector) {
                let Some(row) = date.next_sibling_element() else {
                    continue;
                };
                let Some(link) = row.child_elements().next() else {
                    continue;
                };
                let date_text = format!("{} {year}", jsoup_text(date));
                chapters.push(SChapter {
                    url: strip_domain(&abs_url(&base, link, "href")),
                    name: jsoup_text(link),
                    date_upload: parse_date(&date_text),
                    ..SChapter::default()
                });
            }
        }
        chapters.sort_by_key(|chapter| std::cmp::Reverse(chapter.date_upload));
        Ok(chapters)
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(|_| raw_url.to_owned(), |parsed| parsed.path().to_owned())
}

fn parse_date(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%b %d %Y") else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

fn encode_uri_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'_' | b'-' | b'!' | b'.' | b'~' | b'\'' | b'(' | b')' | b'*'
            )
        {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn text_interceptor_url(title: &str, text: &str) -> String {
    format!(
        "http://{TEXT_INTERCEPTOR_HOST}/{}/{}",
        encode_uri_component(title),
        encode_uri_component(text)
    )
}

#[async_trait]
impl Source for Grrlpower {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences_list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(enabled) = value
            && let Ok(mut guard) = self.show_authors_notes.lock()
        {
            *guard = enabled;
        }
        Ok(self.preferences_list())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: vec![SManga {
                url: "/archive".to_owned(),
                title: Some("Grrl Power".to_owned()),
                artist: Some(COMIC_AUTHOR.to_owned()),
                author: Some(COMIC_AUTHOR.to_owned()),
                description: Some(DESCRIPTION.to_owned()),
                genre: Some("superhero, humor, action".to_owned()),
                status: 1,
                thumbnail_url: Some(THUMBNAIL.to_owned()),
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: true,
                ..SManga::default()
            }],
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
        Err(SourceError::Unsupported)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        Ok(MangaUpdate {
            manga,
            chapters: self.fetch_chapters().await?,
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
        let (document, base) = self.get_doc(&Self::chapter_url(chapter)).await?;
        let mut pages = Vec::new();
        let comic_selector = Selector::parse("div#comic img")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        if let Some(image) = document.select(&comic_selector).next() {
            pages.push(Page {
                index: 0,
                url: base.as_str().to_owned(),
                image_url: Some(abs_url(&base, image, "src")),
                music_key: None,
            });
        }
        let entry_selector =
            Selector::parse(".entry").map_err(|error| SourceError::Other(error.to_string()))?;
        let entry = document
            .select(&entry_selector)
            .next()
            .map_or_default(|entry| entry.html());
        if !entry.is_empty() && self.show_authors_notes() {
            pages.push(Page {
                index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(text_interceptor_url(
                    &format!("Author's Notes from {COMIC_AUTHOR}"),
                    &entry,
                )),
                music_key: None,
            });
        }
        Ok(pages)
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
        let url = page
            .image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_dates_are_read_as_us_dates() {
        assert_eq!(parse_date("Dec 3 2026"), 1_796_230_800_000);
        assert_eq!(parse_date("Jan 1 2015"), 1_420_045_200_000);
        assert_eq!(parse_date("nonsense"), 0);
    }

    #[test]
    fn text_pages_are_encoded_like_android() {
        assert_eq!(
            text_interceptor_url("Author's Notes", "a b/c"),
            "http://tachiyomi-lib-textinterceptor/Author's%20Notes/a%20b%2Fc"
        );
    }
}
