mod date;
mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_start_of_day;
use crate::html::{jsoup_text, parse_selector};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://comicaurora.com";
const SOURCE_ID: i64 = 9_148_518_200_946_142_514;
const NAME: &str = "Aurora";
const AUTHOR: &str = "OSP-Red";
const DATE_FORMAT: &str = "%B %d, %Y";
const DESCRIPTION: &str = "Aurora is a fantasy webcomic (updates M/W/F) written and illustrated by Red, better known for her work on the YouTube channel “Overly Sarcastic Productions.” It’s been in the works for over a decade, and she’s finally decided to stop putting it off.\n\nIf you’d like to discuss the comic, it now has a subreddit, as well as a dedicated twitter and a tumblr where you can ask questions. There’s also a dedicated room on the channel discord for conversations about it!\n\nFind Red’s general ramblings on Twitter, alongside her cohost Blue, at OSPYouTube.";

pub struct Aurora {
    info: SourceInfo,
    net: Net,
}

impl Aurora {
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

fn without_domain(url: &str) -> String {
    Url::parse(url).map_or_else(|_| url.to_owned(), |parsed| parsed.path().to_owned())
}

fn parse_chapter_number(title: &str) -> Result<f32, SourceError> {
    let after_dot = title.split_once('.').map_or(title, |(_, rest)| rest);
    let before_dash = after_dot
        .split_once('-')
        .map_or(after_dot, |(head, _)| head);
    before_dash
        .parse::<f32>()
        .map_err(|error| SourceError::Other(format!("invalid chapter number in {title}: {error}")))
}

fn chapter_from_post(post: ElementRef<'_>) -> Result<SChapter, SourceError> {
    let link = post
        .select(&parse_selector("a.webcomic-link")?)
        .find_map(|element| element.attr("href"))
        .unwrap_or_default()
        .to_owned();
    let title = post
        .select(&parse_selector(".post-title a")?)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(" ");
    let chapter_number = parse_chapter_number(&title)?;
    let date_text = post
        .select(&parse_selector(".post-date")?)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(" ");
    Ok(SChapter {
        url: without_domain(&link),
        name: title,
        chapter_number,
        date_upload: parse_start_of_day(&date_text, DATE_FORMAT),
        scanlator: None,
        memo: serde_json::Map::new(),
        ..Default::default()
    })
}

fn parse_chapters(pages: &[Html]) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters = Vec::new();
    for page in pages {
        for post in page.select(&parse_selector(".post-content")?) {
            chapters.push(chapter_from_post(post)?);
        }
    }
    chapters.reverse();
    Ok(chapters)
}

#[async_trait]
impl Source for Aurora {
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
        let (doc, _) = self.get_doc(format!("{BASE_URL}/archive/")).await?;
        let block_selector = parse_selector(".wp-block-image")?;
        let anchor_selector = parse_selector("a")?;
        let image_selector = parse_selector("img")?;
        let blocks: Vec<ElementRef<'_>> = doc
            .select(&block_selector)
            .filter(|block| block.select(&anchor_selector).next().is_some())
            .collect();
        let last = blocks.len().saturating_sub(1);
        let mut mangas = Vec::with_capacity(blocks.len());
        for (index, block) in blocks.iter().enumerate() {
            let link = block
                .select(&anchor_selector)
                .next()
                .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
            let url = link.attr("href").unwrap_or_default().to_owned();
            let title = format!("{NAME} - {}", jsoup_text(link));
            let thumbnail = block
                .select(&image_selector)
                .next()
                .and_then(|image| image.attr("src"))
                .unwrap_or_default()
                .to_owned();
            mangas.push(SManga {
                url: without_domain(&url),
                title: Some(title),
                author: Some(AUTHOR.to_owned()),
                artist: None,
                description: Some(DESCRIPTION.to_owned()),
                genre: Some("fantasy".to_owned()),
                status: if index >= last { 0 } else { 2 },
                thumbnail_url: Some(thumbnail),
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: true,
                memo: serde_json::Map::new(),
                ..Default::default()
            });
        }
        Ok(MangasPage {
            mangas,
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
        Err(SourceError::Unsupported)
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
        let first_url = format!("{BASE_URL}{}", manga.url);
        let first = self.net.send(Request::get(first_url)).await?.success()?;
        let first_body = first.text();
        let extra_urls: Vec<String> = {
            let doc = Html::parse_document(&first_body);
            doc.select(&parse_selector("#paginav a[title]")?)
                .skip(1)
                .filter_map(|link| link.attr("href").map(str::to_owned))
                .collect()
        };
        let mut bodies = vec![first_body];
        for url in extra_urls {
            let response = self.net.send(Request::get(url)).await?.success()?;
            bodies.push(response.text());
        }
        let pages: Vec<Html> = bodies
            .iter()
            .map(|body| Html::parse_document(body))
            .collect();
        Ok(MangaUpdate {
            manga,
            chapters: parse_chapters(&pages)?,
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
        let (doc, _) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        Ok(doc
            .select(&parse_selector(
                ".webcomic-media .webcomic-link .attachment-full",
            )?)
            .enumerate()
            .filter_map(|(index, image)| {
                image.attr("src").map(|src| Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(src.to_owned()),
                    music_key: None,
                })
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
    fn reads_the_chapter_number_from_the_title() {
        assert_eq!(parse_chapter_number("1.1.32").unwrap(), 1.32);
        assert_eq!(parse_chapter_number("1.1.1").unwrap(), 1.1);
        assert_eq!(parse_chapter_number("12").unwrap(), 12.0);
        assert!(parse_chapter_number("Prologue").is_err());
    }

    #[test]
    fn strips_the_domain_from_absolute_links() {
        assert_eq!(
            without_domain("https://comicaurora.com/aurora-storyline/arc-1/chap-1-1/"),
            "/aurora-storyline/arc-1/chap-1-1/"
        );
        assert_eq!(without_domain("/aurora/1-1-1/"), "/aurora/1-1-1/");
    }

    #[test]
    fn info_matches_the_extension() {
        let source = Aurora::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.info().id, SOURCE_ID);
        assert!(!source.info().supports_latest);
    }
}
