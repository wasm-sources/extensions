#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://sinergiasincontrol.blogspot.com";
const SOURCE_ID: i64 = 1_386_799_750_012_022_728;
const PAGE_SIZE: u32 = 150;
const COVER_URL: &str = "https://blogger.googleusercontent.com/img/b/R29vZ2xl/AVvXsEhrA0-mnVtOJILu8brf7-yM0Cqc8bVCYBhPsLzNBGtgaNFQETVLlRmd6BJGPpIvZMT1TzGHaO905VEV0b-eUlB5cB_WghgTRVTrkLmLOFWS13wm_Wgl5fbTelV1CkXPW_8SpOneKnAjVMSs/s0/fred.gif";

pub struct SinergiaSinControl {
    info: SourceInfo,
    net: Net,
}

#[derive(Deserialize)]
struct FeedResponseDto {
    feed: FeedDto,
}

#[derive(Deserialize)]
struct FeedDto {
    #[serde(rename = "openSearch$totalResults")]
    total: TextDto,
    entry: Vec<PostDto>,
}

#[derive(Deserialize)]
struct PostDto {
    title: TextDto,
    published: TextDto,
    content: TextDto,
    link: Vec<LinkDto>,
}

#[derive(Deserialize)]
struct TextDto {
    #[serde(rename = "$t")]
    t: String,
}

#[derive(Deserialize)]
struct LinkDto {
    rel: String,
    href: String,
}

impl SinergiaSinControl {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Sinergia sin control".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Sinergia sin control ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    async fn feed(&self, start: u32) -> Result<FeedDto, SourceError> {
        let url = format!(
            "{BASE_URL}/feeds/posts/default?alt=json&start-index={start}&max-results={PAGE_SIZE}"
        );
        let response = self.net.send(Request::get(url)).await?.success()?;
        let parsed: FeedResponseDto = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(parsed.feed)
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

fn comic() -> SManga {
    SManga {
        url: "/".to_owned(),
        title: Some("Sinergia sin control".to_owned()),
        author: Some("Ender Wiggins".to_owned()),
        artist: Some("Ender Wiggins".to_owned()),
        description: Some(
            "Tira cómica sobre informática, frikis y sus frikismos, geeks, política y actualidad."
                .to_owned(),
        ),
        thumbnail_url: Some(COVER_URL.to_owned()),
        ..SManga::default()
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn chapter_from_post(post: &PostDto, number: u16) -> Result<SChapter, SourceError> {
    let href = post
        .link
        .iter()
        .find(|link| link.rel == "alternate")
        .map(|link| link.href.as_str())
        .ok_or_else(|| SourceError::Other("missing alternate link".to_owned()))?;
    let path = Url::parse(href)
        .map(|url| url.path().to_owned())
        .map_err(|error| SourceError::Other(format!("invalid link {href}: {error}")))?;
    let title = post.title.t.trim();
    let name = if title.is_empty() {
        post.published
            .t
            .split('T')
            .next()
            .unwrap_or_default()
            .to_owned()
    } else {
        title.to_owned()
    };
    Ok(SChapter {
        url: path,
        name,
        date_upload: parse_instant(&post.published.t),
        number: Some(number.to_string()),
        chapter_number: f32::from(number),
        ..SChapter::default()
    })
}

fn parse_instant(text: &str) -> i64 {
    DateTime::parse_from_rfc3339(text).map_or(0, |date| date.timestamp_millis())
}

fn replace_size_suffix(url: &str) -> String {
    let last_slash = url.rfind('/').unwrap_or(0);
    let Some(equals) = url.rfind('=').filter(|index| *index > last_slash) else {
        return url.to_owned();
    };
    let tail = &url[equals + 1..];
    let mut chars = tail.chars();
    let Some(prefix) = chars.next() else {
        return url.to_owned();
    };
    if !matches!(prefix, 's' | 'w') || !chars.clone().next().is_some_and(|ch| ch.is_ascii_digit()) {
        return url.to_owned();
    }
    format!("{}=s0", &url[..equals])
}

fn replace_size_segment(url: &str) -> String {
    let bytes = url.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte != b'/' {
            continue;
        }
        let Some(&marker) = bytes.get(index + 1) else {
            continue;
        };
        if !matches!(marker, b's' | b'w') {
            continue;
        }
        let mut pos = index + 2;
        let digits_start = pos;
        while bytes.get(pos).is_some_and(u8::is_ascii_digit) {
            pos += 1;
        }
        if pos == digits_start {
            continue;
        }
        while bytes.get(pos).is_some_and(|byte| *byte != b'/') {
            pos += 1;
        }
        if bytes.get(pos) != Some(&b'/') {
            continue;
        }
        let rest = &url[pos + 1..];
        if rest.is_empty() || rest.contains('/') {
            continue;
        }
        return format!("{}/s0/{}", &url[..index], &url[pos + 1..]);
    }
    url.to_owned()
}

fn original_size(url: &str) -> String {
    let Ok(parsed) = Url::parse(url) else {
        return url.to_owned();
    };
    let host = parsed.host_str().unwrap_or_default();
    if !host.ends_with(".googleusercontent.com") && !host.ends_with(".bp.blogspot.com") {
        return url.to_owned();
    }
    replace_size_suffix(&replace_size_segment(url))
}

#[async_trait]
impl Source for SinergiaSinControl {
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
            mangas: vec![comic()],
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
        let needle = query.trim().to_lowercase();
        let mangas = vec![comic()]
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
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut details = if fetch_details { comic() } else { manga };
        if fetch_details {
            details.initialized = true;
        }
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: details,
                chapters,
                related: None,
            });
        }
        let first = self.feed(1).await?;
        let total = first
            .total
            .t
            .parse::<u32>()
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mut posts = first.entry;
        let mut start = 1 + PAGE_SIZE;
        while start <= total {
            posts.extend(self.feed(start).await?.entry);
            start += PAGE_SIZE;
        }
        let posts: Vec<PostDto> = posts
            .into_iter()
            .filter(|post| post.content.t.contains("<img"))
            .collect();
        let count = posts.len();
        let chapters = posts
            .iter()
            .enumerate()
            .map(|(index, post)| {
                let number = u16::try_from(count - index).unwrap_or(u16::MAX);
                chapter_from_post(post, number)
            })
            .collect::<Result<Vec<_>, _>>()?;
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
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(Self::chapter_url(chapter)).await?;
        let images = selector(".post-body img")?;
        let mut pages = Vec::new();
        for image in doc.select(&images) {
            let licensed = image
                .parent()
                .and_then(ElementRef::wrap)
                .and_then(|parent| parent.attr("rel"))
                == Some("license");
            if licensed {
                continue;
            }
            let Ok(url) = Url::parse(&abs_url(&base, image, "src")) else {
                continue;
            };
            pages.push(Page {
                index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(original_size(url.as_str())),
                music_key: None,
            });
        }
        Ok(pages)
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
    fn size_suffix_becomes_s0() {
        assert_eq!(
            replace_size_suffix("https://x.com/a/fred.gif=w400-h360"),
            "https://x.com/a/fred.gif=s0"
        );
        assert_eq!(
            replace_size_suffix("https://x.com/a/fred.gif"),
            "https://x.com/a/fred.gif"
        );
        assert_eq!(
            replace_size_suffix("https://x.com/a=b/c.gif"),
            "https://x.com/a=b/c.gif"
        );
    }

    #[test]
    fn size_segment_becomes_s0() {
        assert_eq!(
            replace_size_segment("https://x.com/a/s400/fred.gif"),
            "https://x.com/a/s0/fred.gif"
        );
        assert_eq!(
            replace_size_segment("https://x.com/a/w400-h283/fred.gif"),
            "https://x.com/a/s0/fred.gif"
        );
        assert_eq!(
            replace_size_segment("https://x.com/s400/a/fred.gif"),
            "https://x.com/s400/a/fred.gif"
        );
    }

    #[test]
    fn original_size_only_touches_blogger_hosts() {
        assert_eq!(
            original_size("https://cards.sinergiasincontrol.com/s400/a.png"),
            "https://cards.sinergiasincontrol.com/s400/a.png"
        );
        assert_eq!(
            original_size("https://1.bp.blogspot.com/a/s400/b.png"),
            "https://1.bp.blogspot.com/a/s0/b.png"
        );
        assert_eq!(
            original_size("https://1.bp.blogspot.com/a/w400-h283/b.png=w200-h100"),
            "https://1.bp.blogspot.com/a/s0/b.png=s0"
        );
    }

    #[test]
    fn instant_parsing_keeps_milliseconds() {
        assert_eq!(
            parse_instant("2024-12-26T13:07:00.004+01:00"),
            1_735_214_820_004
        );
        assert_eq!(parse_instant("nope"), 0);
    }
}
