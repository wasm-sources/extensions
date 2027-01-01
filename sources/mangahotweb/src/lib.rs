#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod filters;
mod html;
mod markdown;
mod puzzle;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::Html;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{PageFilesDto, StoriesDto};
use crate::filters::{
    build_filters, creator_names, genre_id, is_locked, locked_memo, merge_windows, split_creators,
};
use crate::html::{
    abs_url, doc_base_url, doc_from, first_child_tag, jsoup_text, parse_selector, query_parameter,
};
use crate::markdown::element_to_markdown;
use crate::puzzle::{decode_and_unscramble, file_name, is_puzzle};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://web.mangahot.jp";
const SOURCE_ID: i64 = 3_776_633_555_263_451_123;
const SOURCE_NAME: &str = "マンガほっと";
const PUZZLE_FRAGMENT: &str = "puzzle";

pub struct MangaHotWeb {
    info: SourceInfo,
    net: Net,
}

impl MangaHotWeb {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
    }

    async fn work_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_doc(url).await?;
        let cards = parse_selector("div.list_box1 a.parent[href*=work_code]")?;
        let titles = parse_selector(".work_name")?;
        let images = parse_selector("img")?;
        let mut mangas = Vec::new();
        for card in document.select(&cards) {
            let href = abs_url(&base, card, "href");
            let work_code = query_parameter(&href, "work_code")
                .ok_or_else(|| SourceError::Other("missing work code".to_owned()))?;
            let title = card
                .select(&titles)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing work title".to_owned()))?;
            mangas.push(SManga {
                url: work_code,
                title: Some(title),
                thumbnail_url: card
                    .select(&images)
                    .next()
                    .map(|image| abs_url(&base, image, "src")),
                update_strategy: UpdateStrategy::AlwaysUpdate,
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/works/detail.php?work_code={}", manga.url)
    }

    async fn details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let (document, base) = self.get_doc(&Self::manga_url(manga)).await?;
        let boxes = parse_selector("div.work_box")?;
        let work = document
            .select(&boxes)
            .next()
            .ok_or_else(|| SourceError::Other("missing work box".to_owned()))?;
        let titles = parse_selector(".work_name")?;
        let authors = parse_selector(".author_name")?;
        let catch_phrases = parse_selector(".catch_phrase")?;
        let summaries = parse_selector(".more_off .summary")?;
        let title = work
            .select(&titles)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing work title".to_owned()))?;
        let creators = split_creators(
            &work
                .select(&authors)
                .next()
                .map_or_else(String::new, jsoup_text),
        );
        let mut sections: Vec<String> = Vec::new();
        for selector in [&catch_phrases, &summaries] {
            if let Some(element) = work.select(selector).next() {
                let text = element_to_markdown(element, &base);
                if !text.trim().is_empty() {
                    sections.push(text);
                }
            }
        }
        Ok(SManga {
            url: manga.url.clone(),
            title: Some(title),
            author: creator_names(&creators, false),
            artist: creator_names(&creators, true),
            description: (!sections.is_empty()).then(|| sections.join("\n\n")),
            thumbnail_url: first_child_tag(work, "img").map(|image| abs_url(&base, image, "src")),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        })
    }

    async fn chapters(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let work_url = Self::manga_url(manga);
        let response = self
            .net
            .send(
                Request::get(format!("{work_url}&mode=ajax_stories"))
                    .header("Referer", work_url.clone()),
            )
            .await?
            .success()?;
        let stories: StoriesDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let document = doc_from(&stories.result);
        let cards = parse_selector("a.parent[id^=STORY]")?;
        let names = parse_selector(".episode_name")?;
        let mut chapters = Vec::new();
        for story in document.select(&cards) {
            let locked = !story.attr("href").unwrap_or_default().contains("free.php");
            let name = story
                .select(&names)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing episode name".to_owned()))?;
            let id = story
                .attr("id")
                .unwrap_or_default()
                .strip_prefix("STORY")
                .unwrap_or_default()
                .to_owned();
            chapters.push(SChapter {
                url: id,
                name: if locked { format!("🔒 {name}") } else { name },
                chapter_number: -1.0,
                date_upload: 0,
                scanlator: None,
                memo: if locked { locked_memo() } else { Map::new() },
                ..Default::default()
            });
        }
        chapters.reverse();
        Ok(chapters)
    }

    async fn page_files(
        &self,
        story_id: &str,
        page_no: i32,
        view_url: &str,
    ) -> Result<Vec<(i32, String)>, SourceError> {
        let body = format!("story_id={story_id}&page_no={page_no}");
        let response = self
            .net
            .send(
                Request::post(format!("{BASE_URL}/works/fls.php"), body.into_bytes())
                    .header("Content-Type", "application/x-www-form-urlencoded")
                    .header("Referer", view_url.to_owned()),
            )
            .await?
            .success()?;
        let files: PageFilesDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        files.files()
    }
}

fn view_url(story_id: &str) -> String {
    format!("{BASE_URL}/works/view.php?story_id={story_id}")
}

fn page_count(script: &str) -> Option<i32> {
    let pattern = Regex::new(r"all_page\s*=\s*(\d+)").ok()?;
    pattern
        .captures(script)?
        .get(1)?
        .as_str()
        .parse::<i32>()
        .ok()
}

fn script_data(document: &Html) -> Option<String> {
    let selector = parse_selector("script").ok()?;
    document
        .select(&selector)
        .find(|script| {
            script
                .text()
                .collect::<String>()
                .to_lowercase()
                .contains("all_page")
        })
        .map(|script| script.text().collect())
}

#[async_trait]
impl Source for MangaHotWeb {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters())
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
        self.work_list(&format!("{BASE_URL}/ranking/")).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            let mut url = Url::parse(&format!("{BASE_URL}/search/"))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            url.query_pairs_mut().append_pair("keyword", query);
            return self.work_list(url.as_str()).await;
        }
        let Some(genre) = genre_id(changes) else {
            return self.work_list(&format!("{BASE_URL}/ranking/")).await;
        };
        let mut url = Url::parse(&format!("{BASE_URL}/genre/"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut().append_pair("genre_id", genre);
        self.work_list(url.as_str()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut updated = if fetch_details {
            self.details(&manga).await?
        } else {
            manga.clone()
        };
        updated.initialized = true;
        let updated_chapters = if fetch_chapters {
            self.chapters(&manga).await?
        } else {
            chapters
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                Some(format!(
                    "{BASE_URL}/works/free.php?story_id={}",
                    chapter.url
                ))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if is_locked(chapter) {
            return Ok(Vec::new());
        }
        let view = view_url(&chapter.url);
        let script = {
            let (document, _) = self.get_doc(&view).await?;
            script_data(&document)
                .ok_or_else(|| SourceError::Other("missing page count".to_owned()))?
        };
        let total = page_count(&script)
            .ok_or_else(|| SourceError::Other("missing page count".to_owned()))?;
        let mut windows = Vec::new();
        for page_no in (1..=total).step_by(5) {
            windows.push(self.page_files(&chapter.url, page_no, &view).await?);
        }
        Ok(merge_windows(windows)
            .iter()
            .enumerate()
            .map(|(index, file)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{BASE_URL}/app_img{file}#{PUZZLE_FRAGMENT}")),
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
        let clean = url.split('#').next().unwrap_or(&url).to_owned();
        let response = self.net.send(Request::get(clean)).await?.success()?;
        let fetched = if is_puzzle(&url) {
            Fetched {
                content_type: "image/jpeg".to_owned(),
                body: decode_and_unscramble(&response.body, &file_name(&url))?,
            }
        } else {
            response.into_fetched()
        };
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
    use scraper::{ElementRef, Node};

    use super::*;

    #[test]
    fn reads_the_page_count_from_the_reader_script() {
        assert_eq!(page_count("var all_page = 42;"), Some(42));
        assert_eq!(page_count("all_page=7"), Some(7));
        assert_eq!(page_count("nothing here"), None);
    }

    #[test]
    fn resolves_the_work_code_from_a_card_link() {
        let document = doc_from(
            r#"<div class="list_box1"><a class="parent" href="/works/detail.php?work_code=z_R0235"><div class="work_name">A</div><div><img src="/a.jpg"></div></a></div>"#,
        );
        let base = Url::parse(BASE_URL).unwrap();
        let cards = parse_selector("div.list_box1 a.parent[href*=work_code]").unwrap();
        let card: ElementRef<'_> = document.select(&cards).next().unwrap();
        let href = abs_url(&base, card, "href");
        assert_eq!(
            href,
            "https://web.mangahot.jp/works/detail.php?work_code=z_R0235"
        );
        assert_eq!(
            query_parameter(&href, "work_code").as_deref(),
            Some("z_R0235")
        );
        assert!(matches!(
            card.children().next().map(|child| child.value()),
            Some(Node::Element(_))
        ));
    }
}
