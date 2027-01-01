#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://politeandgood.com";
const SOURCE_ID: i64 = 2_175_678_633_501_332_475;
const NAME: &str = "Broccoli Soup";
const ARCHIVE_PATH: &str = "/comic/archive";
const CHARACTER_SUMMARY_SLUG: &str = "comic-characters";
const CHARACTER_SUMMARY_PATH: &str = "/comic-characters";
const TEXT_INTERCEPTOR_HOST: &str = "tachiyomi-lib-textinterceptor";

pub struct BroccoliSoup {
    info: SourceInfo,
    net: Net,
}

impl BroccoliSoup {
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

    fn manga() -> SManga {
        SManga {
            title: Some(NAME.to_owned()),
            url: ARCHIVE_PATH.to_owned(),
            author: Some("Secret Pie".to_owned()),
            artist: Some("Secret Pie".to_owned()),
            description: Some(
                " Hello there! How is the Weather? This comic is made by me, Secret Pie. I am a pie with legs who draws comics and makes music. I am also an entomologist."
                    .to_owned(),
            ),
            thumbnail_url: Some(
                "https://politeandgood.com/assets/images/static/Bocki%20(correct%20size).png"
                    .to_owned(),
            ),
            ..SManga::default()
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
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

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn character_summary_chapter() -> SChapter {
    SChapter {
        url: CHARACTER_SUMMARY_PATH.to_owned(),
        name: "Characters".to_owned(),
        chapter_number: 0.0,
        ..SChapter::default()
    }
}

fn parse_chapters(document: &Html) -> Result<Vec<SChapter>, SourceError> {
    let marker_selector = selector("li.archive-marker")?;
    let arc_title_selector = selector(".archive-header .marker-title")?;
    let page_selector = selector("li.archive-page")?;
    let link_selector = selector("a")?;
    let title_selector = selector("span.page-title")?;
    let mut arc_indexes: HashMap<String, i32> = HashMap::new();
    let mut chapters = vec![character_summary_chapter()];
    for group in document.select(&marker_selector) {
        let arc_title = group.select(&arc_title_selector).next().map(jsoup_text);
        for chapter in group.select(&page_selector) {
            let Some(link) = chapter.select(&link_selector).next() else {
                continue;
            };
            let Some(title_element) = link.select(&title_selector).next() else {
                continue;
            };
            let url = link.attr("href").unwrap_or_default();
            let number = url
                .rsplit('/')
                .next()
                .and_then(|part| part.parse::<i32>().ok());
            let mut parts: Vec<String> = Vec::new();
            if let Some(number) = number {
                parts.push(format!("{number}:"));
            }
            parts.push(jsoup_text(title_element));
            if let Some(arc_title) = &arc_title {
                let index = arc_indexes.get(arc_title).copied().unwrap_or(0) + 1;
                arc_indexes.insert(arc_title.clone(), index);
                parts.push(format!("({arc_title} #{index})"));
            }
            chapters.push(SChapter {
                url: strip_domain(url),
                name: parts.join(" "),
                chapter_number: number.map_or(-1.0, chapter_number_f32),
                ..SChapter::default()
            });
        }
    }
    chapters.reverse();
    Ok(chapters)
}

fn chapter_number_f32(number: i32) -> f32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "SChapter.chapter_number is f32 (ADR-010)"
    )]
    let value = number as f32;
    value
}

fn android_uri_encode(value: &str) -> String {
    use std::fmt::Write as _;

    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let ch = char::from(byte);
        if ch.is_ascii_alphanumeric() || "-_.!~*'()".contains(ch) {
            out.push(ch);
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn text_page_url(title: &str, text: &str) -> String {
    format!(
        "http://{TEXT_INTERCEPTOR_HOST}/{}/{}",
        android_uri_encode(title),
        android_uri_encode(text)
    )
}

fn is_character_summary(section: ElementRef<'_>, figure: &Selector, content: &Selector) -> bool {
    section.select(figure).next().is_some() || section.select(content).next().is_some()
}

fn section_header(section: ElementRef<'_>) -> Option<String> {
    section
        .children()
        .filter_map(ElementRef::wrap)
        .find(|child| matches!(child.value().name(), "h1" | "h2" | "h3" | "h4"))
        .map(jsoup_text)
}

fn character_summary_pages(document: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let section_selector = selector("section.static-block")?;
    let figure_selector = selector("figure")?;
    let content_selector = selector("div.block-content")?;
    let image_selector = selector("figure img")?;
    let mut pages = Vec::new();
    for section in document.select(&section_selector) {
        if !is_character_summary(section, &figure_selector, &content_selector) {
            continue;
        }
        let header = section_header(section);
        let body = section.select(&content_selector).next().map(jsoup_text);
        let image = section
            .select(&image_selector)
            .next()
            .map(|image| abs_url(base, image, "src"))
            .filter(|url| !url.is_empty());
        let mut index: i32 = 0;
        if header.is_some() || body.is_some() {
            let title = header.unwrap_or_default();
            let text = body.unwrap_or_default();
            pages.push(Page {
                index,
                url: String::new(),
                image_url: Some(text_page_url(title.trim(), text.trim())),
                music_key: None,
            });
            index += 1;
        }
        if let Some(image) = image {
            pages.push(Page {
                index,
                url: String::new(),
                image_url: Some(image),
                music_key: None,
            });
        }
    }
    Ok(pages)
}

#[async_trait]
impl Source for BroccoliSoup {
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
            mangas: vec![Self::manga()],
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
        Ok(MangasPage {
            mangas: Vec::new(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let chapters = if fetch_chapters {
            let response = self
                .net
                .send(Request::get(Self::manga_url(&manga)))
                .await?
                .success()?;
            let document = Html::parse_document(&response.text());
            parse_chapters(&document)?
        } else {
            chapters
        };
        let mut details = Self::manga();
        details.initialized = true;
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{BASE_URL}{}", chapter.url);
        let response = self.net.send(Request::get(&url)).await?.success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let last_segment = base
            .path_segments()
            .and_then(|mut segments| segments.next_back().map(str::to_owned));
        let document = Html::parse_document(&response.text());
        if last_segment.as_deref() == Some(CHARACTER_SUMMARY_SLUG) {
            return character_summary_pages(&document, &base);
        }
        let image_selector = selector("#comic img")?;
        Ok(document
            .select(&image_selector)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "src")),
                music_key: None,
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
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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
    fn text_pages_are_android_uri_encoded() {
        assert_eq!(
            text_page_url("Hello", "a b/c"),
            "http://tachiyomi-lib-textinterceptor/Hello/a%20b%2Fc"
        );
    }

    #[test]
    fn chapter_titles_carry_the_arc_counter() {
        let html = r#"
            <ul>
              <li class="archive-marker">
                <div class="archive-header"><h3 class="marker-title">VOID</h3></div>
                <ul>
                  <li class="archive-page"><a href="/comic/1"><span class="page-title">One </span></a></li>
                  <li class="archive-page"><a href="/comic/2"><span class="page-title">Two</span></a></li>
                </ul>
              </li>
              <li class="archive-marker">
                <div class="archive-header"><h3 class="marker-title">VOID</h3></div>
                <ul>
                  <li class="archive-page"><a href="/comic/3"><span class="page-title">Three</span></a></li>
                </ul>
              </li>
            </ul>"#;
        let document = Html::parse_document(html);
        let chapters = parse_chapters(&document).unwrap();
        let names: Vec<&str> = chapters.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "3: Three (VOID #3)",
                "2: Two (VOID #2)",
                "1: One (VOID #1)",
                "Characters"
            ]
        );
        assert_eq!(chapters.first().unwrap().chapter_number, 3.0);
    }
}
