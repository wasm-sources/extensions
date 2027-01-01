#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.snafu-comics.com";
const SOURCE_ID: i64 = 5_425_488_988_830_744_299;

const HEADING_TAGS: [&str; 4] = ["h1", "h2", "h3", "h4"];

static SERIES_PATH_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^/[^/]+$").ok());
static CHAPTER_NUMBER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\d+(\.\d+)?").ok());

pub struct SnafuComic {
    info: SourceInfo,
    net: Net,
}

impl SnafuComic {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Snafu Comics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Snafu Comics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn catalog_entries(&self) -> Result<Vec<SManga>, SourceError> {
        let doc = self.get_doc(&format!("{BASE_URL}/all-comics")).await?;
        parse_catalog(&doc)
    }

    async fn parse_chapters(&self, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let doc = self.get_doc(&format!("{BASE_URL}/{slug}/archive")).await?;
        parse_chapters(&doc, slug)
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

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}/{}", manga.url)
}

fn parse_catalog(doc: &Html) -> Result<Vec<SManga>, SourceError> {
    let link_sel = selector("a[href]")?;
    let img_sel = selector("img")?;
    let mut entries: Vec<SManga> = Vec::new();
    for link in doc.select(&link_sel) {
        let Some(path) = to_path(link.attr("href").unwrap_or_default()) else {
            continue;
        };
        if !SERIES_PATH_RE.as_ref().is_some_and(|re| re.is_match(&path)) {
            continue;
        }
        let Some(img) = link.select(&img_sel).next() else {
            continue;
        };
        let text = jsoup_text(link);
        if !text.contains(" by ") {
            continue;
        }
        let slug = path.trim_start_matches('/').to_owned();
        let alt = img.attr("alt").unwrap_or_default();
        let title = if alt.trim().is_empty() {
            substring_before(&text, " by ").trim().to_owned()
        } else {
            alt.to_owned()
        };
        if title.trim().is_empty() {
            return Err(SourceError::Other(format!(
                "Empty title for series entry: {slug}"
            )));
        }
        let author = substring_after(&text, " by ").trim();
        if entries.iter().any(|entry| entry.url == slug) {
            continue;
        }
        entries.push(SManga {
            url: slug,
            title: Some(title),
            author: (!author.is_empty()).then(|| author.to_owned()),
            thumbnail_url: Some(abs_url(img, "src")).filter(|url| !url.is_empty()),
            ..SManga::default()
        });
    }
    Ok(entries)
}

fn parse_chapters(doc: &Html, slug: &str) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = selector("a[href]")?;
    let heading = doc
        .select(&selector("h1, h2, h3, h4")?)
        .find(|element| jsoup_text(*element).eq_ignore_ascii_case("Archive"));
    let links: Vec<ElementRef<'_>> = match heading {
        Some(heading) => {
            let mut links = Vec::new();
            for sibling in heading.next_siblings().filter_map(ElementRef::wrap) {
                if HEADING_TAGS.contains(&sibling.value().name()) {
                    break;
                }
                links.extend(sibling.select(&link_sel));
            }
            links
        }
        None => doc.select(&link_sel).collect(),
    };

    let prefix = format!("/{slug}/");
    let mut chapters: Vec<SChapter> = Vec::new();
    for link in links {
        let Some(path) = to_path(link.attr("href").unwrap_or_default()) else {
            continue;
        };
        let Some(rest) = path.strip_prefix(&prefix) else {
            continue;
        };
        if rest.is_empty() {
            continue;
        }
        let text = jsoup_text(link).trim().to_owned();
        let name = if text.is_empty() {
            let last = path.rsplit('/').next().unwrap_or_default();
            if last.is_empty() {
                path.clone()
            } else {
                last.to_owned()
            }
        } else {
            text
        };
        if chapters.iter().any(|chapter| chapter.url == path) {
            continue;
        }
        chapters.push(SChapter {
            url: path,
            chapter_number: chapter_number(&name),
            name,
            scanlator: None,
            date_upload: 0,
            memo: serde_json::Map::new(),
            ..Default::default()
        });
    }
    if !chapters.is_empty() {
        return Ok(chapters);
    }

    let option_sel = selector("select option[value]")?;
    for option in doc.select(&option_sel) {
        let value = option.attr("value").unwrap_or_default().trim().to_owned();
        if value.is_empty() {
            continue;
        }
        let url = to_path(&value).unwrap_or_else(|| format!("/{slug}/{value}"));
        if chapters.iter().any(|chapter| chapter.url == url) {
            continue;
        }
        let text = jsoup_text(option).trim().to_owned();
        chapters.push(SChapter {
            url,
            name: if text.is_empty() { value } else { text },
            chapter_number: -1.0,
            scanlator: None,
            date_upload: 0,
            memo: serde_json::Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn to_path(href: &str) -> Option<String> {
    let trimmed = href.trim();
    if trimmed.starts_with('/') {
        return Some(trimmed.to_owned());
    }
    if trimmed.starts_with(BASE_URL) {
        let rest = trimmed.trim_start_matches(BASE_URL);
        return Some(if rest.is_empty() {
            "/".to_owned()
        } else {
            rest.to_owned()
        });
    }
    None
}

fn chapter_number(name: &str) -> f32 {
    CHAPTER_NUMBER_RE
        .as_ref()
        .and_then(|re| re.find(name))
        .and_then(|found| found.as_str().parse::<f32>().ok())
        .unwrap_or(-1.0)
}

fn substring_before<'a>(text: &'a str, marker: &str) -> &'a str {
    text.split_once(marker).map_or(text, |(before, _)| before)
}

fn substring_after<'a>(text: &'a str, marker: &str) -> &'a str {
    text.split_once(marker).map_or(text, |(_, after)| after)
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "caption",
    "dd",
    "details",
    "dialog",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "li",
    "main",
    "menu",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
];

fn is_html_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\r' | '\n' | '\u{c}' | '\u{a0}')
}

fn normalize_text(text: &str) -> String {
    text.split(is_html_space)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    append_text(element, &mut raw);
    normalize_text(&raw)
}

fn append_text(element: ElementRef<'_>, text: &mut String) {
    for node in element.children() {
        match node.value() {
            scraper::Node::Text(node) => text.push_str(&node.text),
            scraper::Node::Element(tag) if !matches!(tag.name(), "script" | "style") => {
                let block = BLOCK_TAGS.contains(&tag.name()) || tag.name() == "br";
                if block {
                    text.push(' ');
                }
                if let Some(child) = ElementRef::wrap(node) {
                    append_text(child, text);
                }
                if block {
                    text.push(' ');
                }
            }
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Element(_)
            | scraper::Node::ProcessingInstruction(_) => {}
        }
    }
}

fn abs_url(element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => Url::parse(BASE_URL)
            .ok()
            .and_then(|base| base.join(value).ok())
            .map_or_default(Into::into),
        _ => String::new(),
    }
}

#[async_trait]
impl Source for SnafuComic {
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        if page > 1 {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        Ok(MangasPage {
            mangas: self.catalog_entries().await?,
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
        let entries = self.catalog_entries().await?;
        if query.trim().is_empty() {
            return Ok(MangasPage {
                mangas: entries,
                has_next_page: false,
            });
        }
        let normalized = query.trim().to_lowercase();
        let mangas = entries
            .into_iter()
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .is_some_and(|title| title.to_lowercase().contains(&normalized))
                    || manga
                        .author
                        .as_deref()
                        .is_some_and(|author| author.to_lowercase().contains(&normalized))
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut updated = manga.clone();
        if fetch_details {
            let entry = self
                .catalog_entries()
                .await?
                .into_iter()
                .find(|entry| entry.url == manga.url)
                .ok_or_else(|| {
                    SourceError::Other(format!("Series not found in catalog: {}", manga.url))
                })?;
            updated.title = entry.title;
            updated.author = entry.author;
            updated.thumbnail_url = entry.thumbnail_url;
        }
        let chapters = if fetch_chapters {
            self.parse_chapters(&manga.url).await?
        } else {
            chapters
        };
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let Ok(doc) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await else {
            return Ok(Vec::new());
        };
        let Ok(sel) = Selector::parse(r#"img[src*="/comics/"]"#) else {
            return Ok(Vec::new());
        };
        Ok(doc
            .select(&sel)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(img, "src")),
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
    fn paths_come_from_relative_or_absolute_links() {
        assert_eq!(to_path("/sugarbits").as_deref(), Some("/sugarbits"));
        assert_eq!(
            to_path(" https://www.snafu-comics.com/grimtales ").as_deref(),
            Some("/grimtales")
        );
        assert_eq!(
            to_path("https://www.snafu-comics.com").as_deref(),
            Some("/")
        );
        assert_eq!(to_path("https://example.com/x"), None);
        assert_eq!(to_path("grimtales"), None);
    }

    #[test]
    fn chapter_numbers_come_from_the_first_number_in_the_name() {
        assert_eq!(chapter_number("ppg-chapter-1"), 1.0);
        assert_eq!(chapter_number("PPGD Chapter 12.5"), 12.5);
        assert_eq!(chapter_number("Prologue"), -1.0);
    }

    #[test]
    fn catalog_entries_need_an_image_and_an_author_marker() {
        let html = Html::parse_document(
            r#"<a href="/powerpuffgirls"><div><img src="/images/thumbs/powerpuff.jpg" alt="Powerpuff Girls D"></div><div>Powerpuff Girls D by BeeAre and Bleedman</div></a>
               <a href="/noauthor"><img src="/x.jpg" alt="X">X</a>
               <a href="/two/levels"><img src="/y.jpg" alt="Y">Y by Z</a>"#,
        );
        let entries = parse_catalog(&html).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries.first().unwrap().url, "powerpuffgirls");
        assert_eq!(
            entries.first().unwrap().title.as_deref(),
            Some("Powerpuff Girls D")
        );
        assert_eq!(
            entries.first().unwrap().author.as_deref(),
            Some("BeeAre and Bleedman")
        );
        assert_eq!(
            entries.first().unwrap().thumbnail_url.as_deref(),
            Some("https://www.snafu-comics.com/images/thumbs/powerpuff.jpg")
        );
    }

    #[test]
    fn archive_chapters_prefer_links_over_the_select_options() {
        let html = Html::parse_document(
            r#"<h1>Archive</h1><select><option value="demo/one">First</option></select>
               <div><a href="https://www.snafu-comics.com/demo/one"><img src="/t.jpg"></a>
                    <a href="/demo/one">Demo Chapter 1</a></div>
               <div><a href="/demo/two">Demo Chapter 2</a></div>
               <h2>Other</h2><div><a href="/demo/three">Demo Chapter 3</a></div>"#,
        );
        let chapters = parse_chapters(&html, "demo").unwrap();
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters.first().unwrap().url, "/demo/one");
        assert_eq!(chapters.first().unwrap().name, "one");
        assert_eq!(chapters.first().unwrap().chapter_number, -1.0);
        assert_eq!(chapters.get(1).unwrap().name, "Demo Chapter 2");
        assert_eq!(chapters.get(1).unwrap().chapter_number, 2.0);
    }

    #[test]
    fn select_options_are_the_fallback() {
        let html = Html::parse_document(
            r#"<h1>Archive</h1><select><option value="">Select a comic...</option>
               <option value="demo/one">January 18, 2004 - One</option></select>"#,
        );
        let chapters = parse_chapters(&html, "demo").unwrap();
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().url, "/demo/demo/one");
        assert_eq!(chapters.first().unwrap().name, "January 18, 2004 - One");
    }
}
