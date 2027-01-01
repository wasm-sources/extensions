#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod markdown;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ComicData, ReaderImage};

pub type Clock = std::sync::Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://ahri-gallery.com";
const SOURCE_NAME: &str = "Ahri Gallery";

const LANGS: &[(&str, i64); 16] = &[
    ("all", 6_328_598_225_352_606_131),
    ("de", 4_412_688_559_575_210_949),
    ("en", 4_258_304_358_617_590_905),
    ("es", 2_856_239_890_980_432_357),
    ("fr", 5_937_177_378_021_211_964),
    ("hu", 8_915_550_428_254_109_518),
    ("it", 4_379_891_807_461_663_275),
    ("ja", 1_960_348_568_282_192_357),
    ("ko", 2_272_968_505_628_123_821),
    ("nl", 9_085_357_847_141_928_759),
    ("pl", 7_827_272_650_923_841_198),
    ("pt-BR", 3_048_011_790_006_528_311),
    ("ru", 4_329_145_079_584_492_278),
    ("th", 3_829_920_968_364_015_322),
    ("vi", 5_024_798_663_886_457_296),
    ("zh", 1_372_423_715_108_515_770),
];

const CATEGORIES: &[(&str, &str)] = &[
    ("All", "0"),
    ("Doujinshi", "4"),
    ("Manga", "6"),
    ("Artist CG", "3"),
    ("Game CG", "8"),
    ("Western", "2"),
    ("Non-H", "5"),
    ("Image Set", "1"),
    ("Misc", "7"),
];

const SORTS: &[(&str, &str, &str)] = &[
    ("From New To Old", "default", "DESC"),
    ("From Old to New", "default", "ASC"),
    ("Popular Collection", "fav", "DESC"),
    ("Comic Score", "rating", "DESC"),
    ("Number of Ratings", "nrating", "DESC"),
];

const CATEGORY_POSITION: i32 = 0;
const SORT_POSITION: i32 = 1;

pub struct AhriGallery {
    info: SourceInfo,
    net: Net,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(tag) if tag.name() == "br" => Some(" "),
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

fn resolve_url(base: &Url, raw: &str) -> String {
    let value = raw.trim();
    if value.starts_with("//") {
        return format!("{}:{value}", base.scheme());
    }
    if let Some((scheme, _)) = value.split_once(':')
        && !scheme.is_empty()
        && scheme
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'))
    {
        return value.to_owned();
    }
    let mut origin = format!(
        "{}://{}",
        base.scheme(),
        base.host_str().unwrap_or_default()
    );
    if let Some(port) = base.port() {
        origin.push(':');
        origin.push_str(&port.to_string());
    }
    let relative = value.strip_prefix("./").unwrap_or(value);
    if relative.starts_with('/') {
        return format!("{origin}{relative}");
    }
    let directory = base
        .path()
        .rsplit_once('/')
        .map_or("/", |(directory, _)| directory);
    format!("{origin}{directory}/{relative}")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    match element.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => resolve_url(base, value),
        _ => String::new(),
    }
}

fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(base_selector) = Selector::parse("base[href]")
        && let Some(base_element) = doc.select(&base_selector).next()
        && let Some(href) = base_element.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn strip_domain(url: &str) -> String {
    let Ok(parsed) = Url::parse(url) else {
        return url.to_owned();
    };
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
}

fn percent_encode(out: &mut String, ch: char) {
    let mut buffer = [0u8; 4];
    for byte in ch.encode_utf8(&mut buffer).as_bytes() {
        let _formatted = std::fmt::Write::write_fmt(out, format_args!("%{byte:02X}"));
    }
}

fn query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '"' | '#' | '<' | '>' | '&' | '=' | '%' => percent_encode(&mut out, ch),
            ch if ch.is_whitespace() || (u32::from(ch)) < 0x20 || ch == '\u{7f}' => {
                percent_encode(&mut out, ch);
            }
            ch => out.push(ch),
        }
    }
    out
}

fn script_value(script: &str, prefix: &str) -> Option<String> {
    script.lines().map(str::trim).find_map(|line| {
        line.strip_prefix(prefix)
            .map(|value| value.strip_suffix(';').unwrap_or(value).to_owned())
    })
}

fn script_with(doc: &Html, needle: &str) -> Result<String, SourceError> {
    let scripts = selector("script")?;
    let needle = needle.to_lowercase();
    doc.select(&scripts)
        .find(|script| {
            script
                .text()
                .collect::<String>()
                .to_lowercase()
                .contains(&needle)
        })
        .map(|script| script.text().collect::<String>())
        .ok_or_else(|| SourceError::Other(format!("script with {needle} not found")))
}

fn comic_data(doc: &Html) -> Result<ComicData, SourceError> {
    let script = script_with(doc, "var comic_data")?;
    let json = script_value(&script, "var comic_data = ")
        .ok_or_else(|| SourceError::Other("comic data not found".to_owned()))?;
    serde_json::from_str(&json).map_err(|error| SourceError::Other(error.to_string()))
}

fn category_value(filters: &[FilterChange]) -> String {
    let state = filters
        .iter()
        .find(|change| change.position == CATEGORY_POSITION)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok());
    CATEGORIES
        .get(state.unwrap_or(0))
        .map_or_else(|| "0".to_owned(), |(_, value)| (*value).to_owned())
}

fn sort_value(filters: &[FilterChange]) -> (&'static str, &'static str) {
    let state = filters
        .iter()
        .find(|change| change.position == SORT_POSITION)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok());
    SORTS
        .get(state.unwrap_or(0))
        .map_or(("default", "DESC"), |(_, sort, order)| (*sort, *order))
}

fn list_url(page: i32, sort: &str, order: &str) -> String {
    format!("{BASE_URL}/index.php?route=comic/list&sort={sort}&order={order}&page={page}")
}

impl AhriGallery {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = LANGS
            .iter()
            .find(|(code, _)| *code == lang)
            .map_or(LANGS[0].1, |(_, id)| *id);
        Self {
            info: SourceInfo {
                id,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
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
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn gallery_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        parse_gallery_list(&doc, &base)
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

fn parse_gallery_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let groups = selector(".gallery-group")?;
    let title_link = selector("h5.title a")?;
    let image = selector(".image-inner img")?;
    let mut mangas = Vec::new();
    for item in doc.select(&groups) {
        let link = item
            .select(&title_link)
            .next()
            .ok_or_else(|| SourceError::Other("gallery title link not found".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(link.attr("title").unwrap_or_default().to_owned())
                .filter(|title| !title.is_empty()),
            thumbnail_url: item
                .select(&image)
                .next()
                .map(|image| abs_url(base, image, "src")),
            ..SManga::default()
        });
    }
    let pagination = selector(".pagination a")?;
    let has_next_page = doc.select(&pagination).any(|link| own_text(link) == ">");
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn reader_images(doc: &Html, base_url: &Url) -> Result<Vec<Page>, SourceError> {
    let script = script_with(doc, "Image_List")?;
    let images: Vec<ReaderImage> = script_value(&script, "Image_List = ")
        .and_then(|json| serde_json::from_str(&json).ok())
        .ok_or_else(|| SourceError::Other("image list not found".to_owned()))?;
    let servers: std::collections::BTreeMap<String, Vec<String>> =
        script_value(&script, "var IMAGE_SERVER = ")
            .and_then(|json| serde_json::from_str(&json).ok())
            .ok_or_else(|| SourceError::Other("image servers not found".to_owned()))?;
    let server_key = script_value(&script, "var image_server_id = ")
        .ok_or_else(|| SourceError::Other("image server id not found".to_owned()))?;
    let folder = script_value(&script, "var IMAGE_FOLDER = ")
        .map_or_else(String::new, |folder| folder.trim_matches('"').to_owned());
    let server = servers
        .get(&server_key)
        .filter(|server| !server.is_empty())
        .ok_or_else(|| SourceError::Other("image server missing".to_owned()))?;
    Ok(images
        .iter()
        .zip(server.iter().cycle())
        .enumerate()
        .map(|(index, (image, host))| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(resolve_url(
                base_url,
                &format!("{host}{folder}{}.{}", image.sort, image.file_extension()),
            )),
            music_key: None,
        })
        .collect())
}

#[async_trait]
impl Source for AhriGallery {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Category".to_owned(),
                values: CATEGORIES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Sort".to_owned(),
                values: SORTS
                    .iter()
                    .map(|(label, _, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.gallery_list(&list_url(page, "fav", "DESC")).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.gallery_list(&list_url(page, "default", "DESC")).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let (sort, order) = sort_value(filters);
        let mut url = format!(
            "{}&category_id={}",
            list_url(page, sort, order),
            category_value(filters)
        );
        if !query.trim().is_empty() {
            url.push_str("&search_key=");
            url.push_str(&query_encode(query.trim()));
        }
        self.gallery_list(&url).await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        let data = comic_data(&doc)?;
        let cover_selector = selector(".gallery_card img")?;
        let cover = doc
            .select(&cover_selector)
            .next()
            .map(|image| abs_url(&base, image, "src"));
        let chapter = data.to_chapter(manga.url.clone());
        data.to_smanga(&mut manga, cover, &self.info.lang);
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters: vec![chapter],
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
        let reader = {
            let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
            let reader_link = selector(r#"a[href*="route=comic/reader"]"#)?;
            doc.select(&reader_link)
                .next()
                .map(|link| abs_url(&base, link, "href"))
                .ok_or_else(|| SourceError::Other("reader link not found".to_owned()))?
        };
        let (reader_doc, _) = self.get_doc(&reader).await?;
        let base_url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid url {BASE_URL}: {error}")))?;
        reader_images(&reader_doc, &base_url)
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .as_deref()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
        let fetched = self.fetch_to_file(url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}
