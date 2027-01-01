mod date;
mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::NaiveDate;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::{parse_last_day, start_of_day};
use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.schlockmercenary.com";
const SOURCE_ID: i64 = 4_705_692_208_637_300_585;
const NAME: &str = "Schlock Mercenary";
const AUTHOR: &str = "Howard Tayler";
const ARCHIVE_URL: &str = "/archives/";
const DEFAULT_THUMBNAIL_URL: &str = "/static/img/logo.b6dacbb8.jpg";
const CHAPTER_SELECTOR: &str = "ul.chapters > li:not(ul > li > ul > li) > a";
const SANITIZE_PATTERN: &str = "([\",'])";

pub struct Schlockmercenary {
    info: SourceInfo,
    net: Net,
}

impl Schlockmercenary {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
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
        }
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

    async fn image_urls_for_day(&self, day: &str) -> Result<Vec<String>, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}/{day}")).await?;
        Ok(doc
            .select(&parse_selector(&format!("div#strip-{day} > img"))?)
            .map(|image| abs_url(&base, image, "src"))
            .collect())
    }
}

fn sanitize_title(title: &str) -> String {
    let Ok(pattern) = regex::Regex::new(SANITIZE_PATTERN) else {
        return title.to_owned();
    };
    pattern
        .replace_all(title, |captures: &regex::Captures<'_>| {
            format!("\\{}", captures.get(1).map_or("", |group| group.as_str()))
        })
        .into_owned()
}

fn parse_mangas(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let mut mangas = Vec::new();
    for element in doc.select(&parse_selector("div.archive-book")?) {
        let book = element
            .select(&parse_selector("h4 > a")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing book title".to_owned()))?;
        let thumbnail_url = element.select(&parse_selector("img")?).next().map_or_else(
            || format!("{BASE_URL}{DEFAULT_THUMBNAIL_URL}"),
            |image| abs_url(base, image, "src"),
        );
        mangas.push(SManga {
            url: book.attr("href").unwrap_or_default().to_owned(),
            title: Some(jsoup_text(book)),
            artist: Some(AUTHOR.to_owned()),
            author: Some(AUTHOR.to_owned()),
            description: Some(
                element
                    .select(&parse_selector("p")?)
                    .next()
                    .map_or_else(String::new, jsoup_text),
            ),
            status: 2,
            thumbnail_url: Some(
                thumbnail_url
                    .split('?')
                    .next()
                    .unwrap_or_default()
                    .to_owned(),
            ),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn book_chapters(book: ElementRef<'_>) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters = Vec::new();
    for (index, element) in book.select(&parse_selector(CHAPTER_SELECTOR)?).enumerate() {
        let url = element.attr("href").unwrap_or_default().to_owned();
        #[expect(
            clippy::as_conversions,
            clippy::cast_precision_loss,
            reason = "SChapter.chapter_number is f32 (ADR-010)"
        )]
        let chapter_number = (index + 1) as f32;
        chapters.push(SChapter {
            date_upload: parse_last_day(&url).map_or(0, start_of_day),
            chapter_number,
            name: jsoup_text(element),
            url,
            scanlator: None,
            memo: serde_json::Map::new(),
            ..Default::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

fn find_book<'a>(doc: &'a Html, title: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    let needle = title.to_lowercase();
    Ok(doc
        .select(&parse_selector("div.archive-book")?)
        .find(|book| jsoup_text(*book).to_lowercase().contains(&needle)))
}

fn next_book_first_chapter_url(book: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    let Some(sibling) = book.next_siblings().find_map(ElementRef::wrap) else {
        return Ok(None);
    };
    Ok(sibling
        .select(&parse_selector(CHAPTER_SELECTOR)?)
        .next()
        .map(|element| element.attr("href").unwrap_or_default().to_owned()))
}

fn chapter_end_date(chapter: ElementRef<'_>, start: NaiveDate) -> Result<NaiveDate, SourceError> {
    let next_sibling = chapter
        .parent()
        .and_then(|parent| parent.next_siblings().find_map(ElementRef::wrap));
    let next_href = match next_sibling {
        Some(sibling) => sibling
            .select(&parse_selector("a")?)
            .next()
            .map(|link| link.attr("href").unwrap_or_default().to_owned()),
        None => None,
    };
    let next_href = if let Some(href) = next_href {
        Some(href)
    } else {
        let book = chapter
            .ancestors()
            .nth(2)
            .and_then(ElementRef::wrap)
            .ok_or_else(|| SourceError::Other("missing archive book".to_owned()))?;
        next_book_first_chapter_url(book)?
    };
    Ok(next_href
        .as_deref()
        .and_then(parse_last_day)
        .unwrap_or_else(|| start + chrono::Duration::days(1)))
}

fn find_chapter<'a>(doc: &'a Html, url: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    let selector = parse_selector(&format!("{CHAPTER_SELECTOR}[href='{url}']"))?;
    Ok(doc.select(&selector).next())
}

fn page_range(
    doc: &Html,
    chapter_url: &str,
) -> Result<Option<(NaiveDate, NaiveDate)>, SourceError> {
    let Some(current) = find_chapter(doc, chapter_url)? else {
        return Ok(None);
    };
    let href = current.attr("href").unwrap_or_default().to_owned();
    let Some(start) = parse_last_day(&href) else {
        return Ok(None);
    };
    let end = chapter_end_date(current, start)?;
    Ok(Some((start, end)))
}

#[async_trait]
impl Source for Schlockmercenary {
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
        let (doc, base) = self.get_doc(format!("{BASE_URL}{ARCHIVE_URL}")).await?;
        Ok(MangasPage {
            mangas: parse_mangas(&doc, &base)?,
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
        Ok(MangasPage::default())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut updated = manga.clone();
        updated.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: updated,
                chapters,
                related: None,
            });
        }
        let (doc, _) = self.get_doc(format!("{BASE_URL}{ARCHIVE_URL}")).await?;
        let title = manga.title.clone().unwrap_or_default();
        let sanitized = sanitize_title(&title);
        let updated_chapters = match find_book(&doc, &sanitized)? {
            Some(book) => book_chapters(book)?,
            None => Vec::new(),
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters: updated_chapters,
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
        let range = {
            let (doc, _) = self.get_doc(format!("{BASE_URL}{ARCHIVE_URL}")).await?;
            page_range(&doc, &chapter.url)?
        };
        let Some((start, end)) = range else {
            return Ok(Vec::new());
        };
        let mut pages = Vec::new();
        let mut day = start;
        while day < end {
            let key = day.format("%Y-%m-%d").to_string();
            for image_url in self.image_urls_for_day(&key).await? {
                pages.push(Page {
                    index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                });
            }
            day += chrono::Duration::days(1);
        }
        Ok(pages)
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

    #[test]
    fn escapes_quotes_in_titles_for_the_contains_selector() {
        assert_eq!(
            sanitize_title("The Tub of Happiness"),
            "The Tub of Happiness"
        );
        assert_eq!(
            sanitize_title("Everybody's Gotta Eat"),
            "Everybody\\'s Gotta Eat"
        );
        assert_eq!(
            sanitize_title("A \"quoted\" title"),
            "A \\\"quoted\\\" title"
        );
    }

    #[test]
    fn info_matches_the_extension() {
        let source = Schlockmercenary::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.info().id, SOURCE_ID);
    }
}
