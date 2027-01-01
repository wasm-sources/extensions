#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://nuxscans-comics.blogspot.com";
const SOURCE_ID: i64 = 5_854_986_367_394_591_788;

static JS_REDIRECT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"window\.location\.replace\(['"]([^'"]+)['"]\)"#).ok());

pub struct NuxScans {
    info: SourceInfo,
    net: Net,
}

impl NuxScans {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Nux Scans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Nux Scans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn send(&self, url: &str) -> Result<Response, SourceError> {
        self.net.send(Request::get(fix_mobile_url(url))).await
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let mut response = self.send(url).await?.success()?;
        if is_html(&response)
            && let Some(target) = js_redirect(&response)
        {
            response = self.send(&absolute_target(&target)).await?.success()?;
        }
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    async fn parse_manga_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let card_sel = selector(".index-post")?;
        let link_sel = selector(".post-title a")?;
        let thumb_sel = selector(".post-thumb")?;
        let mut mangas = Vec::new();
        for element in doc.select(&card_sel) {
            let link = element
                .select(&link_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing post title link".to_owned()))?;
            let thumbnail_url = element.select(&thumb_sel).next().map(|img| {
                let data_src = abs_url(&base, img, "data-src");
                if data_src.is_empty() {
                    abs_url(&base, img, "src")
                } else {
                    data_src
                }
            });
            mangas.push(SManga {
                url: strip_domain(link.attr("href").unwrap_or_default()),
                title: Some(jsoup_text(link)),
                thumbnail_url,
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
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

fn fix_mobile_url(url: &str) -> String {
    let Ok(mut parsed) = Url::parse(url) else {
        return url.to_owned();
    };
    let mobile = parsed
        .query_pairs()
        .find(|(key, value)| key == "m" && value == "1")
        .is_some();
    if !mobile {
        return url.to_owned();
    }
    parsed.set_query(Some(
        &parsed
            .query_pairs()
            .map(|(key, value)| {
                if key == "m" {
                    format!("{key}=0")
                } else {
                    format!("{key}={value}")
                }
            })
            .collect::<Vec<_>>()
            .join("&"),
    ));
    parsed.to_string()
}

fn is_html(response: &Response) -> bool {
    response.headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("content-type") && value.contains("text/html")
    })
}

fn js_redirect(response: &Response) -> Option<String> {
    let head = response.body.get(..response.body.len().min(1024 * 1024))?;
    let text = String::from_utf8_lossy(head);
    JS_REDIRECT_RE
        .as_ref()
        .and_then(|re| re.captures(&text))
        .and_then(|matches| matches.get(1))
        .map(|target| target.as_str().to_owned())
}

fn absolute_target(target: &str) -> String {
    if target.starts_with("http") {
        target.to_owned()
    } else if target.starts_with('/') {
        format!("{BASE_URL}{target}")
    } else {
        format!("{BASE_URL}/{target}")
    }
}

fn parse_details(doc: &Html, base: &Url, manga: &mut SManga) -> Result<(), SourceError> {
    let title_sel = selector("h1.post-title")?;
    if let Some(title) = doc.select(&title_sel).next().map(jsoup_text) {
        manga.title = Some(title);
    }

    let description_sel = selector(".post-details h3")?;
    let synopsis = doc
        .select(&description_sel)
        .find(|h3| jsoup_text(*h3).to_lowercase().contains("synopsis"));
    manga.description = synopsis.and_then(|h3| {
        let next = h3.next_siblings().find_map(ElementRef::wrap)?;
        (next.value().name() == "p").then(|| jsoup_text(next))
    });

    let thumbnail_sel = selector(".post-thumbnail img")?;
    manga.thumbnail_url = doc
        .select(&thumbnail_sel)
        .next()
        .map(|img| abs_url(base, img, "src"));

    let paragraph_sel = selector(".post-details p")?;
    let author = doc
        .select(&paragraph_sel)
        .find(|p| jsoup_text(*p).to_lowercase().contains("author:"))
        .map(jsoup_text);
    manga.author = author.map(|text| substring_after(&text, "Author:"));

    let status = doc
        .select(&paragraph_sel)
        .find(|p| jsoup_text(*p).to_lowercase().contains("status:"))
        .map(jsoup_text);
    manga.status = status.map_or(0, |text| {
        if text.to_lowercase().contains("ongoing") {
            1
        } else if text.to_lowercase().contains("completed") {
            2
        } else if text.to_lowercase().contains("dropped") {
            5
        } else {
            0
        }
    });

    let genre_sel = selector(".post-tab-genre .post-genre a")?;
    manga.genre = Some(
        doc.select(&genre_sel)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", "),
    );

    Ok(())
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = selector(".row-chapters .list-item a")?;
    let mut chapters: Vec<SChapter> = doc
        .select(&link_sel)
        .map(|link| {
            let name = jsoup_text(link);
            SChapter {
                url: abs_url(base, link, "href"),
                name: if name.parse::<f64>().is_ok() {
                    format!("Chapter {name}")
                } else {
                    name
                },
                chapter_number: -1.0,
                scanlator: None,
                date_upload: 0,
                memo: serde_json::Map::new(),
                ..Default::default()
            }
        })
        .collect();
    chapters.reverse();
    Ok(chapters)
}

fn substring_after(text: &str, marker: &str) -> String {
    text.split_once(marker)
        .map_or_else(String::new, |(_, rest)| rest.to_owned())
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = percent_decode(parsed.path());
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(&percent_decode(query));
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(&percent_decode(fragment));
            }
            out
        },
    )
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex_val),
                bytes.get(index + 2).copied().and_then(hex_val),
            )
        {
            out.push((high << 4) | low);
            index += 3;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[async_trait]
impl Source for NuxScans {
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
        self.parse_manga_list(&format!("{BASE_URL}/")).await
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
        self.parse_manga_list(&format!("{BASE_URL}/search?q={query}"))
            .await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        parse_details(&doc, &base, &mut manga)?;
        manga.initialized = true;
        let chapters = parse_chapters(&doc, &base)?;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter.url.clone()))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&chapter.url).await?;
        let img_sel = selector(".post-body img, .holder img")?;
        let pages = doc
            .select(&img_sel)
            .filter(|img| {
                let src = abs_url(&base, *img, "src").to_lowercase();
                !(src.contains("logo")
                    || src.contains("footer")
                    || src.contains("credit")
                    || img.value().classes().any(|class| class == "watermark"))
            })
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, img, "src")),
                music_key: None,
            })
            .collect();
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
    fn mobile_urls_are_rewritten_to_the_desktop_page() {
        assert_eq!(
            fix_mobile_url("https://nuxscans-comics.blogspot.com/?m=1"),
            "https://nuxscans-comics.blogspot.com/?m=0"
        );
        assert_eq!(
            fix_mobile_url("https://nuxscans-comics.blogspot.com/a.html?m=1&x=2"),
            "https://nuxscans-comics.blogspot.com/a.html?m=0&x=2"
        );
        assert_eq!(
            fix_mobile_url("https://nuxscans-comics.blogspot.com/a.html?m=0"),
            "https://nuxscans-comics.blogspot.com/a.html?m=0"
        );
        assert_eq!(
            fix_mobile_url("https://nuxscans-comics.blogspot.com/"),
            "https://nuxscans-comics.blogspot.com/"
        );
    }

    #[test]
    fn relative_redirect_targets_resolve_against_the_base_url() {
        assert_eq!(
            absolute_target("https://nuxscans.blogspot.com/p/x.html"),
            "https://nuxscans.blogspot.com/p/x.html"
        );
        assert_eq!(
            absolute_target("/p/x.html"),
            "https://nuxscans-comics.blogspot.com/p/x.html"
        );
        assert_eq!(
            absolute_target("p/x.html"),
            "https://nuxscans-comics.blogspot.com/p/x.html"
        );
    }

    #[test]
    fn numeric_chapter_labels_get_a_prefix() {
        let html = Html::parse_fragment(
            r#"<div class="row-chapters"><div class="list-item"><a href="https://x/1">115</a></div><div class="list-item"><a href="https://x/2">Prologue</a></div></div>"#,
        );
        let base = Url::parse("https://nuxscans.blogspot.com/").unwrap();
        let chapters = parse_chapters(&html, &base).unwrap();
        assert_eq!(chapters.first().unwrap().name, "Prologue");
        assert_eq!(chapters.get(1).unwrap().name, "Chapter 115");
        assert_eq!(chapters.get(1).unwrap().url, "https://x/1");
    }

    #[test]
    fn substring_after_keeps_the_rest_verbatim() {
        assert_eq!(
            substring_after("Author: Shidai man wang", "Author:"),
            " Shidai man wang"
        );
        assert_eq!(substring_after("Type: Manhua", "Author:"), "");
    }
}
