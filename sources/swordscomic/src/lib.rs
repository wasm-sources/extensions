#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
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

const BASE_URL: &str = "https://swordscomic.com";
const SOURCE_ID: i64 = 4_098_334_577_101_891_258;
const TITLE: &str = "Swords Comic";
const MANGA_URL: &str = "/archive/pages/";
const THUMBNAIL: &str = "https://swordscomic.com/media/ArgoksEdgeEmote.png";
const DESCRIPTION: &str = "A webcomic about swords and the heroes who wield them";
const TEXT_HOST: &str = "http://tachiyomi-lib-textinterceptor";
const DATE_FORMAT: &str = "%d %b %Y";

static TILES: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("a.archive-tile").ok());
static TITLE_ELEMENT: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("strong").ok());
static DATE_ELEMENT: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("small").ok());
static COMIC_IMAGE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("img#comic-image").ok());

pub struct SwordsComic {
    info: SourceInfo,
    net: Net,
}

impl SwordsComic {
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
}

fn fixed_manga() -> SManga {
    SManga {
        url: MANGA_URL.to_owned(),
        title: Some(TITLE.to_owned()),
        author: Some("Matthew Wills".to_owned()),
        artist: Some("Matthew Wills".to_owned()),
        description: Some(DESCRIPTION.to_owned()),
        thumbnail_url: Some(THUMBNAIL.to_owned()),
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

fn parse_date(value: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(value, DATE_FORMAT) else {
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

fn uri_encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        let character = char::from(byte);
        if character.is_ascii_alphanumeric() || "_-!.~'()*".contains(character) {
            out.push(character);
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn text_page_url(title: &str, text: &str) -> String {
    format!("{TEXT_HOST}/{}/{}", uri_encode(title), uri_encode(text))
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let tiles = selector(&TILES, "a.archive-tile")?;
    let title_element = selector(&TITLE_ELEMENT, "strong")?;
    let date_element = selector(&DATE_ELEMENT, "small")?;
    let mut chapters: Vec<SChapter> = doc
        .select(tiles)
        .map(|tile| {
            let name = tile
                .select(title_element)
                .next()
                .map_or_else(String::new, jsoup_text);
            let date_upload = tile
                .select(date_element)
                .next()
                .map_or(0, |date| parse_date(&jsoup_text(date)));
            SChapter {
                url: strip_domain(&abs_url(base, tile, "href")),
                name,
                date_upload,
                ..SChapter::default()
            }
        })
        .collect();
    chapters.reverse();
    Ok(chapters)
}

fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let image_selector = selector(&COMIC_IMAGE, "img#comic-image")?;
    let Some(image) = doc.select(image_selector).next() else {
        return Ok(Vec::new());
    };
    let image_url = abs_url(base, image, "src");
    let Some(title) = image.attr("title") else {
        return Ok(vec![Page {
            index: 0,
            url: String::new(),
            image_url: Some(image_url),
            music_key: None,
        }]);
    };
    Ok(vec![
        Page {
            index: 0,
            url: String::new(),
            image_url: Some(image_url),
            music_key: None,
        },
        Page {
            index: 1,
            url: String::new(),
            image_url: Some(text_page_url("", title)),
            music_key: None,
        },
    ])
}

#[async_trait]
impl Source for SwordsComic {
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
            mangas: vec![fixed_manga()],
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
            mangas: vec![fixed_manga()],
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        _manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut manga = fixed_manga();
        manga.initialized = true;
        let chapters = if fetch_chapters {
            let (doc, base) = self
                .get_document(format!("{BASE_URL}{}", manga.url))
                .await?;
            parse_chapters(&doc, &base)?
        } else {
            chapters
        };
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
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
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
        parse_pages(&doc, &base)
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
    fn dates_are_read_as_the_start_of_the_day_in_the_local_zone() {
        let expected = Local
            .with_ymd_and_hms(2026, 12, 1, 0, 0, 0)
            .single()
            .expect("local date")
            .timestamp_millis();
        assert_eq!(parse_date("01 Dec 2026"), expected);
        assert_eq!(parse_date("not a date"), 0);
    }

    #[test]
    fn urls_keep_only_path_query_and_fragment() {
        assert_eq!(
            strip_domain("https://swordscomic.com/comic/MLXVI/"),
            "/comic/MLXVI/"
        );
        assert_eq!(strip_domain("/already/relative"), "/already/relative");
    }

    #[test]
    fn text_pages_are_uri_encoded_like_android() {
        assert_eq!(
            text_page_url("", "He collects them to give to the bad children."),
            "http://tachiyomi-lib-textinterceptor//He%20collects%20them%20to%20give%20to%20the%20bad%20children."
        );
        assert_eq!(uri_encode("a-b_c!d.e~f'g(h)i*j"), "a-b_c!d.e~f'g(h)i*j");
        assert_eq!(uri_encode("é &/?"), "%C3%A9%20%26%2F%3F");
    }

    #[test]
    fn page_lists_add_a_text_page_when_the_image_has_a_title() {
        let base = Url::parse("https://swordscomic.com/comic/MLXVI/").expect("base");
        let doc = Html::parse_document(
            r#"<img id="comic-image" src="/media/page.png" title="Line one">"#,
        );
        let pages = parse_pages(&doc, &base).expect("pages");
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages.first().unwrap().image_url.as_deref(),
            Some("https://swordscomic.com/media/page.png")
        );
        assert_eq!(
            pages.get(1).unwrap().image_url.as_deref(),
            Some("http://tachiyomi-lib-textinterceptor//Line%20one")
        );
    }

    #[test]
    fn page_lists_without_a_title_have_one_page() {
        let base = Url::parse("https://swordscomic.com/comic/MLXVI/").expect("base");
        let doc = Html::parse_document(r#"<img id="comic-image" src="/media/page.png">"#);
        let pages = parse_pages(&doc, &base).expect("pages");
        assert_eq!(pages.len(), 1);
    }
}
