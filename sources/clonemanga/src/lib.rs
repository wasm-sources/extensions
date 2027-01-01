#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manga.clone-army.org";
const SOURCE_ID: i64 = 5_740_849_136_135_469_941;

static PAGE_REGEX: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"&page=(.*)&lang=").ok());

pub struct CloneManga {
    info: SourceInfo,
    net: Net,
}

impl CloneManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Clone Manga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Clone Manga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn fetch_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn popular_mangas(&self) -> Result<Vec<SManga>, SourceError> {
        let (doc, _base) = self
            .fetch_document(&format!("{BASE_URL}/viewer_landing.php"))
            .await?;
        let container_sel = selector(".comicPreviewContainer")?;
        let preview_sel = selector(".comicPreview")?;
        let link_sel = selector("a")?;
        let title_sel = selector("h3")?;
        let description_sel = selector("h4")?;
        let mut mangas = Vec::new();
        for container in doc.select(&container_sel) {
            let preview = container.select(&preview_sel).next();
            let style = preview
                .and_then(|element| element.attr("style"))
                .unwrap_or_default();
            let link = container
                .select(&link_sel)
                .next()
                .and_then(|element| element.attr("href"))
                .unwrap_or_default();
            let title = container
                .select(&title_sel)
                .next()
                .map_or_else(String::new, jsoup_text);
            let description = container
                .select(&description_sel)
                .next()
                .map_or_else(String::new, jsoup_text);
            mangas.push(SManga {
                url: format!("/{}", link.strip_prefix('/').unwrap_or(link)),
                title: Some(title),
                thumbnail_url: Some(thumbnail_url(style)?),
                artist: Some("Dan Kim".to_owned()),
                author: Some("Dan Kim".to_owned()),
                description: Some(description),
                genre: None,
                status: 0,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: Map::new(),
                ..Default::default()
            });
        }
        Ok(mangas)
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

fn thumbnail_url(style: &str) -> Result<String, SourceError> {
    let start = style
        .find("site/themes")
        .ok_or_else(|| SourceError::Other("comic preview has no theme image".to_owned()))?;
    let end = style
        .find(')')
        .ok_or_else(|| SourceError::Other("comic preview has no theme image".to_owned()))?;
    let image = style
        .get(start..end)
        .ok_or_else(|| SourceError::Other("comic preview has no theme image".to_owned()))?;
    Ok(format!("{BASE_URL}/{image}"))
}

fn series_path(location: &str) -> String {
    location
        .strip_prefix(BASE_URL)
        .map_or_else(|| location.to_owned(), str::to_owned)
}

fn chapter_count(script: &str) -> Result<usize, SourceError> {
    PAGE_REGEX
        .as_ref()
        .and_then(|regex| regex.captures_iter(script).nth(3))
        .and_then(|captures| captures.get(1))
        .and_then(|matched| matched.as_str().trim().parse::<usize>().ok())
        .ok_or_else(|| SourceError::Other("chapter count not found".to_owned()))
}

#[async_trait]
impl Source for CloneManga {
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
            mangas: self.popular_mangas().await?,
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
            .popular_mangas()
            .await?
            .into_iter()
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .is_some_and(|title| title.to_lowercase().contains(&needle))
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
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        manga.initialized = true;
        let (doc, base) = self.fetch_document(&Self::manga_url(&manga)).await?;
        let path = series_path(base.as_str());
        let script_sel = selector("script")?;
        let script = doc
            .select(&script_sel)
            .nth(3)
            .map(|element| element.text().collect::<String>())
            .ok_or_else(|| SourceError::Other("chapter script not found".to_owned()))?;
        let count = chapter_count(&script)?;
        let mut chapter_list: Vec<SChapter> = (1..=count)
            .map(|number| SChapter {
                url: format!("{path}&page={number}"),
                name: format!("Chapter {number}"),
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_precision_loss,
                    reason = "chapter_number is f32, same as Kotlin's toFloat()"
                )]
                chapter_number: number as f32,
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
        let (doc, base) = self.fetch_document(&Self::chapter_url(chapter)).await?;
        let container_sel = selector(".subsectionContainer")?;
        let image_sel = selector("img")?;
        let image_url = doc
            .select(&container_sel)
            .next()
            .and_then(|container| container.select(&image_sel).next())
            .map(|image| abs_url(&base, image, "src"))
            .ok_or_else(|| SourceError::Other("page image not found".to_owned()))?;
        Ok(vec![Page {
            index: 1,
            url: String::new(),
            image_url: Some(image_url),
            music_key: None,
        }])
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
    fn extracts_the_preview_image_from_the_inline_style() {
        let style = "background: url(site/themes/2013b/comicpreview_witches.png);";
        assert_eq!(
            thumbnail_url(style).expect("thumbnail"),
            "https://manga.clone-army.org/site/themes/2013b/comicpreview_witches.png"
        );
        assert!(thumbnail_url("background: none").is_err());
    }

    #[test]
    fn strips_the_site_origin_from_the_page_location() {
        assert_eq!(
            series_path("https://manga.clone-army.org/viewer.php?series=witches"),
            "/viewer.php?series=witches"
        );
    }

    #[test]
    fn takes_the_fourth_page_link_as_the_chapter_count() {
        let script = "a='&page=1&lang='\nb='&page=2&lang='\nc='&page=1&lang='\nd='&page=8&lang='";
        assert_eq!(chapter_count(script).expect("count"), 8);
        assert!(chapter_count("no links here").is_err());
    }
}
