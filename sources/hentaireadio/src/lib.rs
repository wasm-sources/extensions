#[cfg(target_arch = "wasm32")]
mod wasm;

mod filters;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::NaiveDate;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaStats, MangaUpdate, MangasPage, Page, PrefValue,
    Preference, SChapter, SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::rating_from_scale;
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::{Position, Url};

use crate::filters::{GENRE, SORT, STATUS};

const BASE: &str = "https://hentairead.io";
const REFERER: &str = "https://hentairead.io/";
const QUERY_COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'*');
type FilterChoices = &'static [(&'static str, &'static str)];

const SEARCH_FILTERS: &[(i32, &str, FilterChoices)] = &[
    (0, "f%5Bstatus%5D", STATUS),
    (1, "f%5Bsortby%5D", SORT),
    (3, "f%5Bgenres%5D", GENRE),
];

pub struct HentaiReadio {
    info: SourceInfo,
    net: Net,
}

impl HentaiReadio {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            info: SourceInfo {
                id: 1_055_804_712_296_309_124,
                name: "HentaiRead.io".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("HentaiRead.io ({})", lang.to_uppercase()),
                base_url: Some(BASE.to_owned()),
                home_url: Some(BASE.to_owned()),
            },
            net,
        }
    }

    async fn document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let url = Url::parse(&url).map(String::from).unwrap_or(url);
        let response = self
            .net
            .send(Request::get(url).header("Referer", REFERER).header(
                "Accept",
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            ))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let url = Url::parse(&response.url).map_err(|err| SourceError::Other(err.to_string()))?;
        let base = doc
            .select(&selector("base[href]")?)
            .find_map(|el| absolute_url(&url, el, "href"))
            .unwrap_or(url);
        Ok((doc, base))
    }

    async fn listing(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.document(url).await?;
        parse_listing(&doc, &base)
    }

    async fn by_url(&self, url: Url) -> Result<MangasPage, SourceError> {
        if !is_manga_url(&url) {
            return Err(SourceError::Other("Unsupported URL".to_owned()));
        }
        let (doc, base) = self.document(url.to_string()).await?;
        let mut manga = parse_details(&doc, &base)?;
        url[Position::BeforePath..].clone_into(&mut manga.url);
        Ok(MangasPage {
            mangas: vec![manga],
            has_next_page: false,
        })
    }

    async fn fetch(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url).header("Referer", REFERER))
            .await?
            .success()?
            .into_fetched())
    }
}

#[async_trait]
impl Source for HentaiReadio {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            select_filter("Status", STATUS),
            select_filter("Sort By", SORT),
            Filter::Separator {
                name: String::new(),
            },
            select_filter("Genre", GENRE),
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
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(browse_url(page, "top-manga")).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(browse_url(page, "lastest-chap")).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return self.by_url(url).await;
        }
        self.listing(search_url(page, query, filters)?).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(SourceError::Other("getMangaUpdate called with nothing to fetch (fetchDetails=false, fetchChapters=false)".to_owned()));
        }
        let (doc, base) = self.document(format!("{BASE}{}", manga.url)).await?;
        let updated = if fetch_details {
            let mut details = parse_details(&doc, &base)?;
            details.url = manga.url;
            details
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            parse_chapters(&doc)?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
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
            manga.map(|manga| format!("{BASE}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.document(format!("{BASE}{}", chapter.url)).await?;
        Ok(doc
            .select(&selector(".page-chapter img")?)
            .enumerate()
            .map(|(index, img)| {
                let image_url = absolute_url(&base, img, "data-src")
                    .or_else(|| absolute_url(&base, img, "src"));
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url.map_or_else(String::new, Into::into)),
                    music_key: None,
                }
            })
            .collect())
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page.image_url.as_deref().ok_or(SourceError::Unsupported)?;
        let result = self.fetch(url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(result)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch(url).await
    }
}

fn browse_url(page: i32, sort: &str) -> String {
    format!("{BASE}/?act=search&f%5Bstatus%5D=all&f%5Bsortby%5D={sort}&pageNum={page}")
}

fn select_filter(name: &str, choices: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: choices
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

fn search_url(page: i32, query: &str, changes: &[FilterChange]) -> Result<String, SourceError> {
    let mut url = format!("{BASE}/?act=search");
    if !query.trim().is_empty() {
        let encoded = utf8_percent_encode(query, QUERY_COMPONENT);
        let _formatted = write!(url, "&f%5Bkeyword%5D={encoded}");
    }
    for &(position, name, choices) in SEARCH_FILTERS {
        let state = changes
            .iter()
            .rev()
            .filter(|change| change.position == position)
            .find_map(|change| change.select_state)
            .unwrap_or_default();
        let value = usize::try_from(state)
            .ok()
            .and_then(|index| choices.get(index))
            .ok_or_else(|| {
                SourceError::Other(format!(
                    "Invalid filter selection {state} at position {position}"
                ))
            })?
            .1;
        if !value.is_empty() {
            let _formatted = write!(url, "&{name}={value}");
        }
    }
    let _formatted = write!(url, "&pageNum={page}");
    Ok(url)
}

fn is_manga_url(url: &Url) -> bool {
    if url.host_str() != Some("hentairead.io") {
        return false;
    }
    let Some(mut segments) = url.path_segments() else {
        return false;
    };
    let nonblank = |segment| {
        !percent_decode_str(segment)
            .decode_utf8_lossy()
            .trim()
            .is_empty()
    };
    segments.next().is_some_and(nonblank)
        && !segments.next().is_some_and(nonblank)
        && segments.next().is_none()
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|err| SourceError::Other(err.to_string()))
}

fn absolute_url(base: &Url, element: ElementRef<'_>, attr: &str) -> Option<Url> {
    let value = element.attr(attr)?.trim();
    if value.is_empty() {
        return None;
    }
    base.join(value).ok()
}

fn strip_domain(raw: &str) -> String {
    Url::parse(raw).map_or_else(
        |_| raw.to_owned(),
        |url| url[Position::BeforePath..].to_owned(),
    )
}

fn text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn missing(css: &str) -> SourceError {
    SourceError::Other(format!("Missing {css}"))
}

fn parse_listing(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let (card, tip, title, cover, next) = (
        selector("div.card")?,
        selector(".jtip")?,
        selector(".title-manga a")?,
        selector("img.card-img-top")?,
        selector("ul.pagination li.page-item a.page-link")?,
    );
    let mangas = doc
        .select(&card)
        .filter(|card| card.select(&tip).next().is_some())
        .map(|card| {
            let anchor = card
                .select(&title)
                .next()
                .ok_or_else(|| missing(".title-manga a"))?;
            let mut manga = manga_with_title(text(anchor));
            manga.url = strip_domain(anchor.attr("href").unwrap_or_default());
            manga.thumbnail_url = card
                .select(&cover)
                .next()
                .map(|img| absolute_url(base, img, "src").map_or_else(String::new, Into::into));
            Ok(manga)
        })
        .collect::<Result<Vec<_>, SourceError>>()?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next).any(|link| text(link).contains('»')),
    })
}

fn manga_with_title(title: String) -> SManga {
    SManga {
        url: String::new(),
        title: Some(title),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        thumbnail_url: None,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = doc
        .select(&selector("h1.title-detail")?)
        .next()
        .ok_or_else(|| missing("h1.title-detail"))?;
    let mut manga = manga_with_title(text(title));
    manga.author = doc
        .select(&selector(".author p.col-8")?)
        .next()
        .map(text)
        .filter(|name| !name.to_lowercase().contains("updating"));
    manga.status = match doc
        .select(&selector(".status p.col-8")?)
        .next()
        .map(text)
        .map(|status| status.to_lowercase())
        .as_deref()
    {
        Some("complete" | "completed") => 2,
        Some("in process" | "ongoing") => 1,
        Some("pause" | "on hiatus") => 6,
        _ => 0,
    };
    manga.genres = doc
        .select(&selector(".kind p.col-8 a")?)
        .map(text)
        .filter(|g| !g.is_empty())
        .collect();
    let mut desc = MarkdownDescription::default();
    if let Some(summary) = doc.select(&selector("#summary_shortened")?).next() {
        desc.description_html(&summary.inner_html(), base.as_str(), false);
    }
    manga.description = desc.build();
    manga.thumbnail_url = doc
        .select(&selector(".col-image img")?)
        .next()
        .map(|img| absolute_url(base, img, "src").map_or_else(String::new, Into::into));
    manga.alt_titles = doc
        .select(&selector(".other-name")?)
        .next()
        .map_or_default(|el| {
            text(el)
                .split('|')
                .map(|part| part.trim().to_owned())
                .filter(|part| !part.is_empty() && !part.to_lowercase().contains("updating"))
                .collect()
        });
    let rating_val = doc
        .select(&selector("[itemprop=ratingValue]")?)
        .next()
        .and_then(|el| text(el).parse::<f64>().ok())
        .filter(|&v| v > 0.0);
    let best_rating = doc
        .select(&selector("[itemprop=bestRating]")?)
        .next()
        .and_then(|el| text(el).parse::<f64>().ok())
        .unwrap_or(5.0);
    let rating_count = doc
        .select(&selector("[itemprop=ratingCount]")?)
        .next()
        .and_then(|el| text(el).parse::<i32>().ok());
    manga.rating = rating_val.and_then(|v| rating_from_scale(v, best_rating, rating_count));
    let li_sel = selector("li")?;
    let eye_sel = selector("p.name i.fa-eye")?;
    let col_sel = selector("p.col-8")?;
    let views = doc
        .select(&li_sel)
        .find(|li| li.select(&eye_sel).next().is_some())
        .and_then(|li| li.select(&col_sel).next())
        .and_then(|el| text(el).replace(',', "").parse::<i64>().ok())
        .filter(|&v| v > 0);
    manga.stats = MangaStats {
        views,
        likes: None,
        followers: None,
    };
    manga.initialized = true;
    Ok(manga)
}

fn parse_chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let chapter = selector(
        "ul#list_chapter_id_detail li.wp-manga-chapter, ul.version-chap li.wp-manga-chapter",
    )?;
    let anchor = selector("a")?;
    let date = selector(".chapter-release-date i")?;
    doc.select(&chapter)
        .map(|element| {
            let link = element
                .select(&anchor)
                .next()
                .ok_or_else(|| missing("chapter link"))?;
            Ok(SChapter {
                url: strip_domain(link.attr("href").unwrap_or_default()),
                name: text(link),
                chapter_number: -1.0,
                scanlator: None,
                date_upload: element
                    .select(&date)
                    .next()
                    .and_then(|el| parse_date(&text(el)))
                    .unwrap_or_default(),
                memo: Map::new(),
                ..Default::default()
            })
        })
        .collect()
}

fn parse_date(date: &str) -> Option<i64> {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let (month, rest) = date.trim().split_once(' ')?;
    let (day, year) = rest.split_once(", ")?;
    let month = u32::try_from(MONTHS.iter().position(|&value| value == month)?).ok()? + 1;
    let day = day.parse::<u32>().ok()?;
    let year_num = year.parse::<i32>().ok()?;
    if !(1..=31).contains(&day) || year_num <= 0 || year.len() < 4 {
        return None;
    }
    (1..=day)
        .rev()
        .find_map(|day| NaiveDate::from_ymd_opt(year_num, month, day))?
        .and_hms_opt(0, 0, 0)
        .map(|date| date.and_utc().timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_use_utc_and_java_smart_day_resolution() {
        assert_eq!(parse_date("January 2, 1970"), Some(86_400_000));
        assert_eq!(
            parse_date("February 31, 2024"),
            parse_date("February 29, 2024")
        );
        assert_eq!(parse_date("February 32, 2024"), None);
        assert_eq!(parse_date("february 1, 2024"), None);
    }

    #[test]
    fn query_encoding_preserves_parameter_order_and_spaces() {
        assert_eq!(
            search_url(3, "A + B/~", &[]).unwrap(),
            format!(
                "{BASE}/?act=search&f%5Bkeyword%5D=A%20%2B%20B%2F%7E&f%5Bstatus%5D=all&f%5Bsortby%5D=lastest-chap&pageNum=3"
            ),
        );
        assert!(browse_url(3, "hot").ends_with("f%5Bstatus%5D=all&f%5Bsortby%5D=hot&pageNum=3"));
    }
}
