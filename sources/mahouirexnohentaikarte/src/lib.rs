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
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mahouirexnohentaikarte.com";
const SOURCE_ID: i64 = 1_698_910_827_692_369_662;
const TITLE: &str = "Mahouirexnohentaikarte";
const MANGA_URL: &str = "/manga/mahoui-rex-no-hentai-karte/";
const MANGA_TITLE: &str = "Mahoui Rex no Hentai Karte";
const DATE_FORMAT: &str = "%Y-%m-%d";

static TITLE_ELEMENT: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("h1").ok());
static PICTURE_IMAGE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("picture img").ok());
static INFO_ROWS: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("dl div").ok());
static INFO_TERM: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("dt").ok());
static INFO_VALUE: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("dd").ok());
static ALT_TITLE: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("h1 + p").ok());
static GENRES: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("h1 ~ ul li").ok());
static SYNOPSIS: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse(".synopsis").ok());
static CHAPTER_LINKS: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("#chapters ol > li > a").ok());
static CHAPTER_TITLE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("span span").ok());
static CHAPTER_TIME: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("time").ok());
static PAGE_IMAGES: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(r#"img[src*="/storage/manga/chapter-"]"#).ok());

pub struct Mahouirexnohentaikarte {
    info: SourceInfo,
    net: Net,
}

impl Mahouirexnohentaikarte {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: TITLE.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{TITLE} ({})", lang.to_uppercase()),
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

    async fn details(&self) -> Result<(Html, Url), SourceError> {
        self.get_document(format!("{BASE_URL}/")).await
    }
}

fn single_manga() -> SManga {
    SManga {
        url: MANGA_URL.to_owned(),
        title: Some(MANGA_TITLE.to_owned()),
        thumbnail_url: Some(format!("{BASE_URL}/storage/manga/cover.webp")),
        ..SManga::default()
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

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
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

fn info_value(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let rows = selector(&INFO_ROWS, "dl div")?;
    let term = selector(&INFO_TERM, "dt")?;
    let value = selector(&INFO_VALUE, "dd")?;
    for row in doc.select(rows) {
        let matches = row.select(term).next().is_some_and(|term| {
            own_text(term)
                .to_lowercase()
                .contains(&label.to_lowercase())
        });
        if matches {
            return Ok(row.select(value).next().map(jsoup_text));
        }
    }
    Ok(None)
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let mut manga = single_manga();
    manga.title = Some(
        doc.select(selector(&TITLE_ELEMENT, "h1")?)
            .next()
            .map_or_else(String::new, jsoup_text),
    );
    if let Some(image) = doc.select(selector(&PICTURE_IMAGE, "picture img")?).next() {
        let thumbnail = abs_url(base, image, "src");
        if !thumbnail.is_empty() {
            manga.thumbnail_url = Some(thumbnail);
        }
    }
    manga.author = info_value(doc, "Author")?;
    manga.genre = Some(
        doc.select(selector(&GENRES, "h1 ~ ul li")?)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", "),
    );
    manga.status = match info_value(doc, "Status")?.map(|status| status.to_lowercase()) {
        Some(status) if status == "on going" || status == "ongoing" => 1,
        Some(status) if status == "completed" => 2,
        Some(status) if status == "hiatus" => 3,
        _ => 0,
    };
    let mut description = doc
        .select(selector(&SYNOPSIS, ".synopsis")?)
        .next()
        .map_or_else(String::new, jsoup_text);
    if let Some(alternative) = doc.select(selector(&ALT_TITLE, "h1 + p")?).next() {
        let alt = jsoup_text(alternative);
        description.push_str("\n\nAlternative titles: ");
        description.push_str(&alt);
        if !alt.trim().is_empty() {
            manga.alt_titles.push(alt);
        }
    }
    manga.description = Some(description.trim().to_owned());
    Ok(manga)
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let links = selector(&CHAPTER_LINKS, "#chapters ol > li > a")?;
    let title = selector(&CHAPTER_TITLE, "span span")?;
    let time = selector(&CHAPTER_TIME, "time")?;
    Ok(doc
        .select(links)
        .map(|link| {
            let name = link
                .attr("title")
                .filter(|title| !title.is_empty())
                .map_or_else(
                    || {
                        link.select(title)
                            .next()
                            .map_or_else(String::new, jsoup_text)
                    },
                    str::to_owned,
                );
            SChapter {
                url: strip_domain(&abs_url(base, link, "href")),
                name,
                date_upload: link
                    .select(time)
                    .next()
                    .and_then(|time| time.attr("datetime"))
                    .map_or(0, parse_date),
                ..SChapter::default()
            }
        })
        .collect())
}

fn parse_date(value: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(value.trim(), DATE_FORMAT) else {
        return 0;
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Local
        .from_local_datetime(&midnight)
        .single()
        .map_or(0, |local| local.timestamp_millis())
}

#[async_trait]
impl Source for Mahouirexnohentaikarte {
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
            mangas: vec![single_manga()],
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
        let mangas = vec![single_manga()]
            .into_iter()
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .is_some_and(|title| title.to_lowercase().contains(&query.to_lowercase()))
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        _manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.details().await?;
        let mut manga = parse_details(&doc, &base)?;
        manga.initialized = true;
        let chapters = parse_chapters(&doc, &base)?;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        _manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            Some(BASE_URL.to_owned()),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self
            .get_document(format!("{BASE_URL}{}", chapter.url))
            .await?;
        let images = selector(&PAGE_IMAGES, r#"img[src*="/storage/manga/chapter-"]"#)?;
        Ok(doc
            .select(images)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "src")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_the_start_of_the_local_day() {
        let expected = Local
            .with_ymd_and_hms(2026, 11, 17, 0, 0, 0)
            .single()
            .expect("local date")
            .timestamp_millis();
        assert_eq!(parse_date("2026-11-17"), expected);
        assert_eq!(parse_date("2026-11-17T00:00:00"), 0);
    }

    #[test]
    fn info_values_match_the_label_of_the_term() {
        let doc = Html::parse_document(
            r"<dl><div><dt>Author</dt><dd>Motomi Daisuke</dd></div>
            <div><dt>Status</dt><dd>on going</dd></div></dl>",
        );
        assert_eq!(
            info_value(&doc, "Author").expect("author"),
            Some("Motomi Daisuke".to_owned())
        );
        assert_eq!(
            info_value(&doc, "Status").expect("status"),
            Some("on going".to_owned())
        );
        assert_eq!(info_value(&doc, "Type").expect("type"), None);
    }

    #[test]
    fn chapter_names_fall_back_to_the_inner_span() {
        let base = Url::parse(BASE_URL).expect("base");
        let doc = Html::parse_document(
            r#"<section id="chapters"><ol><li><a href="https://example.com/manga/x/chapter-1">
            <span><span>Chapter 1: Slime</span></span>
            <span><time datetime="2024-12-26">Dec 26, 2024</time><span>10 views</span></span>
            </a></li></ol></section>"#,
        );
        let chapters = parse_chapters(&doc, &base).expect("chapters");
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().name, "Chapter 1: Slime");
        assert_eq!(chapters.first().unwrap().url, "/manga/x/chapter-1");
        assert_eq!(chapters.first().unwrap().chapter_number, -1.0);
    }
}
