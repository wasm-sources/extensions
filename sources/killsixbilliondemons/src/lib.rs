#[cfg(target_arch = "wasm32")]
mod wasm;

mod description;
mod html;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::description::DESCRIPTION;
use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector, strip_domain, url_path};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://killsixbilliondemons.com";
const SOURCE_ID: i64 = 5_520_021_760_150_818_261;
const SOURCE_NAME: &str = "KillSixBillionDemons";
const AUTHOR: &str = "Abbadon";
const PAGES_ORDER: &str = "?order=ASC";
const PREF_GROUP_ENDED: &str = "group_ended";
const PREF_SUMMARY: &str = "Group pages into chapters when they have fully ended. For the active/ongoing chapter, its pages will be listed individually.";

static THUMBNAIL_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)-\d+x\d+(\.(?:jpe?g|png|webp|gif)(?:\?.*)?$)").ok());

pub struct Killsixbilliondemons {
    info: SourceInfo,
    net: Net,
    group_ended: Mutex<bool>,
}

impl Killsixbilliondemons {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            group_ended: Mutex::new(false),
        }
    }

    fn is_group_ended(&self) -> bool {
        self.group_ended.lock().is_ok_and(|value| *value)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(PREF_GROUP_ENDED.to_owned()),
            title: Some("Group ended chapters".to_owned()),
            summary: Some(PREF_SUMMARY.to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.is_group_ended()),
            default: false,
        }]
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
    }

    async fn books(&self) -> Result<Vec<SManga>, SourceError> {
        let (entries, post_title) = {
            let (document, _) = self.get_doc(&format!("{BASE_URL}/")).await?;
            let options = chapter_options(&document)?;
            let post_title = parse_selector(".post-title")
                .ok()
                .and_then(|selector| document.select(&selector).next().map(jsoup_text))
                .unwrap_or_default();
            let entries: Vec<(String, String)> = options
                .iter()
                .filter(|option| is_book_option(**option))
                .map(|option| {
                    let text = jsoup_text(*option);
                    let title = text.split(" (").next().unwrap_or(&text).to_owned();
                    (option.attr("value").unwrap_or_default().to_owned(), title)
                })
                .collect();
            (entries, post_title)
        };
        let mut books = Vec::new();
        for (overview_url, title) in entries {
            let thumbnail_url = self.thumbnail_url(&overview_url).await?;
            let status = status_for_book(&title, &post_title);
            books.push(SManga {
                url: strip_domain(&overview_url),
                title: Some(title),
                artist: Some(AUTHOR.to_owned()),
                author: Some(AUTHOR.to_owned()),
                description: Some(DESCRIPTION.to_owned()),
                genre: None,
                status,
                thumbnail_url: Some(thumbnail_url),
                update_strategy: UpdateStrategy::AlwaysUpdate,
                ..SManga::default()
            });
        }
        Ok(books)
    }

    async fn thumbnail_url(&self, overview_url: &str) -> Result<String, SourceError> {
        let (document, _) = self
            .get_doc(&format!("{overview_url}{PAGES_ORDER}"))
            .await?;
        let selector = parse_selector(".comic-thumbnail-in-archive a img")?;
        document
            .select(&selector)
            .next()
            .and_then(|image| image.attr("src"))
            .map(str::to_owned)
            .ok_or_else(|| SourceError::Other("missing book cover".to_owned()))
    }

    async fn chapter_list(
        &self,
        manga: &SManga,
        _base: &Url,
    ) -> Result<Vec<SChapter>, SourceError> {
        let entries: Vec<OptionEntry> = {
            let (document, _) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
            let options = chapter_options(&document)?;
            options
                .iter()
                .map(|option| OptionEntry {
                    text: jsoup_text(*option).trim().to_owned(),
                    value: option.attr("value").unwrap_or_default().to_owned(),
                    is_book: is_book_option(*option),
                    valid: is_valid_option(*option),
                })
                .collect()
        };
        let valid: Vec<&OptionEntry> = entries.iter().filter(|entry| entry.valid).collect();
        let group_ended = self.is_group_ended();
        let last_chapter_index = valid.iter().rposition(|entry| !entry.is_book);
        let manga_path = url_path(&manga.url);
        let manga_path = manga_path.trim_end_matches('/').to_owned();
        let mut chapters: Vec<SChapter> = Vec::new();
        let mut found_book = false;
        let mut chapter_index = 1f32;
        for (index, entry) in valid.iter().enumerate() {
            if entry.is_book {
                if found_book {
                    break;
                }
                let option_path = url_path(&entry.value);
                if option_path
                    .trim_end_matches('/')
                    .eq_ignore_ascii_case(&manga_path)
                {
                    found_book = true;
                }
            } else if found_book {
                let text = entry.text.split(" (").next().unwrap_or(&entry.text).trim();
                let chapter_title = format!("Chapter {text}");
                let should_expand = !group_ended || last_chapter_index == Some(index);
                if should_expand {
                    self.active_chapter_pages(
                        &url_path(&entry.value),
                        &chapter_title,
                        chapter_index,
                        &mut chapters,
                    )
                    .await?;
                } else {
                    chapters.push(SChapter {
                        url: strip_domain(&entry.value),
                        name: chapter_title,
                        chapter_number: chapter_index,
                        date_upload: 0,
                        scanlator: None,
                        memo: Map::new(),
                        ..Default::default()
                    });
                }
                chapter_index += 1.0;
            }
        }
        chapters.reverse();
        Ok(chapters)
    }

    async fn active_chapter_pages(
        &self,
        chapter_url: &str,
        chapter_title: &str,
        start_chapter_number: f32,
        chapters: &mut Vec<SChapter>,
    ) -> Result<(), SourceError> {
        let mut current_url = format!("{BASE_URL}{chapter_url}{PAGES_ORDER}");
        let mut page_count = 0usize;
        loop {
            let (document, document_base) = self.get_doc(&current_url).await?;
            let links = parse_selector(".comic-thumbnail-in-archive a")?;
            let mut entries = Vec::new();
            for link in document.select(&links) {
                let href = link.attr("href").unwrap_or_default();
                if href.is_empty() {
                    continue;
                }
                let title = link.attr("title").unwrap_or_default().trim();
                page_count += 1;
                let page_number = page_count;
                let name = if title.is_empty() {
                    format!("{chapter_title} Page {page_number}")
                } else {
                    format!("{chapter_title} - {title}")
                };
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_precision_loss,
                    reason = "SChapter.chapter_number is f32"
                )]
                let page_offset = page_number as f32 / 1000.0;
                entries.push(SChapter {
                    url: strip_domain(&abs_url(&document_base, link, "href")),
                    name,
                    chapter_number: start_chapter_number + page_offset,
                    date_upload: 0,
                    scanlator: None,
                    memo: Map::new(),
                    ..Default::default()
                });
            }
            let next = parse_selector(".paginav-next a")?;
            let following = document
                .select(&next)
                .next()
                .and_then(|link| link.attr("href"))
                .unwrap_or_default()
                .to_owned();
            chapters.extend(entries);
            if following.is_empty() {
                break;
            }
            current_url = following;
        }
        Ok(())
    }

    fn comic_image_urls(document: &Html) -> Result<Vec<String>, SourceError> {
        let selector = parse_selector("#comic img[src]")?;
        Ok(document
            .select(&selector)
            .map(|image| {
                let src = image.attr("src").unwrap_or_default();
                THUMBNAIL_RE.as_ref().map_or_else(
                    || src.to_owned(),
                    |pattern| pattern.replace_all(src, "$1").into_owned(),
                )
            })
            .collect())
    }
}

fn chapter_options(document: &Html) -> Result<Vec<ElementRef<'_>>, SourceError> {
    let selector = parse_selector("#chapter option")?;
    Ok(document.select(&selector).collect())
}

fn is_valid_option(option: ElementRef<'_>) -> bool {
    option.attr("value") != Some("0")
        && !jsoup_text(option)
            .trim()
            .eq_ignore_ascii_case("select chapter")
}

fn is_book_option(option: ElementRef<'_>) -> bool {
    if !is_valid_option(option) {
        return false;
    }
    let text = jsoup_text(option);
    let head = text.trim().split(" (").next().unwrap_or_default().trim();
    head.parse::<f32>().is_err()
}

struct OptionEntry {
    text: String,
    value: String,
    is_book: bool,
    valid: bool,
}

fn status_for_book(title: &str, post_title: &str) -> i32 {
    let without_book = title.split_once(": ").map_or(title, |(_, rest)| rest);
    if post_title
        .to_lowercase()
        .contains(&without_book.to_lowercase())
    {
        0
    } else {
        2
    }
}

#[async_trait]
impl Source for Killsixbilliondemons {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(value) = value
            && let Ok(mut guard) = self.group_ended.lock()
        {
            *guard = value;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: self.books().await?,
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
        Err(SourceError::Other(
            "Search functionality is not available.".to_owned(),
        ))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        let details = if fetch_details {
            self.books()
                .await?
                .into_iter()
                .find(|book| book.title == manga.title)
                .unwrap_or_else(|| manga.clone())
        } else {
            manga.clone()
        };
        let updated_chapters = if fetch_chapters {
            self.chapter_list(&manga, &base).await?
        } else {
            chapters
        };
        let mut updated = details;
        updated.initialized = true;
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
        let start = format!("{BASE_URL}{}{PAGES_ORDER}", chapter.url);
        let direct = {
            let (document, _) = self.get_doc(&start).await?;
            let archive = parse_selector(".comic-thumbnail-in-archive")?;
            if document.select(&archive).next().is_some() {
                None
            } else {
                Some(Self::comic_image_urls(&document)?)
            }
        };
        let images = if let Some(direct) = direct {
            direct
        } else {
            let mut post_urls = Vec::new();
            let mut url = start;
            loop {
                let (found, following) = {
                    let (page, base) = self.get_doc(&url).await?;
                    let links = parse_selector(".comic-thumbnail-in-archive a")?;
                    let mut found = Vec::new();
                    for link in page.select(&links) {
                        let href = abs_url(&base, link, "href");
                        if !href.is_empty() {
                            found.push(href);
                        }
                    }
                    let next_selector = parse_selector(".paginav-next a")?;
                    let following = page
                        .select(&next_selector)
                        .next()
                        .map_or_else(String::new, |link| abs_url(&base, link, "href"));
                    (found, following)
                };
                post_urls.extend(found);
                if following.is_empty() {
                    break;
                }
                url = following;
            }
            let mut images = Vec::new();
            for url in post_urls {
                let (post, _) = self.get_doc(&url).await?;
                images.extend(Self::comic_image_urls(&post)?);
            }
            images
        };
        Ok(images
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn document(html: &str) -> Html {
        Html::parse_fragment(html)
    }

    #[test]
    fn tells_books_from_chapters() {
        let doc = document(
            r#"<select id="chapter"><option value="0">Select Chapter</option>
            <option value="https://x.test/chapter/book-1/">Book 1: T&#8203;itle&#160;&#160;(92)</option>
            <option value="https://x.test/chapter/1/">1&#160;&#160;(17)</option></select>"#,
        );
        let options = chapter_options(&doc).unwrap();
        assert_eq!(options.len(), 3);
        assert!(!is_valid_option(*options.first().unwrap()));
        assert!(is_book_option(*options.get(1).unwrap()));
        assert!(!is_book_option(*options.get(2).unwrap()));
    }

    #[test]
    fn strips_wordpress_thumbnail_suffixes() {
        let doc = document(
            r#"<div id="comic"><img src="https://x.test/a-685x1024.jpg"><img src="https://x.test/b-100x100.PNG?x=1"></div>"#,
        );
        assert_eq!(
            Killsixbilliondemons::comic_image_urls(&doc).unwrap(),
            vec![
                "https://x.test/a.jpg".to_owned(),
                "https://x.test/b.PNG?x=1".to_owned()
            ]
        );
    }

    #[test]
    fn reads_the_book_status_from_the_newest_post() {
        let newest = "WHEEL SMASHING LORD 6-209";
        assert_eq!(status_for_book("Book 6: Wheel Smashing Lord", newest), 0);
        assert_eq!(
            status_for_book("Book 1: Kill Six Billion Demons", newest),
            2
        );
    }
}
