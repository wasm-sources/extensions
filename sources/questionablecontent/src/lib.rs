#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.questionablecontent.net";
const SOURCE_ID: i64 = 5_564_060_716_297_760_161;
const AUTHOR: &str = "Jeph Jacques";
const ARCHIVE_PATH: &str = "/archive.php";
const TEXT_INTERCEPTOR_HOST: &str = "tachiyomi-lib-textinterceptor";
const URI_ALLOWED: &str = "_-!.~'()*";

const PREF_SHOW_AUTHORS_NOTES: &str = "showAuthorsNotes";

static URL_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"view\.php\?comic=(.*)").ok());
static LINK_TEXT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"\ASee #([0-9]+): "(.*)" with newspost\z"#).ok());

#[derive(Default)]
struct Prefs {
    show_authors_notes: bool,
    last_chapter_url: Option<String>,
    last_chapter_date: i64,
}

pub struct Questionablecontent {
    info: SourceInfo,
    net: Net,
    now: Clock,
    prefs: Mutex<Prefs>,
}

impl Questionablecontent {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Questionable Content".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("Questionable Content ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            prefs: Mutex::new(Prefs::default()),
        }
    }

    fn create_manga() -> SManga {
        SManga {
            url: ARCHIVE_PATH.to_owned(),
            title: Some("Questionable Content".to_owned()),
            thumbnail_url: Some("https://i.ibb.co/ZVL9ncS/qc-teh.png".to_owned()),
            artist: Some(AUTHOR.to_owned()),
            author: Some(AUTHOR.to_owned()),
            description: Some("An internet comic strip about romance and robots".to_owned()),
            status: 1,
            initialized: true,
            ..SManga::default()
        }
    }

    fn preference_list(&self) -> Vec<Preference> {
        let notes = self
            .prefs
            .lock()
            .is_ok_and(|prefs| prefs.show_authors_notes);
        vec![Preference::SwitchPreference {
            key: Some(PREF_SHOW_AUTHORS_NOTES.to_owned()),
            title: Some("Show author's notes".to_owned()),
            summary: Some(
                "Enable to see the author's notes at the end of chapters (if they're there)."
                    .to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(notes),
            default: false,
        }]
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn fetch_chapter_list(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", manga.url)))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let mut chapters = parse_chapters(&doc)?;
        self.stamp_first_chapter(&mut chapters);
        Ok(chapters)
    }

    fn stamp_first_chapter(&self, chapters: &mut [SChapter]) {
        let Ok(mut prefs) = self.prefs.lock() else {
            return;
        };
        let Some(first) = chapters.first_mut() else {
            return;
        };
        if prefs.last_chapter_url.as_deref() == Some(first.url.as_str()) {
            first.date_upload = prefs.last_chapter_date;
        } else {
            let now = (self.now)();
            first.date_upload = now;
            prefs.last_chapter_url = Some(first.url.clone());
            prefs.last_chapter_date = now;
        }
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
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

fn chapter_name(text: &str) -> String {
    LINK_TEXT_RE.as_ref().map_or_else(
        || text.to_owned(),
        |re| {
            re.captures(text).map_or_else(
                || text.to_owned(),
                |caps| {
                    let number = caps.get(1).map_or("", |m| m.as_str());
                    let title = caps.get(2).map_or("", |m| m.as_str());
                    format!("{number}: {title}")
                },
            )
        },
    )
}

fn chapter_number(href: &str) -> Result<f32, SourceError> {
    let number = URL_RE
        .as_ref()
        .and_then(|re| re.captures(href))
        .and_then(|caps| caps.get(1).map(|m| m.as_str().to_owned()))
        .ok_or_else(|| SourceError::Other(format!("no comic number in {href}")))?;
    number
        .parse::<f32>()
        .map_err(|error| SourceError::Other(format!("invalid chapter number {number}: {error}")))
}

fn parse_chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = selector(r#"div#container a[href^="view.php?comic="]"#)?;
    let mut chapters: Vec<SChapter> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for link in doc.select(&link_sel) {
        let href = link.attr("href").unwrap_or_default();
        let url = strip_domain(&format!("/{href}"));
        if seen.contains(&url) {
            continue;
        }
        seen.push(url.clone());
        let chapter_number = chapter_number(href)?;
        chapters.push(SChapter {
            url,
            name: chapter_name(&jsoup_text(link)),
            number: Some(chapter_number.to_string()),
            chapter_number,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn uri_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.as_bytes() {
        let ch = char::from(*byte);
        if ch.is_ascii_alphanumeric() || URI_ALLOWED.contains(ch) {
            out.push(ch);
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn text_page_url(title: &str, text: &str) -> String {
    format!(
        "http://{TEXT_INTERCEPTOR_HOST}/{}/{}",
        uri_encode(title),
        uri_encode(text)
    )
}

#[async_trait]
impl Source for Questionablecontent {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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
            && let PrefValue::Bool(enabled) = value
            && let Ok(mut prefs) = self.prefs.lock()
        {
            prefs.show_authors_notes = enabled;
        }
        Ok(self.preference_list())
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
            mangas: Vec::new(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = if fetch_details {
            Self::create_manga()
        } else {
            manga.clone()
        };
        let list = if fetch_chapters {
            self.fetch_chapter_list(&manga).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: list,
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
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", chapter.url)))
            .await?
            .success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let doc = Html::parse_document(&response.text());
        let strip_sel = selector("#strip")?;
        let mut pages: Vec<Page> = doc
            .select(&strip_sel)
            .enumerate()
            .map(|(index, element)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, element, "src")),
                music_key: None,
            })
            .collect();
        let show_notes = self
            .prefs
            .lock()
            .is_ok_and(|prefs| prefs.show_authors_notes);
        if show_notes {
            let notes_sel = selector("#newspost")?;
            let notes = doc.select(&notes_sel).next().map(|element| element.html());
            if let Some(notes) = notes.filter(|notes| !notes.is_empty()) {
                let index = i32::try_from(pages.len()).unwrap_or(i32::MAX);
                pages.push(Page {
                    index,
                    url: String::new(),
                    image_url: Some(text_page_url(
                        &format!("Author's Notes from {AUTHOR}"),
                        &notes,
                    )),
                    music_key: None,
                });
            }
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or(SourceError::Unsupported)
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
        if url.starts_with(&format!("http://{TEXT_INTERCEPTOR_HOST}/")) {
            return Err(SourceError::Unsupported);
        }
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
    fn rewrites_chapter_names_from_the_link_text() {
        assert_eq!(
            chapter_name("See #5975: \"DIRECTEMBER: oh no they're cute\" with newspost"),
            "5975: DIRECTEMBER: oh no they're cute"
        );
        assert_eq!(
            chapter_name("See #5974: \"ith newspost"),
            "See #5974: \"ith newspost"
        );
    }

    #[test]
    fn reads_the_chapter_number_from_the_href() {
        assert_eq!(chapter_number("view.php?comic=5975").unwrap(), 5975.0);
        assert_eq!(chapter_number("view.php?comic=12.5").unwrap(), 12.5);
        assert!(chapter_number("comic=12").is_err());
        assert!(chapter_number("view.php?comic=abc").is_err());
    }

    #[test]
    fn keeps_a_relative_chapter_url_relative() {
        assert_eq!(strip_domain("/view.php?comic=5975"), "/view.php?comic=5975");
    }

    #[test]
    fn encodes_text_page_urls_like_android_uri_encode() {
        assert_eq!(
            text_page_url("Author's Notes from Jeph Jacques", "a b"),
            "http://tachiyomi-lib-textinterceptor/Author's%20Notes%20from%20Jeph%20Jacques/a%20b"
        );
    }
}
