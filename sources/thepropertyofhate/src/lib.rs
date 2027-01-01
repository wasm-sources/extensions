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

const BASE_URL: &str = "https://jolleycomics.com";
const THUMBNAIL_URL: &str = "https://jolleycomics.com/images/Index/tpoh.png";
const CHAPTER_LIST_URL: &str = "https://jolleycomics.com/TPoH/";

pub struct ThePropertyOfHate {
    info: SourceInfo,
    net: Net,
}

impl ThePropertyOfHate {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 7_307_224_992_915_342_074,
                name: "The Property of Hate".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("The Property of Hate ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga() -> SManga {
        SManga {
            url: BASE_URL.to_owned(),
            title: Some("The Property of Hate".to_owned()),
            thumbnail_url: Some(THUMBNAIL_URL.to_owned()),
            artist: Some("Sarah Jolley".to_owned()),
            author: Some("Sarah Jolley".to_owned()),
            status: 0,
            ..SManga::default()
        }
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((document, base))
    }

    async fn chapter_list(&self) -> Result<Vec<SChapter>, SourceError> {
        let (document, _) = self.get_document(CHAPTER_LIST_URL.to_owned()).await?;
        parse_chapter_options(&document)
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

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(element: ElementRef<'_>, attr: &str) -> String {
    let value = element.attr(attr).unwrap_or_default().trim();
    if value.is_empty() {
        return String::new();
    }
    Url::parse(BASE_URL)
        .ok()
        .and_then(|base| base.join(value).ok())
        .map_or_else(String::new, Into::into)
}

fn strip_base(url: &str) -> String {
    url.strip_prefix(BASE_URL).unwrap_or(url).to_owned()
}

fn parse_chapter_options(document: &Html) -> Result<Vec<SChapter>, SourceError> {
    let selector = parse_selector(r#"select.jumpbox option:not([value="-1"])"#)?;
    let mut chapters: Vec<SChapter> = Vec::new();
    let mut added_active = false;
    for option in document.select(&selector) {
        let is_bold = option
            .attr("style")
            .is_some_and(|style| style.contains("bold"));
        let current = i32::try_from(chapters.len()).unwrap_or(i32::MAX - 1) + 1;
        #[expect(
            clippy::as_conversions,
            clippy::cast_precision_loss,
            reason = "SChapter.chapter_number is f32"
        )]
        let chapter_number = current as f32;
        if is_bold {
            chapters.push(SChapter {
                url: strip_base(&abs_url(option, "value")),
                name: format!("#{current} - {}", text(option).trim()),
                chapter_number,
                ..SChapter::default()
            });
        } else if !added_active {
            let page_text = text(option);
            let chapter_name = page_text
                .split(" : Page")
                .next()
                .unwrap_or_default()
                .trim()
                .to_owned();
            let page_url = option.attr("value").unwrap_or_default();
            let chapter_url = match page_url.rsplit_once('/') {
                Some((prefix, _)) => format!("{prefix}/"),
                None => String::new(),
            };
            chapters.push(SChapter {
                url: strip_base(&chapter_url),
                name: format!("#{current} - {chapter_name}"),
                chapter_number,
                ..SChapter::default()
            });
            added_active = true;
        }
    }
    chapters.reverse();
    Ok(chapters)
}

#[async_trait]
impl Source for ThePropertyOfHate {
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
        Err(SourceError::Unsupported)
    }

    async fn manga_update(
        &self,
        _manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut manga = Self::manga();
        manga.initialized = true;
        let chapters = if fetch_chapters {
            self.chapter_list().await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|_| BASE_URL.to_owned()),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, _) = self
            .get_document(format!("{BASE_URL}{}", chapter.url))
            .await?;
        let selector =
            parse_selector(r#"select.jumpbox option:not([style*=bold]):not([value="-1"])"#)?;
        Ok(document
            .select(&selector)
            .enumerate()
            .map(|(index, option)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: abs_url(option, "value"),
                image_url: None,
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        let (document, _) = self.get_document(page.url.clone()).await?;
        let selector = parse_selector(".comic_comic > img")?;
        document
            .select(&selector)
            .next()
            .map(|image| abs_url(image, "src"))
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other(format!("no image on page {}", page.url)))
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

#[cfg(target_arch = "wasm32")]
mod wasm;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_base_keeps_relative_paths_and_trims_the_site() {
        assert_eq!(
            strip_base("https://jolleycomics.com/TPoH/The_Hook/"),
            "/TPoH/The_Hook/"
        );
        assert_eq!(strip_base("/TPoH/Script/"), "/TPoH/Script/");
    }

    #[test]
    fn abs_url_resolves_option_values_against_the_site() {
        let document = Html::parse_document(r#"<option value="/TPoH/Script/652">Script</option>"#);
        let selector = parse_selector("option").unwrap();
        let option = document.select(&selector).next().unwrap();
        assert_eq!(
            abs_url(option, "value"),
            "https://jolleycomics.com/TPoH/Script/652"
        );
    }

    #[test]
    fn bold_options_are_chapters_and_the_first_plain_option_is_the_active_one() {
        let html = r#"
            <select class="jumpbox">
              <option value="-1">------ Jump To ------</option>
              <option style="font-weight: bold;" value="/TPoH/One/">One</option>
              <option style="font-weight: bold;" value="/TPoH/Two/">Two</option>
              <option value="/TPoH/Three/10">Three : Page 10</option>
              <option value="/TPoH/Three/11">Three : Page 11</option>
            </select>
        "#;
        let document = Html::parse_document(html);
        let chapters = parse_chapter_options(&document).unwrap();
        let urls: Vec<&str> = chapters
            .iter()
            .map(|chapter| chapter.url.as_str())
            .collect();
        assert_eq!(urls, ["/TPoH/Three/", "/TPoH/Two/", "/TPoH/One/"]);
        assert_eq!(chapters.first().unwrap().name, "#3 - Three");
        assert_eq!(chapters.get(1).unwrap().name, "#2 - Two");
        assert_eq!(chapters.get(2).unwrap().name, "#1 - One");
        assert_eq!(chapters.get(2).unwrap().chapter_number, 1.0);
    }
}
