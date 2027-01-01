mod filters;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;
use url::form_urlencoded;

use crate::filters::{filter_list, search_query};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://fanfox.net";
const MOBILE_URL: &str = "https://m.fanfox.net";
const SITE_OFFSET_SECS: i32 = 7 * 3600;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

pub struct MangaFox {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl MangaFox {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 6_484_561_431_658_238_800,
                name: "MangaFox".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MangaFox ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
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

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn listing(&self, path: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{path}")).await?;
        parse_listing(&doc, &base)
    }

    fn offset() -> Option<FixedOffset> {
        FixedOffset::east_opt(SITE_OFFSET_SECS)
    }

    fn today_start(&self) -> i64 {
        let Some(offset) = Self::offset() else {
            return 0;
        };
        let now = (self.now)();
        let Some(date) = chrono::DateTime::from_timestamp_millis(now)
            .map(|value| value.with_timezone(&offset).date_naive())
        else {
            return 0;
        };
        date.and_hms_opt(0, 0, 0)
            .and_then(|naive| offset.from_local_datetime(&naive).single())
            .map_or(0, |value| value.timestamp_millis())
    }

    fn parse_chapter_date(&self, text: &str) -> i64 {
        if text.contains("Today") || text.contains(" ago") {
            return self.today_start();
        }
        if text.contains("Yesterday") {
            return self.today_start() - DAY_MS;
        }
        Self::offset().map_or(0, |offset| {
            NaiveDate::parse_from_str(text, "%b %d,%Y")
                .ok()
                .and_then(|date| date.and_hms_opt(0, 0, 0))
                .and_then(|naive| offset.from_local_datetime(&naive).single())
                .map_or(0, |value| value.timestamp_millis())
        })
    }
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split([' ', '\t', '\n', '\r', '\u{c}', '\u{a0}'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs_attr(base: &Url, element: ElementRef<'_>, attr: &str) -> Option<String> {
    element
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| {
            base.join(value)
                .map_or_else(|_| value.to_owned(), |url| url.to_string())
        })
}

fn strip_domain(raw: &str) -> String {
    Url::parse(BASE_URL).map_or_else(
        |_| raw.to_owned(),
        |base| {
            base.host_str()
                .and_then(|host| raw.split_once(host).map(|(_, rest)| rest.to_owned()))
                .unwrap_or_else(|| raw.to_owned())
        },
    )
}

fn manga_from_element(element: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let anchor = element
        .select(&parse_selector("a")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
    let href = abs_attr(base, anchor, "href").unwrap_or_default();
    Ok(SManga {
        url: strip_domain(&href),
        title: anchor.attr("title").map(str::to_owned),
        thumbnail_url: anchor
            .select(&parse_selector("img")?)
            .next()
            .and_then(|image| abs_attr(base, image, "src")),
        ..SManga::default()
    })
}

fn parse_listing(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let items = parse_selector("ul.manga-list-1-list li")?;
    let mut mangas = Vec::new();
    for element in doc.select(&items) {
        mangas.push(manga_from_element(element, base)?);
    }
    let next = parse_selector(".pager-list-left a.active + a + a")?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next).next().is_some(),
    })
}

fn parse_status(text: Option<&str>) -> i32 {
    match text {
        Some(text) if text.contains("Ongoing") => 1,
        Some(text) if text.contains("Completed") => 2,
        _ => 0,
    }
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let container = doc
        .select(&parse_selector(".detail-info-right")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing details".to_owned()))?;
    let authors: Vec<String> = container
        .select(&parse_selector(".detail-info-right-say a")?)
        .map(jsoup_text)
        .collect();
    let genres: Vec<String> = container
        .select(&parse_selector(".detail-info-right-tag-list a")?)
        .map(jsoup_text)
        .collect();
    let description = container
        .select(&parse_selector("p.fullcontent")?)
        .next()
        .map(jsoup_text);
    let status = container
        .select(&parse_selector(".detail-info-right-title-tip")?)
        .next()
        .map(|element| jsoup_text(element));
    let thumbnail_url = doc
        .select(&parse_selector(".detail-info-cover-img")?)
        .next()
        .and_then(|image| abs_attr(base, image, "src"));
    let mut manga = SManga {
        author: Some(authors.join(", ")),
        genre: Some(genres.join(", ")),
        description,
        status: parse_status(status.as_deref()),
        thumbnail_url,
        ..SManga::default()
    };
    if manga.status == 2 {
        manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
    }
    Ok(manga)
}

fn parse_chapters(
    doc: &Html,
    base: &Url,
    date_of: &dyn Fn(&str) -> i64,
) -> Result<Vec<SChapter>, SourceError> {
    let anchors = parse_selector("ul.detail-main-list li a")?;
    let titles = parse_selector(".detail-main-list-main p")?;
    let mut chapters = Vec::new();
    for element in doc.select(&anchors) {
        let href = abs_attr(base, element, "href").unwrap_or_default();
        let name = element
            .select(&titles)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing chapter title".to_owned()))?;
        let date = element
            .select(&titles)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .pop()
            .map_or(0, |text| date_of(&text));
        chapters.push(SChapter {
            url: strip_domain(&href),
            name,
            date_upload: date,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn search_url(base: &str, query: &str, changes: &[FilterChange]) -> String {
    let search = search_query(query, changes);
    let mut url = format!("{base}/search");
    let mut serializer = form_urlencoded::Serializer::new(String::new());
    for (name, value) in &search.params {
        serializer.append_pair(name, value);
    }
    let genres = search
        .genres
        .iter()
        .map(i32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let excluded = search
        .excluded_genres
        .iter()
        .map(i32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    serializer.append_pair("genres", &genres);
    serializer.append_pair("nogenres", &excluded);
    serializer.append_pair("sort", "");
    serializer.append_pair("stype", "1");
    url.push('?');
    url.push_str(&serializer.finish());
    url
}

fn page_url(chapter: &SChapter) -> String {
    format!(
        "{MOBILE_URL}{}",
        chapter.url.replace("/manga/", "/roll_manga/")
    )
}

#[async_trait]
impl Source for MangaFox {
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
        let suffix = if page == 1 {
            String::new()
        } else {
            format!("{page}.html")
        };
        self.listing(&format!("/directory/{suffix}")).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let suffix = if page == 1 {
            String::new()
        } else {
            format!("{page}.html")
        };
        self.listing(&format!("/directory/{suffix}?latest")).await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(search_url(BASE_URL, query, filters)).await?;
        let items = parse_selector("ul.manga-list-4-list li")?;
        let mut mangas = Vec::new();
        for element in doc.select(&items) {
            mangas.push(manga_from_element(element, &base)?);
        }
        let next = parse_selector(".pager-list-left a.active + a + a")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next).next().is_some(),
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(Self::manga_url(&manga)).await?;
        let mut details = parse_details(&doc, &base)?;
        details.initialized = true;
        let date_of = |text: &str| self.parse_chapter_date(text);
        Ok(MangaUpdate {
            manga: details,
            chapters: parse_chapters(&doc, &base, &date_of)?,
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
        let request = Request::get(page_url(chapter)).header("Referer", format!("{MOBILE_URL}/"));
        let response = self.net.send(request).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let images = parse_selector("#viewer img")?;
        Ok(doc
            .select(&images)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: abs_attr(&base, image, "data-original"),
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

    fn source() -> MangaFox {
        MangaFox::new(
            "en",
            Net::Tape("unused".into()),
            Arc::new(|| 1_600_000_000_000),
        )
    }

    #[test]
    fn chapter_dates_use_the_site_offset() {
        let source = source();
        assert_eq!(source.parse_chapter_date("Mar 15,2021"), 1_615_741_200_000);
        assert_eq!(source.parse_chapter_date("nonsense"), 0);
    }

    #[test]
    fn today_and_yesterday_start_at_midnight() {
        let source = source();
        let today = source.today_start();
        assert_eq!((today + i64::from(SITE_OFFSET_SECS) * 1000) % DAY_MS, 0);
        assert_eq!(source.parse_chapter_date("2 hours ago"), today);
        assert_eq!(source.parse_chapter_date("Yesterday"), today - DAY_MS);
    }

    #[test]
    fn page_urls_use_the_mobile_roll_path() {
        let chapter = SChapter {
            url: "/manga/one_piece/v01/c1/1.html".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            page_url(&chapter),
            "https://m.fanfox.net/roll_manga/one_piece/v01/c1/1.html"
        );
    }

    #[test]
    fn search_urls_keep_the_parameter_order() {
        let url = search_url("https://fanfox.net", "love", &[]);
        assert_eq!(
            url,
            "https://fanfox.net/search?title=love&name=&type=0&st=0&author_method=cw&author=&artist_method=cw&artist=&rating_method=eq&rating=&released_method=eq&released=&genres=&nogenres=&sort=&stype=1"
        );
    }
}
