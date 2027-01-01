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
use serde_json::Map;
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://sai-zen-sen.jp/comics/twi4";
const HOST_ROOT: &str = "https://sai-zen-sen.jp";
const SOURCE_ID: i64 = 493_846_804_748_918_744;
const LISTING_SELECTOR: &str =
    "#lineup_recent > div > section, #lineup > div > section:not(.zadankai):not([id])";

static TITLE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"『(.+)』.+ \| ツイ４ \| 最前線").ok());
static CHAPTER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r".+『(.+)』 #([0-9]+)").ok());

pub struct Twi4 {
    info: SourceInfo,
    net: Net,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    for character in raw.chars() {
        if matches!(character, ' ' | '\t' | '\n' | '\r' | '\x0C' | '\u{00A0}') {
            pending_space = true;
        } else if !matches!(character, '\u{200B}' | '\u{2060}' | '\u{FEFF}') {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.push(character);
        }
    }
    out
}

fn abs_url(base: &str, element: ElementRef<'_>, attribute: &str) -> String {
    element
        .attr(attribute)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map_or_else(String::new, |value| resolve_url(base, value))
}

fn without_domain(base: &str, element: ElementRef<'_>, attribute: &str) -> String {
    element
        .attr(attribute)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map_or_else(String::new, |value| {
            let resolved = resolve_url(base, value);
            let (origin, path) = split_origin(&resolved);
            if origin.is_empty() {
                resolved
            } else {
                path.to_owned()
            }
        })
}

fn split_origin(url: &str) -> (&str, &str) {
    url.find("://").map_or(("", url), |scheme| {
        let host_start = scheme + 3;
        let end = url[host_start..]
            .find('/')
            .map_or(url.len(), |slash| host_start + slash);
        (&url[..end], &url[end..])
    })
}

fn normalise_path(path: &str) -> String {
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    let mut out = format!("/{}", segments.join("/"));
    if path.ends_with('/') && !out.ends_with('/') {
        out.push('/');
    }
    out
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex_value),
                bytes.get(index + 2).copied().and_then(hex_value),
            )
        {
            out.push(high * 16 + low);
            index += 3;
        } else {
            out.push(byte);
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn resolve_url(base: &str, relative: &str) -> String {
    if relative.contains("://") {
        return percent_decode(relative);
    }
    let (origin, base_path) = split_origin(base);
    if let Some(rest) = relative.strip_prefix("//") {
        let scheme = origin.split("://").next().unwrap_or("https");
        return percent_decode(&format!("{scheme}://{rest}"));
    }
    let base_path = base_path.split('?').next().unwrap_or_default();
    if relative.starts_with('/') {
        return percent_decode(&format!("{origin}{}", normalise_path(relative)));
    }
    if relative.starts_with('#') || relative.starts_with('?') {
        return percent_decode(&format!("{origin}{base_path}{relative}"));
    }
    let directory = base_path
        .rfind('/')
        .map_or("/", |slash| &base_path[..=slash]);
    percent_decode(&format!(
        "{origin}{}",
        normalise_path(&format!("{directory}{relative}"))
    ))
}

fn is_completed(section: ElementRef<'_>) -> Result<bool, SourceError> {
    Ok(section
        .select(&selector("ul > li:last-child > em.is-completed")?)
        .next()
        .is_some())
}

fn parse_status(doc: &Html, manga_url: &str) -> Result<i32, SourceError> {
    let listing_sel = selector(LISTING_SELECTOR)?;
    let sections = doc.select(&listing_sel);
    let anchor_sel = selector("div.hgroup > h3 > a")?;
    let entry = sections.into_iter().find(|section| {
        section
            .select(&anchor_sel)
            .next()
            .is_some_and(|anchor| anchor.attr("href") == Some(manga_url))
    });
    match entry {
        Some(section) if !is_completed(section)? => Ok(1),
        Some(_) => Ok(2),
        None => Ok(1),
    }
}

fn parse_listing(doc: &Html, base: &str) -> Result<Vec<SManga>, SourceError> {
    let anchor_sel = selector("div.hgroup > h3 > a")?;
    let thumbnail_sel = selector("div.figgroup > figure > a > img")?;
    let author_sel = selector("div.hgroup > p")?;
    let mut mangas = Vec::new();
    for section in doc.select(&selector(LISTING_SELECTOR)?) {
        let Some(anchor) = section.select(&anchor_sel).next() else {
            continue;
        };
        let completed = is_completed(section)?;
        mangas.push(SManga {
            url: without_domain(base, anchor, "href"),
            title: Some(text(anchor)),
            thumbnail_url: section
                .select(&thumbnail_sel)
                .next()
                .map(|img| abs_url(base, img, "src")),
            author: section.select(&author_sel).next().map(text),
            status: if completed { 2 } else { 1 },
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn parse_details(doc: &Html, base: &str) -> Result<SManga, SourceError> {
    let document_title = doc.select(&selector("title")?).next().map_or_default(text);
    let title = TITLE_RE
        .as_ref()
        .and_then(|re| re.captures(&document_title))
        .and_then(|captures| captures.get(1))
        .map_or_else(|| document_title.clone(), |title| title.as_str().to_owned());
    let mut manga = SManga {
        title: Some(title),
        thumbnail_url: doc
            .select(&selector("#introduction > header > div > h2 > img")?)
            .next()
            .map(|img| abs_url(base, img, "src")),
        description: doc
            .select(&selector("#introduction > div > div > p")?)
            .next()
            .map(text),
        initialized: true,
        ..SManga::default()
    };
    for staff in doc.select(&selector(
        "#introduction > div > section > header > div > h3",
    )?) {
        let Some(role) = staff
            .select(&selector("small")?)
            .next()
            .map(|small| text(small).replace('：', ""))
        else {
            continue;
        };
        let Some(name) = staff.select(&selector("span")?).next().map(text) else {
            continue;
        };
        match role.trim() {
            "作者" => {
                manga.author = Some(name.clone());
                manga.artist = Some(name);
            }
            "原作" => manga.author = Some(name),
            "漫画" => manga.artist = Some(name),
            _ => {}
        }
    }
    Ok(manga)
}

fn parse_chapters(doc: &Html, base: &str) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = selector("#backnumbers > div > ul > li")?;
    let anchor_sel = selector("a")?;
    let mut chapters = Vec::new();
    for item in doc.select(&item_sel) {
        let Some(anchor) = item.select(&anchor_sel).next() else {
            continue;
        };
        let anchor_text = text(anchor);
        let matched = CHAPTER_RE
            .as_ref()
            .and_then(|re| re.captures(&anchor_text))
            .map(|captures| {
                (
                    captures.get(1).map(|group| group.as_str().to_owned()),
                    captures.get(2).map(|group| group.as_str().to_owned()),
                )
            });
        let number = matched
            .as_ref()
            .and_then(|(_, number)| number.as_deref())
            .and_then(|number| number.parse::<f32>().ok());
        let name = match (&matched, number) {
            (Some((title, _)), Some(number)) => {
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_possible_truncation,
                    reason = "Kotlin formats chapter_number.toInt() in the name"
                )]
                let integral = number as i32;
                title.clone().map_or_else(
                    || anchor_text.clone(),
                    |title| format!("{integral} - {title}"),
                )
            }
            _ => anchor_text,
        };
        chapters.push(SChapter {
            url: without_domain(base, anchor, "href"),
            name,
            chapter_number: number.unwrap_or(-1.0),
            scanlator: None,
            date_upload: 0,
            memo: Map::new(),
            ..Default::default()
        });
    }
    chapters.sort_by(|left, right| {
        right
            .chapter_number
            .partial_cmp(&left.chapter_number)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(chapters)
}

impl Twi4 {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Twi4".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Twi4 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{HOST_ROOT}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{HOST_ROOT}{}", chapter.url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, String), SourceError> {
        let response = self.net.send(Request::get(url.clone())).await?.success()?;
        Ok((Html::parse_document(&response.text()), url))
    }

    async fn listing(&self) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(BASE_URL.to_owned()).await?;
        Ok(MangasPage {
            mangas: parse_listing(&doc, &base)?,
            has_next_page: false,
        })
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

#[async_trait]
impl Source for Twi4 {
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
        self.listing().await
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
        let listing = self.listing().await?;
        let needle = query.to_lowercase();
        let mangas = listing
            .mangas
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
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let status = if fetch_details {
            let (doc, _) = self.get_doc(BASE_URL.to_owned()).await?;
            parse_status(&doc, &manga.url)?
        } else {
            manga.status
        };
        let (doc, base) = self.get_doc(Self::manga_url(&manga)).await?;
        let mut details = parse_details(&doc, &base)?;
        details.status = status;
        let chapters = parse_chapters(&doc, &base)?;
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
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(Self::chapter_url(chapter)).await?;
        let Some(article) = doc.select(&selector("article.comic")?).next() else {
            return Ok(Vec::new());
        };
        let Some(img) = article.select(&selector("div > div > p > img")?).next() else {
            return Ok(Vec::new());
        };
        Ok(vec![Page {
            index: 0,
            url: String::new(),
            image_url: Some(abs_url(&base, img, "src")),
            music_key: None,
        }])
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
        let url = self.image_url(page).await?;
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
    fn titles_are_read_from_the_page_title() {
        let title = |value: &str| {
            TITLE_RE
                .as_ref()
                .and_then(|re| re.captures(value))
                .and_then(|captures| captures.get(1))
                .map(|title| title.as_str().to_owned())
        };
        assert_eq!(
            title("『徒然チルドレン』新着 | ツイ４ | 最前線"),
            Some("徒然チルドレン".to_owned())
        );
        assert_eq!(title("ツイ４ | 最前線"), None);
    }

    #[test]
    fn chapter_links_carry_their_number() {
        let parsed = |value: &str| {
            CHAPTER_RE
                .as_ref()
                .and_then(|re| re.captures(value))
                .map(|captures| {
                    (
                        captures.get(1).map(|group| group.as_str().to_owned()),
                        captures.get(2).map(|group| group.as_str().to_owned()),
                    )
                })
        };
        assert_eq!(
            parsed("ツイ４ 『モテちまってもいいのかい？（７）』 #1216"),
            Some((
                Some("モテちまってもいいのかい？（７）".to_owned()),
                Some("1216".to_owned())
            ))
        );
        assert_eq!(parsed("おまけ"), None);
    }

    #[test]
    fn urls_drop_the_domain_and_keep_the_query() {
        let doc = Html::parse_document("<a href='https://sai-zen-sen.jp/comics/twi4/x/?a=1'>x</a>");
        let anchor = doc.select(&selector("a").unwrap()).next().unwrap();
        assert_eq!(
            without_domain(BASE_URL, anchor, "href"),
            "/comics/twi4/x/?a=1"
        );
        assert_eq!(abs_url(BASE_URL, anchor, "src"), "");
    }
}
