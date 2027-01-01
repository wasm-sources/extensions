mod filters;
mod html;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::{SearchParams, filter_list, search_params};
use crate::html::{abs_url, doc_base_url, jsoup_text, meta, parse_selector, strip_domain};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://themanga.site";

pub struct TheManga {
    info: SourceInfo,
    net: Net,
}

impl TheManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 4_154_955_713_546_598_190,
                name: "TheManga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("TheManga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn search_page(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url.to_owned()).await?;
        parse_manga_list(&doc, &base)
    }

    fn page_request_url(chapter: &SChapter) -> String {
        if chapter.url.contains("/chapter/") {
            return Self::chapter_url(chapter);
        }
        let segments: Vec<&str> = chapter
            .url
            .split('/')
            .filter(|segment| !segment.is_empty())
            .collect();
        let manga_slug = segments.get(1).copied().unwrap_or_default();
        let number = segments
            .get(2)
            .copied()
            .unwrap_or_default()
            .trim_start_matches("chapter-")
            .replace('-', ".");
        let formatted = match number.find('.') {
            Some(index) => {
                let mut padded = number.clone();
                while padded.len() < index + 3 {
                    padded.push('0');
                }
                padded
            }
            None => format!("{number}.00"),
        };
        format!("{BASE_URL}/manga/{manga_slug}/chapter/{formatted}")
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    pub async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
        if segments.len() < 2 || *segments.first().ok_or(SourceError::NotFound)? != "manga" {
            return Ok(None);
        }
        let slug = *segments.get(1).ok_or(SourceError::NotFound)?;
        if slug.is_empty() {
            return Ok(None);
        }
        let manga_url = format!("/manga/{slug}");
        let (doc, base) = self.get_doc(format!("{BASE_URL}{manga_url}?all=1")).await?;
        if doc.select(&parse_selector(".hero-title")?).next().is_none() {
            return Ok(None);
        }
        let mut manga = parse_details(&doc, &base)?;
        manga.url = manga_url;
        manga.initialized = true;
        Ok(Some(manga))
    }
}

fn listing_card(
    element: ElementRef<'_>,
    base: &Url,
    title_sel: &Selector,
    img_sel: &Selector,
) -> Option<SManga> {
    let title = jsoup_text(element.select(title_sel).next()?);
    let thumbnail = element
        .select(img_sel)
        .next()
        .map(|img| abs_url(base, img, "src"));
    Some(SManga {
        url: strip_domain(element.attr("href").unwrap_or_default()),
        title: Some(title),
        thumbnail_url: thumbnail,
        ..SManga::default()
    })
}

fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cards = parse_selector("a.card, a.manga-card")?;
    let titles = parse_selector(".card-title")?;
    let images = parse_selector("img")?;
    let mangas = doc
        .select(&cards)
        .filter_map(|element| listing_card(element, base, &titles, &images))
        .collect();
    let next = parse_selector(".explore-pagination__btn[rel=next], a[rel=next]")?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next).next().is_some(),
    })
}

fn status_from(text: &str) -> i32 {
    match text.to_lowercase().as_str() {
        "ongoing" => 1,
        "completed" => 2,
        _ => 0,
    }
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = doc
        .select(&parse_selector(".hero-title")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("Missing title".to_owned()))?;
    let description = doc
        .select(&parse_selector(".synopsis-text")?)
        .next()
        .map(jsoup_text);
    let thumbnail_url = doc
        .select(&parse_selector(".hero-cover img")?)
        .next()
        .map(|img| abs_url(base, img, "src"));
    let status = doc
        .select(&parse_selector(".hero-status-badge")?)
        .next()
        .map_or(0, |badge| status_from(&jsoup_text(badge)));
    let mut genres: Vec<String> = doc
        .select(&parse_selector(".meta-pill-row .meta-pill")?)
        .map(jsoup_text)
        .collect();
    if let Some(kind) = meta(doc, "Type").filter(|kind| !kind.trim().is_empty()) {
        genres.push(kind);
    }
    Ok(SManga {
        title: Some(title),
        author: meta(doc, "Author"),
        artist: meta(doc, "Artist"),
        description,
        thumbnail_url,
        status,
        genre: Some(genres.join(", ")),
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let rows = parse_selector(".chapter-row")?;
    let titles = parse_selector(".chapter-title")?;
    let times = parse_selector("[data-local-time]")?;
    doc.select(&rows)
        .map(|row| {
            let name = row
                .select(&titles)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("Missing chapter name".to_owned()))?;
            let date = row
                .select(&times)
                .next()
                .and_then(|element| element.attr("data-local-time"))
                .map_or(0, parse_instant);
            Ok(SChapter {
                url: strip_domain(row.attr("data-href").unwrap_or_default()),
                name,
                date_upload: date,
                ..SChapter::default()
            })
        })
        .collect()
}

fn parse_instant(raw: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

fn encode_query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'!' | b'\'' | b'(' | b')' | b'*' | b'-' | b'.' | b'_' | b'~'
            )
        {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn search_url(page: i32, query: &str, params: &SearchParams) -> String {
    let mut url = format!(
        "{BASE_URL}/explore?q={}&page={page}",
        encode_query_value(query)
    );
    let pairs = [
        ("status", params.status.as_str()),
        ("genre", params.genre.as_str()),
    ]
    .into_iter()
    .chain(
        params
            .others
            .iter()
            .map(|(name, value)| (*name, value.as_str())),
    );
    for (name, value) in pairs {
        if value.trim().is_empty() {
            continue;
        }
        url.push('&');
        url.push_str(name);
        url.push('=');
        url.push_str(&encode_query_value(value));
    }
    url
}

fn page_images(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    doc.select(&parse_selector("img.page-img")?)
        .enumerate()
        .map(|(index, image)| {
            Ok(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(base, image, "src")),
                music_key: None,
            })
        })
        .collect()
}

#[async_trait]
impl Source for TheManga {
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
        self.search_page(&format!("{BASE_URL}/?q=&sort=popular&page={page}"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_page(&format!("{BASE_URL}/?q=&sort=latest_update&page={page}"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let params = search_params(filters);
        self.search_page(&search_url(page, query, &params)).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self
            .get_doc(format!("{BASE_URL}{}?all=1", manga.url))
            .await?;
        let mut details = parse_details(&doc, &base)?;
        details.url.clone_from(&manga.url);
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: parse_chapters(&doc)?,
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
        let (doc, base) = self.get_doc(Self::page_request_url(chapter)).await?;
        page_images(&doc, &base)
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
    use crate::filters::SearchParams;

    #[test]
    fn search_urls_follow_the_original_parameter_order() {
        let params = SearchParams {
            status: "ongoing".to_owned(),
            genre: "action".to_owned(),
            others: vec![("year", "2024".to_owned())],
        };
        assert_eq!(
            search_url(1, "", &params),
            "https://themanga.site/explore?q=&page=1&status=ongoing&genre=action&year=2024"
        );
        let blank = SearchParams {
            status: String::new(),
            genre: String::new(),
            others: Vec::new(),
        };
        assert_eq!(
            search_url(2, "love", &blank),
            "https://themanga.site/explore?q=love&page=2"
        );
    }

    #[test]
    fn query_values_use_okhttp_percent_encoding() {
        assert_eq!(encode_query_value("martial arts"), "martial%20arts");
        assert_eq!(encode_query_value("a+b"), "a%2Bb");
        assert_eq!(encode_query_value("plain"), "plain");
    }

    #[test]
    fn old_madara_chapter_urls_are_rewritten() {
        let chapter = SChapter {
            url: "/manga/some-manga/chapter-12-5".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            TheManga::page_request_url(&chapter),
            "https://themanga.site/manga/some-manga/chapter/12.50"
        );
        let new = SChapter {
            url: "/manga/martial-peak/chapter/3862.00".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            TheManga::page_request_url(&new),
            "https://themanga.site/manga/martial-peak/chapter/3862.00"
        );
        let plain = SChapter {
            url: "/manga/some-manga/chapter-12".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            TheManga::page_request_url(&plain),
            "https://themanga.site/manga/some-manga/chapter/12.00"
        );
    }

    #[test]
    fn status_badges_map_to_tachiyomi_constants() {
        assert_eq!(status_from("Ongoing"), 1);
        assert_eq!(status_from("completed"), 2);
        assert_eq!(status_from("Hiatus"), 0);
    }
}
