#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.gunnerkrigg.com";
const SOURCE_ID: i64 = 6_036_325_841_864_340_105;
const DESCRIPTION: &str = "Gunnerkrigg Court is a Science Fantasy webcomic by Tom Siddell about a strange young girl attending an equally strange school. The intricate story is deeply rooted in world mythology, but has a strong focus on science (chemistry and robotics, most prominently) as well.

Antimony Carver begins classes at the eponymous U.K. Boarding School, and soon notices that strange events are happening: a shadow creature follows her around; a robot calls her \"Mummy\"; a Rogat Orjak smashes in the dormitory roof; odd birds, ticking like clockwork, stand guard in out-of-the-way places.

Stranger still, in the middle of all this, Annie remains calm and polite to a fault.";

pub struct GunnerkriggCourt {
    info: SourceInfo,
    net: Net,
}

impl GunnerkriggCourt {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Gunnerkrigg Court".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Gunnerkrigg Court ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn create_manga() -> SManga {
        SManga {
            url: "/archives/".to_owned(),
            title: Some("Gunnerkrigg Court".to_owned()),
            thumbnail_url: Some("https://i.imgur.com/g2ukAIKh.jpg".to_owned()),
            artist: Some("Tom Siddell".to_owned()),
            author: Some("Tom Siddell".to_owned()),
            description: Some(DESCRIPTION.to_owned()),
            genre: None,
            status: 1,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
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

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn previous_element_sibling(element: ElementRef<'_>) -> Option<ElementRef<'_>> {
    element.prev_siblings().find_map(ElementRef::wrap)
}

fn chapter_name(title: &str, number: f32, raw: &str) -> String {
    let label = if number >= 0.0 {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "toInt() truncates the same way for page numbers"
        )]
        let truncated = number as i32;
        truncated.to_string()
    } else {
        raw.to_owned()
    };
    format!("{title} ({label})")
}

fn chapter_entries(doc: &Html) -> Result<Vec<(String, String, f32)>, SourceError> {
    let option_sel = selector("div.chapters option")?;
    Ok(doc
        .select(&option_sel)
        .filter(|element| element.attr("value").is_some())
        .map(|element| {
            let raw = element.attr("value").unwrap_or_default();
            let number = raw.parse::<f32>().unwrap_or(-1.0);
            let title = element
                .parent()
                .and_then(ElementRef::wrap)
                .and_then(previous_element_sibling)
                .map_or_else(|| "Chapter".to_owned(), jsoup_text);
            (
                format!("/?p={raw}"),
                chapter_name(&title, number, raw),
                number,
            )
        })
        .collect())
}

#[async_trait]
impl Source for GunnerkriggCourt {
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
            mangas: vec![Self::create_manga()],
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
        let response = self
            .net
            .send(Request::get(Self::manga_url(&manga)))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let mut chapter_list: Vec<SChapter> = chapter_entries(&doc)?
            .into_iter()
            .map(|(url, name, chapter_number)| SChapter {
                url,
                name,
                chapter_number,
                scanlator: None,
                date_upload: 0,
                memo: Map::new(),
                ..Default::default()
            })
            .collect();
        chapter_list.reverse();
        Ok(MangaUpdate {
            manga,
            chapters: chapter_list,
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
        let response = self
            .net
            .send(Request::get(Self::chapter_url(chapter)))
            .await?
            .success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let doc = Html::parse_document(&response.text());
        let image_sel = selector(".comic_image")?;
        Ok(doc
            .select(&image_sel)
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
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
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

    #[test]
    fn names_chapters_after_their_section_and_number() {
        assert_eq!(
            chapter_name("Chapter 103: A Short Time", 3345.0, "3345"),
            "Chapter 103: A Short Time (3345)"
        );
        assert_eq!(chapter_name("Chapter", -1.0, "12a"), "Chapter (12a)");
    }

    #[test]
    fn reads_options_with_the_section_heading_before_the_select() {
        let html = r#"<div class="chapters">
            <strong>Chapter 1: The Shadow and the Robot</strong>
            <select><option value='1'>Page 1</option></select>
        </div>"#;
        let entries = chapter_entries(&Html::parse_document(html)).expect("entries");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries.first().unwrap().0, "/?p=1");
        assert_eq!(
            entries.first().unwrap().1,
            "Chapter 1: The Shadow and the Robot (1)"
        );
        assert_eq!(entries.first().unwrap().2, 1.0);
    }
}
