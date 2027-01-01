#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.irovedout.com";
const SOURCE_ID: i64 = 8_197_175_895_739_916_188;
const ARCHIVE_URL: &str = "https://www.irovedout.com/archive";
const SERIES_TITLE: &str = "I Roved Out in Search of Truth and Love";
const AUTHOR: &str = "Alexis Flower";
const GENRE: &str = "Fantasy";
const DESCRIPTION: &str = "I ROVED OUT IN SEARCH OF TRUTH AND LOVE is written & illustrated by Alexis Flower.\nIt updates in chunks anywhere between 3 and 30 pages long at least once a month.";
const DATE_PATTERN: &str = "%b %-d, %Y";

static MENU_LINKS: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("#menu-menu > li > a").ok());
static CHAPTER_WRAPS: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".comic-archive-chapter-wrap").ok());
static CHAPTER_TITLE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".comic-archive-chapter").ok());
static CHAPTER_DATES: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".comic-archive-date").ok());
static PAGE_LINKS: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".comic-archive-list-wrap .comic-archive-title > a").ok());
static COMIC_IMAGE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("#comic img").ok());

pub struct IRovedOut {
    info: SourceInfo,
    net: Net,
}

impl IRovedOut {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "I Roved Out".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("I Roved Out ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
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

    async fn book_chapters(
        &self,
        book_url: &str,
        book_number: usize,
        counter: &mut f32,
    ) -> Result<Vec<SChapter>, SourceError> {
        let (doc, _) = self.get_document(book_url.to_owned()).await?;
        let wrap_sel = selector(&CHAPTER_WRAPS, ".comic-archive-chapter-wrap")?;
        let mut chapters = Vec::new();
        for wrap in doc.select(wrap_sel) {
            let title = required_text(wrap, &CHAPTER_TITLE, ".comic-archive-chapter")?;
            let url = first_comic_link(wrap)?;
            let dates = wrap
                .select(selector(&CHAPTER_DATES, ".comic-archive-date")?)
                .last()
                .map_or_else(String::new, jsoup_text);
            chapters.push(SChapter {
                name: format!("Book {book_number}: {title}"),
                url,
                date_upload: parse_date(&dates),
                chapter_number: *counter,
                ..SChapter::default()
            });
            *counter += 1.0;
        }
        Ok(chapters)
    }
}

fn selector(
    selector: &'static LazyLock<Option<Selector>>,
    css: &str,
) -> Result<&'static Selector, SourceError> {
    selector
        .as_ref()
        .ok_or_else(|| SourceError::Other(format!("invalid selector {css}")))
}

fn required_text(
    element: ElementRef<'_>,
    lazy: &'static LazyLock<Option<Selector>>,
    css: &str,
) -> Result<String, SourceError> {
    element
        .select(selector(lazy, css)?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other(format!("missing {css}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn first_comic_link(wrap: ElementRef<'_>) -> Result<String, SourceError> {
    let sel = selector(
        &PAGE_LINKS,
        ".comic-archive-list-wrap .comic-archive-title > a",
    )?;
    wrap.select(sel)
        .next()
        .map(|link| link.attr("href").unwrap_or_default().to_owned())
        .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))
}

fn parse_date(raw: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(raw.trim(), DATE_PATTERN) else {
        return 0;
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .map_or(0, |value| value.timestamp_millis())
}

fn parse_chapter_name(name: &str) -> Option<(i32, &str)> {
    let rest = name.strip_prefix("Book ")?;
    let (number, title) = rest.split_once(": ")?;
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) || title.is_empty() {
        return None;
    }
    Some((number.parse().ok()?, title))
}

fn create_manga() -> SManga {
    SManga {
        url: "/".to_owned(),
        thumbnail_url: Some("https://i.ibb.co/2g7Htwq/irovedout.png".to_owned()),
        title: Some(SERIES_TITLE.to_owned()),
        author: Some(AUTHOR.to_owned()),
        artist: Some(AUTHOR.to_owned()),
        description: Some(DESCRIPTION.to_owned()),
        genre: Some(GENRE.to_owned()),
        status: 1,
        initialized: true,
        ..SManga::default()
    }
}

#[async_trait]
impl Source for IRovedOut {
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
            mangas: vec![create_manga()],
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let matches = SERIES_TITLE
            .to_ascii_lowercase()
            .contains(&query.to_ascii_lowercase())
            || Url::parse(query.trim()).is_ok_and(|u| {
                matches!(u.scheme(), "http" | "https") && u.host_str() == Some("www.irovedout.com")
            });
        Ok(MangasPage {
            mangas: matches.then(create_manga).into_iter().collect(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if manga.url.is_empty() {
            return Err(SourceError::Other(
                "kotlin.UninitializedPropertyAccessException: lateinit property url has not been initialized"
                    .to_owned(),
            ));
        }
        let mut updated_manga = manga;
        updated_manga.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: updated_manga,
                chapters,
                related: None,
            });
        }

        let books: Vec<String> = {
            let (main_page, _) = self.get_document(format!("{BASE_URL}/")).await?;
            let book_sel = selector(&MENU_LINKS, "#menu-menu > li > a")?;
            main_page
                .select(book_sel)
                .filter_map(|link| link.attr("href"))
                .filter(|href| href.starts_with(ARCHIVE_URL))
                .map(str::to_owned)
                .collect()
        };

        let mut counter = 1.0_f32;
        let mut all_chapters = Vec::new();
        for (index, book_url) in books.iter().enumerate() {
            all_chapters.extend(
                self.book_chapters(book_url, index + 1, &mut counter)
                    .await?,
            );
        }
        all_chapters.reverse();
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: all_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga
                .filter(|manga| !manga.url.is_empty())
                .map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let Some((book_number, title)) = parse_chapter_name(&chapter.name) else {
            return Ok(Vec::new());
        };
        let book_url = if book_number == 1 {
            ARCHIVE_URL.to_owned()
        } else {
            format!("{ARCHIVE_URL}-book-{book_number}")
        };
        let (doc, _) = self.get_document(book_url).await?;
        let wrap_sel = selector(&CHAPTER_WRAPS, ".comic-archive-chapter-wrap")?;
        let wrap = doc.select(wrap_sel).find(|wrap| {
            required_text(*wrap, &CHAPTER_TITLE, ".comic-archive-chapter")
                .is_ok_and(|text| text == title)
        });
        let Some(wrap) = wrap else {
            return Ok(Vec::new());
        };
        let page_sel = selector(
            &PAGE_LINKS,
            ".comic-archive-list-wrap .comic-archive-title > a",
        )?;
        Ok(wrap
            .select(page_sel)
            .enumerate()
            .map(|(index, link)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: link.attr("href").unwrap_or_default().to_owned(),
                image_url: None,
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        let (doc, _) = self.get_document(page.url.clone()).await?;
        let sel = selector(&COMIC_IMAGE, "#comic img")?;
        doc.select(sel)
            .next()
            .map(|element| element.attr("src").unwrap_or_default().to_owned())
            .ok_or_else(|| SourceError::Other("missing comic image".to_owned()))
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
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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
    fn chapter_names_split_into_book_and_title() {
        assert_eq!(
            parse_chapter_name("Book 10: 25. Come Again"),
            Some((10, "25. Come Again"))
        );
        assert_eq!(
            parse_chapter_name("Book 1: I Roved Out in Search of Truth and Love"),
            Some((1, "I Roved Out in Search of Truth and Love"))
        );
        assert_eq!(parse_chapter_name("Book x: nope"), None);
        assert_eq!(parse_chapter_name("Book 2: "), None);
        assert_eq!(parse_chapter_name("Chapter 3"), None);
    }

    #[test]
    fn dates_are_midnight_of_the_named_day() {
        assert_ne!(parse_date("Jan 25, 2024"), 0);
        assert_eq!(parse_date("Jan 25, 2024"), parse_date("Jan 25, 2024 "));
        assert_eq!(parse_date("garbage"), 0);
    }

    #[test]
    fn chapters_come_from_each_wrap_and_are_counted_in_order() {
        let doc = Html::parse_document(
            r#"<div class="comic-archive-chapter-wrap">
                 <h3 class="comic-archive-chapter">1. Let It Go</h3>
                 <div class="comic-archive-list-wrap">
                   <div class="comic-list comic-list-1">
                     <span class="comic-archive-date">Jan 25, 2024</span>
                     <span class="comic-archive-title"><a href="/comic/one/">one</a></span>
                   </div>
                   <div class="comic-list comic-list-2">
                     <span class="comic-archive-date">Feb 2, 2024</span>
                     <span class="comic-archive-title"><a href="/comic/two/">two</a></span>
                   </div>
                 </div>
               </div>"#,
        );
        let wraps = doc.select(CHAPTER_WRAPS.as_ref().expect("selector"));
        let wrap = wraps.into_iter().next().expect("wrap");
        assert_eq!(
            required_text(wrap, &CHAPTER_TITLE, ".comic-archive-chapter").expect("title"),
            "1. Let It Go"
        );
        assert_eq!(first_comic_link(wrap).expect("link"), "/comic/one/");
        let last = wrap
            .select(CHAPTER_DATES.as_ref().expect("selector"))
            .last()
            .map(jsoup_text)
            .expect("date");
        assert_eq!(last, "Feb 2, 2024");
    }
}
