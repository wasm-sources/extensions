mod date;
mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::{format_local, parse_start_of_day, year_of};
use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://reallifecomics.com";
const SOURCE_ID: i64 = 4_890_735_226_828_164_084;
const NAME: &str = "Real Life Comics";
const LOGO: &str = "/images/logo.png";
const AUTHOR: &str = "Maelyn Dean";
const SUMMARY: &str = "The normal daily lives of some abnormal people. This entry includes all the chapters published in";
const DATE_FORMAT: &str = "%B %Y %d";
const NAME_FORMAT: &str = "%A, %b %d, %Y";

pub struct RealLifeComics {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl RealLifeComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    fn current_year(&self) -> i32 {
        year_of((self.now)())
    }

    fn manga(&self, year: i32) -> SManga {
        SManga {
            url: format!("/archivepage.php?year={year}"),
            title: Some(format!("{NAME} ({year})")),
            thumbnail_url: Some(format!("{BASE_URL}{LOGO}")),
            author: Some(AUTHOR.to_owned()),
            status: if year == self.current_year() { 1 } else { 2 },
            description: Some(format!("{SUMMARY} {year}")),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }

    fn manga_list(&self) -> Vec<SManga> {
        (1999..=self.current_year())
            .rev()
            .filter(|year| !(2016..=2017).contains(year))
            .map(|year| self.manga(year))
            .collect()
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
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

fn month_year(element: ElementRef<'_>) -> Result<String, SourceError> {
    let calendar = parse_selector(".calendar")?;
    let month = parse_selector("h4.month")?;
    let Some(calendar) = element
        .ancestors()
        .find_map(ElementRef::wrap)
        .and_then(|ancestor| {
            if calendar.matches(&ancestor) {
                Some(ancestor)
            } else {
                ancestor.select(&calendar).next()
            }
        })
    else {
        return Ok(String::new());
    };
    for sibling in calendar.prev_siblings().filter_map(ElementRef::wrap) {
        if month.matches(&sibling) {
            return Ok(jsoup_text(sibling));
        }
        if let Some(heading) = sibling.select(&month).next() {
            return Ok(jsoup_text(heading));
        }
    }
    Ok(String::new())
}

fn chapter_from_element(element: ElementRef<'_>) -> Result<SChapter, SourceError> {
    let url = element.attr("href").unwrap_or_default().to_owned();
    let month_year = month_year(element)?;
    let date = format!("{month_year} {}", jsoup_text(element))
        .trim()
        .to_owned();
    let time = parse_start_of_day(&date, DATE_FORMAT);
    let name = if time == 0 {
        date
    } else {
        format_local(time, NAME_FORMAT).unwrap_or_default()
    };
    Ok(SChapter {
        url,
        name,
        date_upload: time,
        chapter_number: -1.0,
        scanlator: None,
        memo: Map::new(),
        ..Default::default()
    })
}

fn parse_chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let mut seen = HashSet::new();
    let mut chapters = Vec::new();
    for element in doc.select(&parse_selector(".calendar tbody tr td a")?) {
        let chapter = chapter_from_element(element)?;
        if !seen.insert(chapter.url.clone()) {
            continue;
        }
        chapters.push(chapter);
    }
    for (index, chapter) in chapters.iter_mut().enumerate() {
        #[expect(
            clippy::as_conversions,
            clippy::cast_precision_loss,
            reason = "SChapter.chapter_number is f32 (ADR-010)"
        )]
        let number = index as f32;
        chapter.chapter_number = number;
    }
    Ok(chapters)
}

#[async_trait]
impl Source for RealLifeComics {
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
            mangas: self.manga_list(),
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
        let needle = query.to_lowercase();
        let mangas = self
            .manga_list()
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
        mut manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        manga.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let (doc, _) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
        Ok(MangaUpdate {
            manga,
            chapters: parse_chapters(&doc)?,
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
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        let image = doc
            .select(&parse_selector(".comic img")?)
            .next()
            .map_or_else(String::new, |image| abs_url(&base, image, "src"));
        Ok(vec![Page {
            index: 0,
            url: String::new(),
            image_url: Some(image),
            music_key: None,
        }])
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
    use crate::date::year_of;

    const RECORDED_AT: i64 = 1_796_621_629_340;

    #[test]
    fn the_archive_lists_every_year_but_the_empty_ones() {
        let source =
            RealLifeComics::new("en", Net::Tape("unused".into()), Arc::new(|| RECORDED_AT));
        let years: Vec<String> = source
            .manga_list()
            .into_iter()
            .map(|manga| manga.url)
            .collect();
        assert_eq!(
            years.first().map(String::as_str),
            Some("/archivepage.php?year=2026")
        );
        assert_eq!(
            years.last().map(String::as_str),
            Some("/archivepage.php?year=1999")
        );
        assert_eq!(years.len(), 26);
        assert!(!years.iter().any(|url| url.ends_with("year=2016")));
        assert!(!years.iter().any(|url| url.ends_with("year=2017")));
    }

    #[test]
    fn the_current_year_is_the_only_ongoing_entry() {
        let source =
            RealLifeComics::new("en", Net::Tape("unused".into()), Arc::new(|| RECORDED_AT));
        let mangas = source.manga_list();
        assert_eq!(mangas.first().unwrap().status, 1);
        assert!(
            mangas
                .get(1..)
                .unwrap()
                .iter()
                .all(|manga| manga.status == 2)
        );
        assert_eq!(
            mangas.first().unwrap().title.as_deref(),
            Some("Real Life Comics (2026)")
        );
    }

    #[test]
    fn the_clock_decides_the_year() {
        assert_eq!(year_of(RECORDED_AT), 2026);
    }
}
