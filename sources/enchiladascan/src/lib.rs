use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://enchiladascan.github.io/enchiladaweb";
const DOMAIN_URL: &str = "https://enchiladascan.github.io";
const SOURCE_ID: i64 = 8_884_198_347_282_365_114;
const NPE: &str = "java.lang.NullPointerException: null";

pub struct EnchiladaScan {
    info: SourceInfo,
    net: Net,
    catalog: Mutex<Option<Vec<Manga>>>,
}

impl EnchiladaScan {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "EnchiladaScan".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("EnchiladaScan ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            catalog: Mutex::new(None),
        }
    }

    async fn catalog(&self) -> Result<Vec<Manga>, SourceError> {
        if let Ok(cache) = self.catalog.lock()
            && let Some(items) = cache.as_ref()
        {
            return Ok(items.clone());
        }
        let response = self
            .net
            .send(
                Request::get(format!("{BASE_URL}/catalogo.json"))
                    .header("X-Requested-With", "XMLHttpRequest"),
            )
            .await?
            .success()?;
        let catalog: Catalog = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        if let Ok(mut cache) = self.catalog.lock() {
            *cache = Some(catalog.items.clone());
        }
        Ok(catalog.items)
    }

    async fn document(&self, url: String) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn fetch_image(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[derive(Deserialize)]
struct Catalog {
    items: Vec<Manga>,
}

#[derive(Deserialize, Clone)]
struct Manga {
    title: String,
    post_url: String,
    portada: String,
}

impl Manga {
    fn to_smanga(&self) -> SManga {
        SManga {
            title: Some(self.title.clone()),
            url: self.post_url.clone(),
            thumbnail_url: Some(format!("{BASE_URL}{}", self.portada)),
            ..SManga::default()
        }
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|error| SourceError::Other(error.to_string()))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn absolute(base: &Url, href: &str) -> String {
    base.join(href).map_or_else(|_| href.to_owned(), Into::into)
}

fn info_value(container: ElementRef<'_>, label: &str) -> Result<Option<String>, SourceError> {
    let items = selector(".manga-meta-list > li")?;
    Ok(container
        .select(&items)
        .find(|item| {
            jsoup_text(*item)
                .to_lowercase()
                .contains(&label.to_lowercase())
        })
        .map(own_text))
}

fn parse_status(text: Option<&str>) -> i32 {
    match text.map(str::to_lowercase).as_deref() {
        Some("en publicación") => 1,
        Some("finalizado") => 2,
        _ => 0,
    }
}

fn manga_details(document: &Html, base: &Url) -> Result<SManga, SourceError> {
    let main = selector("main.container")?;
    let title = selector(".manga-title")?;
    let cover = selector(".manga-cover img")?;
    let synopsis = selector(".manga-sinopsis")?;
    let container = document
        .select(&main)
        .next()
        .ok_or_else(|| SourceError::Other(NPE.to_owned()))?;
    let title = container
        .select(&title)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other(NPE.to_owned()))?;
    let image = container
        .select(&cover)
        .next()
        .ok_or_else(|| SourceError::Other(NPE.to_owned()))?;
    let author = info_value(container, "Autor")?;
    let artist = info_value(container, "Arte")?;
    let genre = info_value(container, "Género")?;
    let status = parse_status(info_value(container, "Estado")?.as_deref());
    Ok(SManga {
        title: Some(title),
        thumbnail_url: Some(absolute(base, image.attr("src").unwrap_or_default())),
        author,
        artist,
        genre,
        status,
        description: container.select(&synopsis).next().map(jsoup_text),
        ..SManga::default()
    })
}

fn chapter_list(document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let items = selector("ul#chaptersList > li")?;
    let anchor = selector("a")?;
    let title = selector(".cap-title")?;
    let mut chapters = Vec::new();
    for item in document.select(&items) {
        let link = item
            .select(&anchor)
            .next()
            .ok_or_else(|| SourceError::Other(NPE.to_owned()))?;
        let url = absolute(base, link.attr("href").unwrap_or_default());
        let name = item
            .select(&title)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other(NPE.to_owned()))?;
        chapters.push(SChapter {
            url: url.strip_prefix(DOMAIN_URL).unwrap_or(&url).to_owned(),
            name,
            ..SChapter::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

fn slugs(url: &Url) -> Result<(String, String), SourceError> {
    let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
    let chapter = segments
        .last()
        .ok_or_else(|| SourceError::Other("no chapter segment".to_owned()))?;
    let manga = segments
        .len()
        .checked_sub(2)
        .and_then(|index| segments.get(index))
        .ok_or_else(|| SourceError::Other("no manga segment".to_owned()))?;
    Ok(((*manga).to_owned(), (*chapter).to_owned()))
}

#[async_trait]
impl Source for EnchiladaScan {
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
            mangas: self.catalog().await?.iter().map(Manga::to_smanga).collect(),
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
            .catalog()
            .await?
            .iter()
            .filter(|manga| manga.title.to_lowercase().contains(&needle))
            .map(Manga::to_smanga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let document = self.document(format!("{BASE_URL}{}", manga.url)).await?;
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        let mut details = manga_details(&document, &base)?;
        details.url.clone_from(&manga.url);
        details.initialized = true;
        let chapters = chapter_list(&document, &base)?;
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
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{DOMAIN_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let tail = chapter.url.strip_suffix('/').unwrap_or(&chapter.url);
        let url = Url::parse(&format!("{DOMAIN_URL}{tail}"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let (manga_slug, chapter_slug) = slugs(&url)?;
        let response = self
            .net
            .send(
                Request::get(format!(
                    "{BASE_URL}/assets/mangas/{manga_slug}/{chapter_slug}/images.json"
                ))
                .header("X-Requested-With", "XMLHttpRequest"),
            )
            .await?
            .success()?;
        let images: Vec<String> = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_image(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_image(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_come_from_the_spanish_label() {
        assert_eq!(parse_status(Some("En publicación")), 1);
        assert_eq!(parse_status(Some("Finalizado")), 2);
        assert_eq!(parse_status(Some("Otro")), 0);
        assert_eq!(parse_status(None), 0);
    }

    #[test]
    fn chapter_urls_give_the_manga_and_chapter_slugs() {
        let url =
            Url::parse("https://enchiladascan.github.io/enchiladaweb/ririsa/cap201").expect("url");
        assert_eq!(slugs(&url), Ok(("ririsa".to_owned(), "cap201".to_owned())));
    }

    #[test]
    fn own_text_skips_child_elements() {
        let html = "<ul><li><strong>Autor:</strong> Yu Hashimoto</li></ul>";
        let document = Html::parse_document(html);
        let items = selector("li").expect("selector");
        let item = document.select(&items).next().expect("item");
        assert_eq!(own_text(item), "Yu Hashimoto");
        assert_eq!(jsoup_text(item), "Autor: Yu Hashimoto");
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
