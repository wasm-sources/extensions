#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hdporncomics.com";
const SOURCE_ID: i64 = 6_702_817_541_121_796_440;
const NAME: &str = "HD Porn Comics";
const MANHWA: &str = "manhwa";
const TYPE_POSITION: i32 = 1;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

static TITLE_SUFFIX_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(\s+comic porn|\s*(NEW\s*)?\(\s*Manhwa Porn\s*\))\s*$").ok());
static DATE_MODIFIED_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#""dateModified":"([^"]+)""#).ok());

pub struct HDPornComics {
    info: SourceInfo,
    net: Net,
}

impl HDPornComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((document, base))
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

fn npe() -> SourceError {
    SourceError::Other("java.lang.NullPointerException: null".to_owned())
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

fn clean_title(title: &str) -> String {
    TITLE_SUFFIX_RE.as_ref().map_or_else(
        || title.to_owned(),
        |re| re.replace_all(title, "").into_owned(),
    )
}

fn text_items(document: &Html, css: &str, distinct: bool) -> Result<Vec<String>, SourceError> {
    let mut seen = HashSet::new();
    let mut texts = Vec::new();
    for element in document.select(&selector(css)?) {
        let text = jsoup_text(element);
        if distinct && !seen.insert(text.clone()) {
            continue;
        }
        texts.push(text);
    }
    Ok(texts)
}

fn text_list(document: &Html, css: &str, distinct: bool) -> Result<String, SourceError> {
    Ok(text_items(document, css, distinct)?.join(", "))
}

fn list_url(path: &str, page: i32) -> String {
    if page > 1 {
        format!("{BASE_URL}/{path}page/{page}/")
    } else {
        format!("{BASE_URL}/{path}")
    }
}

fn manga_list(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_selector = selector("div[id^=\"post-\"].hentry")?;
    let link_selector = selector("a[href]")?;
    let title_selector = selector("h2")?;
    let image_selector = selector("img")?;
    let next_selector = selector("a.next")?;
    let mut mangas = Vec::new();
    for card in document.select(&card_selector) {
        let link = card.select(&link_selector).next().ok_or_else(npe)?;
        let title = card.select(&title_selector).next().ok_or_else(npe)?;
        let thumbnail_url = card
            .select(&image_selector)
            .next()
            .map(|image| abs_url(base, image, "src"));
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(clean_title(&jsoup_text(title))),
            thumbnail_url,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: document.select(&next_selector).next().is_some(),
    })
}

fn comic_details(document: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = document.select(&selector("h1")?).next().ok_or_else(npe)?;
    let title = clean_title(&jsoup_text(title));
    let author = text_list(document, "a[href*=\"/artist/\"][rel=\"tag\"]", true)?;
    let genres = text_items(document, "a[href*=\"/tag/\"][rel=\"tag\"]", false)?;
    let thumbnail_url = document
        .select(&selector("figure[itemprop=\"associatedMedia\"] img")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    let lower = title.to_lowercase();
    let ongoing = lower.contains("ongoing") || lower.contains("updated");
    Ok(SManga {
        title: Some(title),
        author: Some(author),
        genres,
        thumbnail_url,
        status: if ongoing { 1 } else { 2 },
        update_strategy: if ongoing {
            UpdateStrategy::AlwaysUpdate
        } else {
            UpdateStrategy::OnlyFetchOnce
        },
        ..SManga::default()
    })
}

fn manhwa_details(document: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = document.select(&selector("h1")?).next().ok_or_else(npe)?;
    let title = clean_title(&jsoup_text(title));
    let author = text_list(document, "a[href*=\"/manhwa_author/\"]", false)?;
    let artist = text_list(document, "a[href*=\"/manhwa_artist/\"]", false)?;
    let description = document
        .select(&selector("#summary")?)
        .next()
        .map(jsoup_text);
    let thumbnail_url = document
        .select(&selector("img[src*=\"/cover/\"]")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    Ok(SManga {
        title: Some(title),
        author: Some(author),
        artist: Some(artist),
        description,
        thumbnail_url,
        original_language: Some("ko".to_owned()),
        ..SManga::default()
    })
}

fn parse_instant(date: Option<&str>) -> i64 {
    let Some(date) = date else {
        return 0;
    };
    DateTime::parse_from_rfc3339(date).map_or(0, |instant| instant.timestamp_millis())
}

fn parse_chapter_date(date: Option<&str>) -> i64 {
    let Some(date) = date else {
        return 0;
    };
    NaiveDate::parse_from_str(date.trim(), "%b %d, %y")
        .ok()
        .and_then(|naive| naive.and_hms_opt(0, 0, 0))
        .map_or(0, |midnight| midnight.and_utc().timestamp_millis())
}

fn manhwa_chapters(document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let row_selector = selector("#allChapters > div")?;
    let link_selector = selector("a")?;
    let date_selector = selector("span")?;
    let mut chapters = Vec::new();
    for row in document.select(&row_selector) {
        let link = row.select(&link_selector).next().ok_or_else(npe)?;
        let date = row.select(&date_selector).next().map(jsoup_text);
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name: jsoup_text(link),
            date_upload: parse_chapter_date(date.as_deref()),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

#[async_trait]
impl Source for HDPornComics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Text search isn't available on this site, use the filters".to_owned(),
            },
            Filter::Select {
                name: "Type".to_owned(),
                values: vec!["Comics".to_owned(), "Manhwa".to_owned()],
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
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
        let (document, base) = self.get_doc(&list_url("", page)).await?;
        manga_list(&document, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&list_url("", page))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut().append_pair("sort", "update");
        let (document, base) = self.get_doc(url.as_str()).await?;
        manga_list(&document, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let manhwa = filters
            .iter()
            .find(|change| change.position == TYPE_POSITION)
            .and_then(|change| change.select_state)
            == Some(1);
        let path = if manhwa {
            format!("{MANHWA}/")
        } else {
            String::new()
        };
        let (document, base) = self.get_doc(&list_url(&path, page)).await?;
        manga_list(&document, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        if manga.url.starts_with(&format!("/{MANHWA}/")) {
            let chapters = manhwa_chapters(&document, &base)?;
            let mut details = manhwa_details(&document, &base)?;
            details.url = manga.url;
            details.initialized = true;
            return Ok(MangaUpdate {
                manga: details,
                chapters,
                related: None,
            });
        }
        let modified = document
            .select(&selector("script.yoast-schema-graph")?)
            .next()
            .map(|script| script.text().collect::<String>())
            .and_then(|data| {
                DATE_MODIFIED_RE
                    .as_ref()
                    .and_then(|re| re.captures(&data))
                    .and_then(|captures| captures.get(1).map(|group| group.as_str().to_owned()))
            });
        let chapter = SChapter {
            url: manga.url.clone(),
            name: "Chapter".to_owned(),
            date_upload: parse_instant(modified.as_deref()),
            ..SChapter::default()
        };
        let mut details = comic_details(&document, &base)?;
        details.url = manga.url;
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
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
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let mut images = Vec::new();
        if chapter.url.starts_with(&format!("/{MANHWA}/")) {
            for image in document.select(&selector("#imageContainer img")?) {
                images.push(abs_url(&base, image, "src"));
            }
        } else {
            for link in document.select(&selector(
                "figure[itemprop=\"associatedMedia\"] a[itemprop=\"contentUrl\"]",
            )?) {
                images.push(abs_url(&base, link, "href"));
            }
        }
        Ok(images
            .iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url.clone()),
                music_key: None,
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
    fn titles_lose_their_porn_suffixes() {
        assert_eq!(
            clean_title("Granger’s Late Again comic porn"),
            "Granger’s Late Again"
        );
        assert_eq!(
            clean_title("Cleaning Service (Manhwa Porn)"),
            "Cleaning Service"
        );
        assert_eq!(clean_title("Dirty Talk New (Manhwa Porn)"), "Dirty Talk");
        assert_eq!(clean_title("Plain title"), "Plain title");
    }

    #[test]
    fn listing_urls_carry_the_path_and_page() {
        assert_eq!(list_url("", 1), "https://hdporncomics.com/");
        assert_eq!(list_url("", 2), "https://hdporncomics.com/page/2/");
        assert_eq!(list_url("manhwa/", 1), "https://hdporncomics.com/manhwa/");
        assert_eq!(
            list_url("tag/test/", 2),
            "https://hdporncomics.com/tag/test/page/2/"
        );
    }

    #[test]
    fn chapter_dates_parse_as_utc_midnights() {
        assert_eq!(parse_chapter_date(Some("Dec 03, 26")), 1_796_256_000_000);
        assert_eq!(parse_chapter_date(Some("nonsense")), 0);
        assert_eq!(parse_chapter_date(None), 0);
    }
}
