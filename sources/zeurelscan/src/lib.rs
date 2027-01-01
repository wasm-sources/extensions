#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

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

const BASE_URL: &str = "https://www.zeurelscan.com";
const SOURCE_ID: i64 = 8_830_049_663_587_145_084;
const EN_DASH: char = '\u{2013}';

pub struct ZeurelScan {
    info: SourceInfo,
    net: Net,
}

impl ZeurelScan {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ZeurelScan".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("ZeurelScan ({})", lang.to_uppercase()),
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

    async fn fetch_series(&self) -> Result<Vec<SManga>, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}/series")).await?;
        let card_sel = selector("a.series-card")?;
        let title_sel = selector("span.series-title")?;
        let img_sel = selector("img")?;
        let mut mangas = Vec::new();
        for card in doc.select(&card_sel) {
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, card, "href")),
                title: Some(elements_text(card.select(&title_sel))),
                thumbnail_url: Some(first_attr(card.select(&img_sel), "src").unwrap_or_default()),
                ..SManga::default()
            });
        }
        Ok(mangas)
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn elements_text<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> String {
    elements
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn whole_own_text(element: ElementRef<'_>) -> String {
    element
        .children()
        .filter_map(|child| match child.value() {
            scraper::Node::Text(text) => Some(text.text.as_ref()),
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Element(_)
            | scraper::Node::ProcessingInstruction(_) => None,
        })
        .collect::<String>()
}

fn first_attr<'a>(
    mut elements: impl Iterator<Item = ElementRef<'a>>,
    name: &str,
) -> Option<String> {
    elements.find_map(|element| element.attr(name).map(str::to_owned))
}

fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(base_sel) = Selector::parse("base[href]")
        && let Some(base_el) = doc.select(&base_sel).next()
        && let Some(href) = base_el.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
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

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(text) = raw else {
        return 0;
    };
    let parts: Vec<&str> = text.trim().split('/').collect();
    let [day, month, year] = parts.as_slice() else {
        return 0;
    };
    let (Ok(day), Ok(month), Ok(year)) = (
        day.trim().parse::<u32>(),
        month.trim().parse::<u32>(),
        year.trim().parse::<i32>(),
    ) else {
        return 0;
    };
    let Some(date) = NaiveDate::from_ymd_opt(year, month, day) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |dt| dt.timestamp_millis())
}

fn chapter_number(raw: &str, last: f32) -> Option<f32> {
    if raw.contains('_') {
        let head = raw.split('_').next().unwrap_or(raw);
        head.parse::<f32>().ok().map(|number| number + 0.1)
    } else {
        Some(raw.parse::<f32>().unwrap_or(last + 0.1))
    }
}

fn series_url_from_reader(reader_url: &str) -> Result<String, SourceError> {
    let parsed = Url::parse(reader_url)
        .map_err(|error| SourceError::Other(format!("invalid url {reader_url}: {error}")))?;
    let slug = parsed
        .path_segments()
        .and_then(|segments| segments.filter(|segment| !segment.is_empty()).nth(1))
        .ok_or_else(|| SourceError::Other(format!("no series slug in {reader_url}")))?;
    Ok(format!("/serie/{slug}"))
}

fn parse_status(status: &str) -> i32 {
    let lower = status.to_lowercase();
    if lower.contains("in corso") {
        1
    } else if lower.contains("completa") {
        2
    } else {
        0
    }
}

fn info_field(info: ElementRef<'_>, label: &str) -> Result<String, SourceError> {
    let p_sel = selector("p")?;
    let wanted = label.to_lowercase();
    let element = info
        .select(&p_sel)
        .find(|element| jsoup_text(*element).to_lowercase().contains(&wanted))
        .ok_or_else(|| SourceError::Other(format!("missing {label}")))?;
    Ok(whole_own_text(element).trim().to_owned())
}

fn parse_manga_details(doc: &Html, base: &Url, manga_url: &str) -> Result<SManga, SourceError> {
    let header_sel = selector("div.series-header")?;
    let info = doc
        .select(&header_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing series header".to_owned()))?;
    let h1_sel = selector("h1")?;
    let title = info
        .select(&h1_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let plot_sel = selector("p.series-plot")?;
    let description = info
        .select(&plot_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing plot".to_owned()))?;
    let img_sel = selector("img")?;
    let manga = SManga {
        url: manga_url.to_owned(),
        title: Some(jsoup_text(title).trim().to_owned()),
        author: Some(info_field(info, "Autore")?),
        artist: Some(info_field(info, "Artista")?),
        genre: Some(info_field(info, "Genere")?),
        description: Some(jsoup_text(description).trim().to_owned()),
        thumbnail_url: doc.select(&img_sel).find_map(|element| {
            element
                .attr("src")
                .map(|src| base.join(src).map_or_default(Into::into))
        }),
        status: parse_status(&info_field(info, "Stato")?),
        initialized: true,
        ..SManga::default()
    };
    Ok(manga)
}

fn parse_chapter_list(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let row_sel = selector("div.chapter")?;
    let link_sel = selector("a")?;
    let date_sel = selector("span.chapter-date")?;
    let mut last_chapter = 0.0_f32;
    let mut chapters = Vec::new();
    for row in doc.select(&row_sel) {
        let Some(link) = row.select(&link_sel).next() else {
            continue;
        };
        let raw = whole_own_text(link);
        let text = raw.split_once('#').map_or(raw.as_str(), |(_, rest)| rest);
        let number_text = text
            .split_once(EN_DASH)
            .map_or(text, |(head, _)| head)
            .trim();
        let number = chapter_number(number_text, last_chapter)
            .ok_or_else(|| SourceError::Other(format!("invalid chapter number {number_text}")))?;
        last_chapter = number;
        let extra = text.split_once(EN_DASH).map_or("", |(_, rest)| rest).trim();
        let name = if extra.is_empty() {
            format!("Capitolo {number_text}")
        } else {
            format!("{number_text} - {extra}")
        };
        let stamp = row
            .select(&date_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter date".to_owned()))?;
        let date_text = jsoup_text(stamp);
        let date_part = date_text.split(' ').next().unwrap_or("");
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name,
            chapter_number: number,
            date_upload: parse_date(Some(date_part)),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

#[async_trait]
impl Source for ZeurelScan {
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
            mangas: self.fetch_series().await?,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}/ultimi")).await?;
        let row_sel = selector("a.latest-row")?;
        let title_sel = selector("span.latest-title")?;
        let thumb_sel = selector("img.latest-thumb")?;
        let mut titles: Vec<String> = Vec::new();
        let mut mangas = Vec::new();
        for row in doc.select(&row_sel) {
            let title = elements_text(row.select(&title_sel));
            if titles.iter().any(|seen| seen.contains(&title)) {
                continue;
            }
            titles.push(title.clone());
            let reader_url = abs_url(&base, row, "href");
            mangas.push(SManga {
                url: series_url_from_reader(&reader_url)?,
                title: Some(title),
                thumbnail_url: first_attr(row.select(&thumb_sel), "src"),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let needle = query.to_lowercase();
        let mangas = self
            .fetch_series()
            .await?
            .into_iter()
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .unwrap_or_default()
                    .to_lowercase()
                    .contains(&needle)
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
        let details = parse_manga_details(&doc, &base, &manga.url)?;
        let chapters = parse_chapter_list(&doc, &base)?;
        Ok(MangaUpdate {
            manga: details,
            chapters,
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
            .await?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        let img_sel = selector("div.reader img")?;
        Ok(doc
            .select(&img_sel)
            .enumerate()
            .map(|(index, element)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, element, "src")),
                music_key: None,
            })
            .collect())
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
    fn parses_day_first_dates_at_local_midnight() {
        let parsed = parse_date(Some("29/11/2026"));
        let local = Local.timestamp_millis_opt(parsed).single().unwrap();
        assert_eq!(
            local.date_naive(),
            NaiveDate::from_ymd_opt(2026, 11, 29).unwrap()
        );
        assert_eq!(local.time(), chrono::NaiveTime::MIN);
        assert_eq!(parse_date(Some("not a date")), 0);
        assert_eq!(parse_date(Some("31/02/2026")), 0);
        assert_eq!(parse_date(None), 0);
    }

    #[test]
    fn chapter_numbers_follow_the_kotlin_rules() {
        assert_eq!(chapter_number("142", 0.0), Some(142.0));
        assert_eq!(chapter_number("12.5", 0.0), Some(12.5));
        assert_eq!(chapter_number("12_1", 0.0), Some(12.1));
        assert_eq!(chapter_number("Extra", 3.0), Some(3.1));
        assert_eq!(chapter_number("Extra_1", 3.0), None);
    }

    #[test]
    fn reader_urls_become_series_urls() {
        assert_eq!(
            series_url_from_reader(
                "https://www.zeurelscan.com/read/administrator-kang-jin-lee/142"
            )
            .unwrap(),
            "/serie/administrator-kang-jin-lee"
        );
        assert!(series_url_from_reader("https://www.zeurelscan.com/read/").is_err());
    }

    #[test]
    fn strips_the_domain_from_absolute_urls() {
        assert_eq!(
            strip_domain("https://www.zeurelscan.com/serie/gul?page=2#top"),
            "/serie/gul?page=2#top"
        );
        assert_eq!(strip_domain("already/relative"), "already/relative");
    }
}
