#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://comichubfree.com";
const SOURCE_ID: i64 = 2_310_489_567_413_492_709;
const DATE_FORMAT: &str = "%d-%b-%Y";
const ZONE_OFFSET_SECS: i32 = 7 * 3600;

pub struct ComicHubFree {
    info: SourceInfo,
    net: Net,
}

impl ComicHubFree {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ComicHubFree".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("ComicHubFree ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    async fn parse_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        parse_popular(&doc, &base)
    }

    async fn collect_chapters(
        &self,
        chapters: &mut Vec<SChapter>,
        mut next: Option<String>,
    ) -> Result<(), SourceError> {
        while let Some(url) = next {
            let (rows, following) = {
                let (doc, base) = self.get_doc(&url).await?;
                parse_chapter_page(&doc, &base)?
            };
            chapters.extend(rows);
            next = following;
        }
        Ok(())
    }
}

fn parse_date(raw: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(raw.trim(), DATE_FORMAT) else {
        return 0;
    };
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    let Some(zone) = FixedOffset::east_opt(ZONE_OFFSET_SECS) else {
        return 0;
    };
    zone.from_local_datetime(&naive)
        .single()
        .map_or(0, |dt| dt.timestamp_millis())
}

fn image_attr(base: &Url, element: ElementRef<'_>) -> String {
    if element.attr("data-src").is_some() {
        abs_url(base, element, "data-src")
    } else {
        abs_url(base, element, "src")
    }
}

fn parse_popular(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let box_sel = selector(".movie-list-index > .cartoon-box")?;
    let detail_sel = selector(".detail")?;
    let link_sel = selector("a")?;
    let title_sel = selector("h3")?;
    let img_sel = selector("img")?;
    let next_sel = selector("ul.pagination a[rel=next]:not(hidden)")?;
    let mut mangas = Vec::new();
    for element in doc.select(&box_sel) {
        if element.select(&detail_sel).next().is_none() {
            continue;
        }
        let link = element
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing entry link".to_owned()))?;
        let title = element
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing entry title".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(title)),
            thumbnail_url: element
                .select(&img_sel)
                .next()
                .map(|img| image_attr(base, img)),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

fn parse_chapter_page(
    doc: &Html,
    base: &Url,
) -> Result<(Vec<SChapter>, Option<String>), SourceError> {
    let modern_sel = selector("section.episode-list a.m-chapters__link")?;
    let title_sel = selector("span.m-chapters__title")?;
    let modern_date_sel = selector("time.m-chapters__date")?;
    let next_sel = selector("ul.pagination a[rel=next]:not(hidden)")?;
    let mut chapters = Vec::new();
    for link in doc.select(&modern_sel) {
        let date = link
            .select(&modern_date_sel)
            .next()
            .map_or_else(String::new, jsoup_text);
        let name = link
            .select(&title_sel)
            .next()
            .map_or_else(|| jsoup_text(link), jsoup_text);
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name,
            date_upload: parse_date(&date),
            ..SChapter::default()
        });
    }
    if chapters.is_empty() {
        let row_sel = selector("div.episode-list > div > table > tbody > tr")?;
        let link_sel = selector("a")?;
        let date_sel = selector("td:last-of-type")?;
        for row in doc.select(&row_sel) {
            let link = row
                .select(&link_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
            let date = row
                .select(&date_sel)
                .map(jsoup_text)
                .collect::<Vec<_>>()
                .join(" ");
            chapters.push(SChapter {
                url: strip_domain(&abs_url(base, link, "href")),
                name: jsoup_text(link),
                date_upload: parse_date(&date),
                ..SChapter::default()
            });
        }
    }
    let next = doc
        .select(&next_sel)
        .next()
        .map(|link| abs_url(base, link, "href"))
        .filter(|next| !next.is_empty());
    Ok((chapters, next))
}

fn next_dd(element: ElementRef<'_>) -> Option<ElementRef<'_>> {
    element
        .next_siblings()
        .find_map(ElementRef::wrap)
        .filter(|next| next.value().name() == "dd")
}

fn info_dd<'a>(info: ElementRef<'a>, label: &str) -> Option<ElementRef<'a>> {
    let sel = Selector::parse("dt").ok()?;
    info.select(&sel)
        .find(|dt| {
            jsoup_text(*dt)
                .to_lowercase()
                .contains(&label.to_lowercase())
        })
        .and_then(next_dd)
}

fn parse_status(status: &str) -> i32 {
    match status.trim() {
        "Ongoing" => 1,
        "Completed" => 2,
        _ => 0,
    }
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let hero_sel = selector("section.m-hero")?;
    if let Some(hero) = doc.select(&hero_sel).next() {
        let meta_dt_sel = selector("dl.m-meta dt")?;
        let status_sel = selector("a.m-status")?;
        let chip_sel = selector("ul.m-chips a.m-chip")?;
        let cover_sel = selector(".m-hero__cover img")?;
        let desc_sel = selector("#film-content")?;
        let author = hero
            .select(&meta_dt_sel)
            .find(|dt| jsoup_text(*dt).starts_with("Author"))
            .and_then(next_dd)
            .map(jsoup_text)
            .filter(|text| !text.is_empty());
        let status = hero
            .select(&status_sel)
            .next()
            .map_or_else(String::new, jsoup_text);
        let genres: Vec<String> = hero.select(&chip_sel).map(jsoup_text).collect();
        let genre = (!genres.is_empty()).then(|| genres.join(", "));
        let thumbnail_url = hero
            .select(&cover_sel)
            .next()
            .map(|img| image_attr(base, img));
        return Ok(SManga {
            description: doc.select(&desc_sel).next().map(jsoup_text),
            thumbnail_url,
            author,
            genre,
            genres,
            status: parse_status(&status),
            ..SManga::default()
        });
    }
    let info_sel = selector("div.movie-info")?;
    let Some(info) = doc.select(&info_sel).next() else {
        return Ok(SManga::default());
    };
    let series_sel = selector("div.series-info")?;
    let series = info.select(&series_sel).next();
    let description_sel = selector("div#film-content")?;
    let author = series
        .and_then(|series| info_dd(series, "Author:"))
        .map(jsoup_text)
        .filter(|text| !text.is_empty());
    let status = series
        .and_then(|series| info_dd(series, "Status:"))
        .map_or_else(String::new, jsoup_text);
    let genre = series
        .and_then(|series| info_dd(series, "Genres:"))
        .and_then(|dd| {
            let sel = Selector::parse("a").ok()?;
            let names: Vec<String> = dd.select(&sel).map(jsoup_text).collect();
            (!names.is_empty()).then(|| names.join(", "))
        });
    let thumbnail_url = series
        .and_then(|series| {
            let sel = Selector::parse("img").ok()?;
            series.select(&sel).next()
        })
        .map(|img| image_attr(base, img));
    Ok(SManga {
        description: info.select(&description_sel).next().map(jsoup_text),
        thumbnail_url,
        author,
        genre,
        status: parse_status(&status),
        ..SManga::default()
    })
}

#[async_trait]
impl Source for ComicHubFree {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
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
        self.parse_list(&format!("{BASE_URL}/popular-comic?page={page}"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.parse_list(&format!("{BASE_URL}/new-comic?page={page}"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let query_string = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("key", query)
            .append_pair("page", &page.to_string())
            .finish()
            .replace('+', "%20");
        self.parse_list(&format!("{BASE_URL}/search-comic?{query_string}"))
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (mut details, mut chapter_list, next) = {
            let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
            let details = parse_details(&doc, &base)?;
            let (chapter_list, next) = if fetch_chapters {
                parse_chapter_page(&doc, &base)?
            } else {
                (Vec::new(), None)
            };
            (details, chapter_list, next)
        };
        details.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: details,
                chapters,
                related: None,
            });
        }
        self.collect_chapters(&mut chapter_list, next).await?;
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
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
        let (doc, base) = self
            .get_doc(&format!("{BASE_URL}{}/all", chapter.url))
            .await?;
        let sel = selector("img.chapter_img")?;
        let mut pages: Vec<Page> = Vec::new();
        for (index, img) in doc.select(&sel).enumerate() {
            let image_url = image_attr(&base, img);
            if pages
                .iter()
                .any(|page| page.image_url.as_deref() == Some(image_url.as_str()))
            {
                continue;
            }
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            });
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_format_reads_the_chapter_day() {
        assert_eq!(parse_date("02-Jan-2019"), 1_546_362_000_000);
        assert_eq!(parse_date(" 25-Dec-2021 "), 1_640_365_200_000);
        assert_eq!(parse_date("not a date"), 0);
    }

    #[test]
    fn status_maps_the_site_words() {
        assert_eq!(parse_status("Ongoing"), 1);
        assert_eq!(parse_status("Completed"), 2);
        assert_eq!(parse_status("Unknown"), 0);
    }

    #[test]
    fn strip_domain_keeps_the_path() {
        assert_eq!(
            strip_domain("https://comichubfree.com/comic/example-comic"),
            "/comic/example-comic"
        );
    }
}
