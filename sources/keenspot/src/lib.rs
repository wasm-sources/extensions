#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://twokinds.keenspot.com";
const SOURCE_ID: i64 = 3_133_607_736_276_627_986;
const NAME: &str = "Keenspot TwoKinds";
const AUTHOR: &str = "Tom Fischbach";
const SEARCH_ERROR: &str = "Search functionality is not available.";
const ARCHIVE_PATH: &str = "/archive/";
const SINGLE_TITLE: &str = "TwoKinds (1 page per chapter)";
const GROUPED_TITLE: &str = "TwoKinds (20 pages per chapter)";

pub struct TwoKinds {
    info: SourceInfo,
    net: Net,
}

fn absolute(path: &str) -> String {
    format!("{BASE_URL}{path}")
}

fn manga_entry(title: &str, url: &str) -> SManga {
    SManga {
        url: url.to_owned(),
        thumbnail_url: Some(format!(
            "https://dummyimage.com/768x994/000/ffffff.jpg&text={title}"
        )),
        artist: Some(AUTHOR.to_owned()),
        author: Some(AUTHOR.to_owned()),
        title: Some(title.to_owned()),
        ..SManga::default()
    }
}

fn manga_single() -> SManga {
    manga_entry(SINGLE_TITLE, "1")
}

fn manga_grouped() -> SManga {
    manga_entry(GROUPED_TITLE, "20")
}

impl TwoKinds {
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

    async fn fetch_archive(&self) -> Result<Html, SourceError> {
        let response = self
            .net
            .send(Request::get(absolute(ARCHIVE_PATH)))
            .await?
            .success()?;
        Ok(Html::parse_document(&response.text()))
    }

    fn chapter_list(doc: &Html, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let pages = parse_archive_pages(doc)?;
        if manga.url == "1" {
            let mut chapters: Vec<SChapter> = pages
                .into_iter()
                .map(|page| SChapter {
                    url: format!("1-{}", page.url),
                    name: format!("Page {}", page.name),
                    ..SChapter::default()
                })
                .collect();
            chapters.reverse();
            return Ok(chapters);
        }
        let mut chapters = Vec::new();
        for index in (0..pages.len()).step_by(20) {
            let last = pages.len().min(index + 20).saturating_sub(1);
            let (Some(first), Some(last)) = (pages.get(index), pages.get(last)) else {
                continue;
            };
            chapters.push(SChapter {
                url: format!("20-{}", first.url),
                name: format!("Pages {}-{}", first.name, last.name),
                ..SChapter::default()
            });
        }
        chapters.reverse();
        Ok(chapters)
    }
}

struct ArchivePage {
    url: String,
    name: String,
}

fn parse_archive_pages(doc: &Html) -> Result<Vec<ArchivePage>, SourceError> {
    let season_sel = selector(".chapter-links")?;
    let title_sel = selector("span")?;
    let mut pages = Vec::new();
    for season in doc.select(&season_sel) {
        for link in season.children().filter_map(ElementRef::wrap) {
            if link.value().name() != "a" {
                continue;
            }
            let url = archive_slug(link.attr("href").unwrap_or_default());
            let name = link
                .select(&title_sel)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing page name".to_owned()))?;
            pages.push(ArchivePage { url, name });
        }
    }
    Ok(pages)
}

fn archive_slug(href: &str) -> String {
    href.split('/').nth(2).unwrap_or_default().to_owned()
}

#[async_trait]
impl Source for TwoKinds {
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: vec![manga_single(), manga_grouped()],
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
        Err(SourceError::Other(SEARCH_ERROR.to_owned()))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut details = if manga.url == "1" {
            manga_single()
        } else {
            manga_grouped()
        };
        details.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: details,
                chapters,
                related: None,
            });
        }
        let archive = self.fetch_archive().await?;
        Ok(MangaUpdate {
            manga: details,
            chapters: Self::chapter_list(&archive, &manga)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| absolute(&manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(absolute(&chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if chapter.url.starts_with('1') {
            let page = chapter.url.split_once('-').map_or("", |(_, page)| page);
            return Ok(vec![Page {
                index: 0,
                url: format!("{BASE_URL}/comic/{page}/"),
                image_url: None,
                music_key: None,
            }]);
        }
        let first_page = chapter.url.split_once('-').map_or("", |(_, page)| page);
        let archive = self.fetch_archive().await?;
        let pages = parse_archive_pages(&archive)?;
        let Some(first_index) = pages.iter().position(|page| page.url == first_page) else {
            return Err(SourceError::Other("chapter not in the archive".to_owned()));
        };
        let last_index = pages.len().min(first_index + 20);
        Ok(pages
            .get(first_index..last_index)
            .ok_or_else(|| SourceError::Other("invalid pages index".to_owned()))?
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: format!("{BASE_URL}/comic/{}/", page.url),
                image_url: None,
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        let response = self.net.send(Request::get(&page.url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let sel = selector("#content article img")?;
        doc.select(&sel)
            .next()
            .and_then(|img| img.attr("src"))
            .map(str::to_owned)
            .ok_or_else(|| SourceError::Other("missing image".to_owned()))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_url_becomes_the_page_number() {
        assert_eq!(archive_slug("/comic/1234/"), "1234");
        assert_eq!(archive_slug("/comic/5678halloween/"), "5678halloween");
        assert_eq!(archive_slug(""), "");
    }

    #[test]
    fn one_page_chapter_url_keeps_the_suffix() {
        let chapter = SChapter {
            url: "1-42".to_owned(),
            ..SChapter::default()
        };
        assert!(chapter.url.starts_with('1'));
        assert_eq!(chapter.url.split_once('-').map(|(_, p)| p), Some("42"));
    }

    #[test]
    fn twenty_page_chapters_group_by_twenty() {
        let doc = Html::parse_fragment(
            r#"<aside class="chapter-links">
                <a href="/comic/1/"><span>1</span></a>
                <a href="/comic/2/"><span>2</span></a>
            </aside>"#,
        );
        let entry = manga_grouped();
        let chapters = TwoKinds::chapter_list(&doc, &entry).unwrap();
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().url, "20-1");
        assert_eq!(chapters.first().unwrap().name, "Pages 1-2");
    }
}
