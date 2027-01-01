use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentaimode.com";
const SOURCE_ID: i64 = 5_208_759_847_357_095_642;
const NPE: &str = "java.lang.NullPointerException: null";
const ADDITIONAL_INFOS: &[&str] = &["Serie", "Tipo", "Personajes", "Idioma"];
const UNRESERVED: &str = "-._~";

pub struct HentaiMode {
    info: SourceInfo,
    net: Net,
}

impl HentaiMode {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "HentaiMode".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("HentaiMode ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn base_url() -> Result<Url, SourceError> {
        Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))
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
    element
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
        .collect::<String>()
}

fn absolute(base: &Url, href: &str) -> String {
    base.join(href).map_or_else(|_| href.to_owned(), Into::into)
}

fn without_domain(url: &str) -> String {
    url.strip_prefix(BASE_URL).unwrap_or(url).to_owned()
}

fn parse_manga_list(document: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let entries = selector("div.row div[class*=\"book-list\"] > a")?;
    let description = selector(".book-description > p")?;
    let image = selector("img")?;
    document
        .select(&entries)
        .map(|element| {
            let href = absolute(base, element.attr("href").unwrap_or_default());
            let title = element
                .select(&description)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other(NPE.to_owned()))?;
            let thumbnail_url = element
                .select(&image)
                .next()
                .map(|image| absolute(base, image.attr("src").unwrap_or_default()));
            Ok(SManga {
                url: without_domain(&href),
                title: Some(title),
                thumbnail_url,
                ..SManga::default()
            })
        })
        .collect()
}

fn get_info(info: ElementRef<'_>, text: &str) -> Result<Option<String>, SourceError> {
    let containers = selector("div.tag-container")?;
    let tags = selector("a.tag")?;
    let mut values: Vec<String> = Vec::new();
    for container in info.select(&containers) {
        if own_text(container).contains(text) {
            values.extend(container.select(&tags).map(jsoup_text));
        }
    }
    let joined = values.join(", ");
    Ok((!joined.is_empty()).then_some(joined))
}

fn manga_details(document: &Html, base: &Url) -> Result<SManga, SourceError> {
    let cover = selector("div#cover img")?;
    let info_selector = selector("div#info-block > div#info")?;
    let heading = selector("h1")?;
    let info = document
        .select(&info_selector)
        .next()
        .ok_or_else(|| SourceError::Other(NPE.to_owned()))?;
    let title = info
        .select(&heading)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other(NPE.to_owned()))?;
    let mut description = String::new();
    for name in ADDITIONAL_INFOS {
        if let Some(value) = get_info(info, name)? {
            let _formatted = writeln!(description, "{name}: {value}");
        }
    }
    Ok(SManga {
        title: Some(title),
        thumbnail_url: document
            .select(&cover)
            .next()
            .map(|image| absolute(base, image.attr("src").unwrap_or_default())),
        genre: get_info(info, "Categorías")?,
        author: get_info(info, "Grupo")?,
        artist: get_info(info, "Artista")?,
        description: Some(description),
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        ..SManga::default()
    })
}

fn substring_after<'a>(text: &'a str, pattern: &str) -> &'a str {
    text.split_once(pattern).map_or(text, |(_, rest)| rest)
}

fn substring_before<'a>(text: &'a str, pattern: &str) -> &'a str {
    text.split_once(pattern).map_or(text, |(head, _)| head)
}

fn page_paths(script: &str) -> Vec<String> {
    let body = substring_after(script, "pages = [");
    let body = substring_before(body, ",]");
    let body = substring_before(body, "]");
    body.split(',')
        .map(|entry| {
            substring_before(substring_after(substring_after(entry, ":"), "\""), "\"").to_owned()
        })
        .collect()
}

fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let character = char::from(byte);
        if character.is_ascii_alphanumeric() || UNRESERVED.contains(character) {
            out.push(character);
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[async_trait]
impl Source for HentaiMode {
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
        let document = self.document(format!("{BASE_URL}/")).await?;
        Ok(MangasPage {
            mangas: parse_manga_list(&document, &Self::base_url()?)?,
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
        if query.encode_utf16().count() < 3 {
            return Err(SourceError::Other(
                "java.lang.IllegalArgumentException: Please use at least 3 characters!".to_owned(),
            ));
        }
        let url = format!("{BASE_URL}/buscar?s={}", encode(query));
        let document = self.document(url).await?;
        Ok(MangasPage {
            mangas: parse_manga_list(&document, &Self::base_url()?)?,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut updated = if fetch_details {
            let document = self.document(format!("{BASE_URL}{}", manga.url)).await?;
            manga_details(&document, &Self::base_url()?)?
        } else {
            manga.clone()
        };
        updated.initialized = true;
        let chapter = SChapter {
            url: manga.url.replace("/g/", "/leer/"),
            name: "Chapter".to_owned(),
            chapter_number: 1.0,
            ..SChapter::default()
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters: vec![chapter],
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
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let document = self.document(format!("{BASE_URL}{}", chapter.url)).await?;
        let scripts = selector("script")?;
        let script = document
            .select(&scripts)
            .find(|script| script.text().collect::<String>().contains("page_image"))
            .ok_or_else(|| SourceError::Other(NPE.to_owned()))?
            .text()
            .collect::<String>();
        Ok(page_paths(&script)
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
    fn page_paths_come_out_of_the_reader_script() {
        let script = r#"var pages = [{"page_image":"https://h1.kmcdn.top/es/0.jpg"},{"page_image":"https://h1.kmcdn.top/es/1.jpg"}];"#;
        assert_eq!(
            page_paths(script),
            vec![
                "https://h1.kmcdn.top/es/0.jpg".to_owned(),
                "https://h1.kmcdn.top/es/1.jpg".to_owned()
            ]
        );
    }

    #[test]
    fn page_paths_ignore_the_closing_bracket() {
        let script = r#"pages = [{"page_image":"a.jpg"},{"page_image":"b.jpg"}]"#;
        assert_eq!(
            page_paths(script),
            vec!["a.jpg".to_owned(), "b.jpg".to_owned()]
        );
    }

    #[test]
    fn urls_lose_their_domain() {
        assert_eq!(without_domain("https://hentaimode.com/g/2053"), "/g/2053");
        assert_eq!(without_domain("/g/2053"), "/g/2053");
    }

    #[test]
    fn search_queries_are_percent_encoded() {
        assert_eq!(encode("love"), "love");
        assert_eq!(encode("amor mío"), "amor%20m%C3%ADo");
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
