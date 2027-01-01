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
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://dbnewhope.com";
const SOURCE_ID: i64 = 909_008_906_078_523_978;

struct LangEntry {
    title: &'static str,
    list_path: &'static str,
    landing_path: &'static str,
}

const LANGUAGES: &[LangEntry] = &[
    LangEntry {
        title: "DB New Hope (English)",
        list_path: "/english/chapters.php",
        landing_path: "/english.php",
    },
    LangEntry {
        title: "DB New Hope (Français)",
        list_path: "/francais/chapitres.php",
        landing_path: "/francais.php",
    },
    LangEntry {
        title: "DB New Hope (Español)",
        list_path: "/espanol/capitulos.php",
        landing_path: "/espanol.php",
    },
];

static CHAPTER_NUMBER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(?:chapter|chapitre|cap[ií]tulo)\s*([0-9]+)").ok());

pub struct DBNewHope {
    info: SourceInfo,
    net: Net,
}

impl DBNewHope {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "DB New Hope".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("DB New Hope ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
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

fn entry_manga(entry: &LangEntry) -> SManga {
    SManga {
        url: entry.list_path.to_owned(),
        title: Some(entry.title.to_owned()),
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        ..SManga::default()
    }
}

fn entry_for(manga: &SManga) -> Result<&'static LangEntry, SourceError> {
    LANGUAGES
        .iter()
        .find(|entry| entry.list_path == manga.url)
        .or_else(|| LANGUAGES.first())
        .ok_or_else(|| SourceError::Other("no languages".to_owned()))
}

#[async_trait]
impl Source for DBNewHope {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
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
            mangas: LANGUAGES.iter().map(entry_manga).collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: LANGUAGES.iter().map(entry_manga).collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let needle = query.to_lowercase();
        Ok(MangasPage {
            mangas: LANGUAGES
                .iter()
                .filter(|entry| entry.title.to_lowercase().contains(&needle))
                .map(entry_manga)
                .collect(),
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
        let entry = entry_for(&manga)?;
        let details = {
            let (doc, base) = self
                .get_doc(&format!("{BASE_URL}{}", entry.landing_path))
                .await?;
            parse_manga_details(&doc, &base, entry)
        };
        let chapters = {
            let (doc, base) = self
                .get_doc(&format!("{BASE_URL}{}", entry.list_path))
                .await?;
            parse_chapter_list(&doc, &base)
        };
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_base = chapter.url.split("?page=").next().unwrap_or(&chapter.url);
        let (page_count, first_url) = {
            let (doc, base) = self.get_doc(chapter_base).await?;
            let options = selector("div.nav select option")?;
            let page_count = doc.select(&options).count().max(1);
            (page_count, page_image(&doc, &base)?)
        };
        let mut urls = vec![first_url];
        for page in 2..=page_count {
            let (doc, base) = self.get_doc(&format!("{chapter_base}?page={page}")).await?;
            urls.push(page_image(&doc, &base)?);
        }
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            })
            .collect())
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
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn find_first<'a>(doc: &'a Html, css: &str) -> Option<ElementRef<'a>> {
    let selector = Selector::parse(css).ok()?;
    doc.select(&selector).next()
}

fn find_all<'a>(doc: &'a Html, css: &str) -> Vec<ElementRef<'a>> {
    Selector::parse(css).map_or_else(|_| Vec::new(), |selector| doc.select(&selector).collect())
}

fn parse_manga_details(doc: &Html, base: &Url, entry: &LangEntry) -> SManga {
    let thumbnail_url =
        find_first(doc, "img.masthead-avatar").map(|element| abs_url(base, element, "src"));
    let welcome = find_first(doc, "header p.masthead-subheading")
        .map_or_else(String::new, |element| jsoup_text(element).trim().to_owned());
    let sagas = find_all(doc, "section#sagas p")
        .into_iter()
        .map(jsoup_text)
        .map(|text| text.trim().to_owned())
        .collect::<Vec<_>>();
    let fallback = find_first(doc, "meta[name=description]")
        .and_then(|meta| meta.attr("content"))
        .map(str::to_owned);
    let description = build_description(&welcome, &sagas, fallback);
    SManga {
        url: entry.list_path.to_owned(),
        title: Some(entry.title.to_owned()),
        thumbnail_url,
        description,
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        ..SManga::default()
    }
}

fn build_description(welcome: &str, sagas: &[String], fallback: Option<String>) -> Option<String> {
    let mut parts = Vec::new();
    if !welcome.trim().is_empty() {
        parts.push(welcome.trim().to_owned());
    }
    for saga in sagas {
        let saga = saga.trim();
        if saga.chars().count() > 60 && !saga.is_empty() {
            parts.push(saga.to_owned());
        }
    }
    if parts.is_empty() {
        fallback
    } else {
        Some(parts.join("\n\n"))
    }
}

fn parse_chapter_list(doc: &Html, base: &Url) -> Vec<SChapter> {
    let Ok(cards) = selector("div.card") else {
        return Vec::new();
    };
    let mut chapters: Vec<SChapter> = doc
        .select(&cards)
        .filter_map(|card| chapter_from_card(card, base))
        .collect();
    chapters.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
    chapters
}

fn chapter_from_card(card: ElementRef<'_>, base: &Url) -> Option<SChapter> {
    let links = selector("a[href]").ok()?;
    let mut anchors = card.select(&links);
    if !anchors.any(|anchor| anchor.attr("href").is_some_and(|h| h.ends_with("/01.php"))) {
        return None;
    }
    let link = card.select(&links).next()?;
    let title = selector("h5.card-title").ok()?;
    let name = card
        .select(&title)
        .next()
        .map(jsoup_text)
        .map_or_else(String::new, |text| text.trim().to_owned());
    if name.is_empty() {
        return None;
    }
    let number = CHAPTER_NUMBER_RE
        .as_ref()
        .and_then(|re| re.captures(&name))
        .and_then(|caps| caps.get(1))
        .and_then(|digits| digits.as_str().parse::<f32>().ok())
        .unwrap_or(0.0);
    Some(SChapter {
        url: abs_url(base, link, "href"),
        name,
        chapter_number: number,
        scanlator: None,
        date_upload: 0,
        memo: serde_json::Map::new(),
        ..Default::default()
    })
}

fn page_image(doc: &Html, base: &Url) -> Result<String, SourceError> {
    let sel = selector("img.manga-page")?;
    doc.select(&sel)
        .next()
        .map(|element| abs_url(base, element, "src"))
        .filter(|url| !url.trim().is_empty())
        .ok_or_else(|| SourceError::Other("Page image not found".to_owned()))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    append_text(element, &mut raw);
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn append_text(node: ElementRef<'_>, out: &mut String) {
    for child in node.children() {
        match child.value() {
            scraper::Node::Text(text) => out.push_str(&text.text),
            scraper::Node::Element(element) => {
                let breaks = element.name() == "br" || is_block(element.name());
                if breaks && !out.chars().last().is_some_and(char::is_whitespace) {
                    out.push(' ');
                }
                if let Some(child_element) = ElementRef::wrap(child) {
                    append_text(child_element, out);
                }
            }
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::ProcessingInstruction(_) => {}
        }
    }
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "details"
            | "div"
            | "dl"
            | "dt"
            | "dd"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hgroup"
            | "hr"
            | "li"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "tbody"
            | "td"
            | "tfoot"
            | "th"
            | "thead"
            | "tr"
            | "ul"
    )
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    let value = element.attr(attr).unwrap_or_default().trim();
    if value.is_empty() {
        return String::new();
    }
    if Url::parse(value).is_ok() {
        return value.to_owned();
    }
    base.join(value).map_or_default(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_numbers_come_from_the_title_in_any_language() {
        let number = |name: &str| {
            CHAPTER_NUMBER_RE
                .as_ref()
                .and_then(|re| re.captures(name))
                .and_then(|caps| caps.get(1))
                .and_then(|digits| digits.as_str().parse::<f32>().ok())
                .unwrap_or(0.0)
        };
        assert_eq!(number("Chapter 23: Demons & Magic"), 23.0);
        assert_eq!(number("Chapitre 4: Super Songoten"), 4.0);
        assert_eq!(number("Capítulo 17: Something"), 17.0);
        assert_eq!(number("CAPITULO 9"), 9.0);
        assert_eq!(number("Prologue"), 0.0);
    }

    #[test]
    fn description_joins_short_paragraphs_out_and_falls_back_when_empty() {
        let long = "a".repeat(61);
        let sagas = vec![long.clone(), "too short".to_owned()];
        assert_eq!(
            build_description("  welcome  ", &sagas, None),
            Some(format!("welcome\n\n{long}"))
        );
        assert_eq!(
            build_description("", &["short".to_owned()], Some("meta".to_owned())),
            Some("meta".to_owned())
        );
        assert_eq!(
            build_description("welcome", &[], None),
            Some("welcome".to_owned())
        );
    }

    #[test]
    fn cards_without_a_chapter_page_link_are_skipped() {
        let html = Html::parse_document(
            r#"
            <div class="card"><a href="1/01.php">x</a><h5 class="card-title">Chapter 1:<br/>Dark Defeat</h5></div>
            <div class="card"><a href="2/02.php">y</a><h5 class="card-title">Chapter 2: skipped</h5></div>
            <div class="card"><a href="3/01.php">z</a><h5 class="card-title"> </h5></div>
            "#,
        );
        let base = Url::parse("https://dbnewhope.com/english/chapters.php").expect("base");
        let chapters = parse_chapter_list(&html, &base);
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().name, "Chapter 1: Dark Defeat");
        assert_eq!(chapters.first().unwrap().chapter_number, 1.0);
        assert_eq!(
            chapters.first().unwrap().url,
            "https://dbnewhope.com/english/1/01.php"
        );
    }

    #[test]
    fn chapter_list_is_sorted_by_number_descending() {
        let html = Html::parse_document(
            r#"
            <div class="card"><a href="1/01.php">x</a><h5 class="card-title">Chapter 1</h5></div>
            <div class="card"><a href="3/01.php">x</a><h5 class="card-title">Chapter 3</h5></div>
            <div class="card"><a href="2/01.php">x</a><h5 class="card-title">Chapter 2</h5></div>
            "#,
        );
        let base = Url::parse("https://dbnewhope.com/english/chapters.php").expect("base");
        let chapters = parse_chapter_list(&html, &base);
        let numbers: Vec<_> = chapters.iter().map(|c| c.chapter_number).collect();
        assert_eq!(numbers, [3.0, 2.0, 1.0]);
    }

    #[test]
    fn page_image_requires_a_non_blank_source() {
        let base = Url::parse("https://dbnewhope.com/english/23/01.php").expect("base");
        let with = Html::parse_document(r#"<img class="manga-page" src="/english/23/a.png?v=1">"#);
        assert_eq!(
            page_image(&with, &base).expect("image"),
            "https://dbnewhope.com/english/23/a.png?v=1"
        );
        let without = Html::parse_document(r#"<img class="manga-page" src=" ">"#);
        assert!(page_image(&without, &base).is_err());
    }

    #[test]
    fn page_base_drops_the_page_query() {
        let chapter = SChapter {
            url: "https://dbnewhope.com/english/23/01.php?page=4".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            chapter.url.split("?page=").next().unwrap_or(&chapter.url),
            "https://dbnewhope.com/english/23/01.php"
        );
    }
}
