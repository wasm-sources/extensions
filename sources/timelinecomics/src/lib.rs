#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    ContentRating, Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue,
    Preference, SChapter, SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://timelinecomics.blogspot.com";
const BASE_HOST: &str = "timelinecomics.blogspot.com";
const SOURCE_ID: i64 = 7_115_586_439_863_780_878;
const PAGE_SIZE: i32 = 20;
const DRIVE_HOST: &str = "drive.google.com";
const NO_PDF_RENDERER: &str = "This chapter's pages are a PDF that only the Android PDF renderer can draw, which this host does not have";

#[derive(Deserialize)]
struct FeedResponse {
    feed: Feed,
}

#[derive(Deserialize)]
struct Feed {
    #[serde(default)]
    entry: Vec<Post>,
}

#[derive(Deserialize)]
struct Post {
    title: Text,
    link: Vec<Link>,
    #[serde(rename = "media$thumbnail", default)]
    thumbnail: Option<Thumbnail>,
}

#[derive(Deserialize)]
struct Text {
    #[serde(rename = "$t")]
    text: String,
}

#[derive(Deserialize)]
struct Link {
    rel: String,
    href: String,
}

#[derive(Deserialize)]
struct Thumbnail {
    url: String,
}

impl Post {
    fn to_smanga(&self) -> SManga {
        let url = self
            .link
            .iter()
            .find(|link| link.rel == "alternate")
            .and_then(|link| Url::parse(&link.href).ok())
            .map_or_else(String::new, |url| url.path().to_owned());
        SManga {
            url,
            title: Some(self.title.text.trim().to_owned()),
            thumbnail_url: self
                .thumbnail
                .as_ref()
                .map(|thumbnail| cover_url(&thumbnail.url)),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

pub struct TimelineComics {
    info: SourceInfo,
    net: Net,
}

impl TimelineComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Timeline Comics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Timeline Comics ({})", lang.to_uppercase()),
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

    fn feed_url(page: i32, search: &str) -> Result<String, SourceError> {
        let mut url =
            Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        url.set_path("/feeds/posts/summary");
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("alt", "json");
            if !search.is_empty() {
                pairs.append_pair("q", search);
            }
            pairs.append_pair("start-index", &((page - 1) * PAGE_SIZE + 1).to_string());
            pairs.append_pair("max-results", &PAGE_SIZE.to_string());
        }
        Ok(url.into())
    }

    async fn search_page(
        &self,
        page: i32,
        query: &str,
        label: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let label = label.unwrap_or_default().trim();
        let trimmed = query.trim();
        let search = if label.is_empty() {
            trimmed.to_owned()
        } else {
            format!("{trimmed} label:\"{label}\"").trim().to_owned()
        };
        let response = self
            .net
            .send(Request::get(Self::feed_url(page, &search)?))
            .await?
            .success()?;
        let feed: FeedResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let posts = feed.feed.entry;
        let has_next_page = posts.len() == usize::try_from(PAGE_SIZE).unwrap_or(20);
        Ok(MangasPage {
            mangas: posts.iter().map(Post::to_smanga).collect(),
            has_next_page,
        })
    }

    fn label_of(filters: &[FilterChange]) -> Option<String> {
        filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.text_state.clone())
    }

    fn is_site(url: &Url) -> bool {
        url.host_str() == Some(BASE_HOST)
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let segments: Vec<&str> = url
            .path_segments()
            .map_or_default(|segments| segments.filter(|segment| !segment.is_empty()).collect());
        if !Self::is_site(url)
            || segments.len() != 3
            || !url.path().to_lowercase().ends_with(".html")
        {
            return Ok(None);
        }
        let (doc, _) = self.get_doc(&format!("{BASE_URL}{}", url.path())).await?;
        let mut manga = parse_details(&doc)?;
        url.path().clone_into(&mut manga.url);
        Ok(Some(manga))
    }

    async fn mangas_by_url(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        if !Self::is_site(url) || !url.path().starts_with("/search/label/") {
            return Ok(match self.manga_by_url(url).await? {
                Some(manga) => MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                },
                None => MangasPage::default(),
            });
        }
        let segments: Vec<&str> = url
            .path_segments()
            .map_or_default(|segments| segments.filter(|segment| !segment.is_empty()).collect());
        let label = segments.get(2).copied().unwrap_or_default();
        self.search_page(page, "", Some(label)).await
    }

    async fn fetch_update(&self, manga: &SManga) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        let mut details = parse_details(&doc)?;
        details.url.clone_from(&manga.url);
        Ok(MangaUpdate {
            manga: details,
            chapters: parse_chapters(&doc, &base)?,
            related: None,
        })
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn block(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "dd"
            | "div"
            | "dl"
            | "dt"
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
            | "hr"
            | "li"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "td"
            | "th"
            | "tr"
            | "ul"
    )
}

fn append_text(element: ElementRef<'_>, output: &mut String) {
    for node in element.children() {
        match node.value() {
            Node::Text(text) => output.push_str(&text.text),
            Node::Element(inner) if inner.name() == "br" => output.push(' '),
            Node::Element(inner) if !matches!(inner.name(), "script" | "style") => {
                let separated = block(inner.name());
                if separated {
                    output.push(' ');
                }
                if let Some(child) = ElementRef::wrap(node) {
                    append_text(child, output);
                }
                if separated {
                    output.push(' ');
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    append_text(element, &mut raw);
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(sel) = Selector::parse("base[href]")
        && let Some(base_el) = doc.select(&sel).next()
        && let Some(href) = base_el.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn cover_url(url: &str) -> String {
    let Some((head, file)) = url.rsplit_once('/') else {
        return url.to_owned();
    };
    let Some((prefix, span)) = head.rsplit_once('/') else {
        return url.to_owned();
    };
    if is_size_span(span) {
        format!("{prefix}/w600/{file}")
    } else {
        url.to_owned()
    }
}

fn is_size_span(span: &str) -> bool {
    let mut characters = span.chars();
    matches!(characters.next(), Some('s' | 'w'))
        && characters
            .next()
            .is_some_and(|digit| digit.is_ascii_digit())
}

fn parse_details(doc: &Html) -> Result<SManga, SourceError> {
    let title_sel = selector(".post-title")?;
    let image_sel = selector("meta[property='og:image']")?;
    let label_sel = selector(".post-labels a")?;
    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing .post-title".to_owned()))?;
    let thumbnail_url = doc
        .select(&image_sel)
        .next()
        .map(|meta| cover_url(meta.attr("content").unwrap_or_default()))
        .filter(|url| !url.is_empty());
    let labels: Vec<String> = doc.select(&label_sel).map(jsoup_text).collect();
    let genre = Some(labels.join(", ")).filter(|genre| !genre.is_empty());
    let content_rating = labels
        .iter()
        .any(|label| label == "18+")
        .then_some(ContentRating::Adults);
    let status = if labels.iter().any(|label| label == "Completos") {
        2
    } else {
        0
    };
    Ok(SManga {
        title: Some(title),
        thumbnail_url,
        content_rating,
        genre,
        genres: labels,
        status,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = selector(".post-body a[href]")?;
    let mut files: Vec<String> = Vec::new();
    let mut names: Vec<Option<String>> = Vec::new();
    for link in doc.select(&link_sel) {
        let Some(file) = drive_file(link, base) else {
            continue;
        };
        if let Some(index) = files.iter().position(|known| *known == file) {
            if names
                .get(index)
                .ok_or_else(|| SourceError::Other("invalid names index".to_owned()))?
                .is_none()
            {
                *names.get_mut(index).ok_or(SourceError::NotFound)? = chapter_name(link, base);
            }
        } else {
            files.push(file);
            names.push(chapter_name(link, base));
        }
    }
    let mut chapters: Vec<SChapter> = files
        .into_iter()
        .zip(names)
        .filter_map(|(file, name)| {
            name.map(|name| SChapter {
                url: file,
                name,
                chapter_number: -1.0,
                date_upload: 0,
                scanlator: None,
                memo: Map::new(),
                ..Default::default()
            })
        })
        .collect();
    chapters.reverse();
    Ok(chapters)
}

fn drive_file(link: ElementRef<'_>, base: &Url) -> Option<String> {
    let url = Url::parse(&abs_url(base, link, "href")).ok()?;
    if url.host_str() != Some(DRIVE_HOST) {
        return None;
    }
    let owner = |name: &str| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.to_string())
    };
    let path_segments: Vec<String> = url
        .path_segments()
        .map_or_default(|segments| segments.map(str::to_owned).collect());
    let id = owner("id").or_else(|| {
        path_segments
            .get(2)
            .filter(|_| path_segments.get(1).is_some_and(|segment| segment == "d"))
            .cloned()
    })?;
    let key = owner("resourcekey").map_or_default(|key| format!("&resourcekey={key}"));
    Some(format!("/open?id={id}{key}"))
}

fn chapter_name(link: ElementRef<'_>, base: &Url) -> Option<String> {
    let cell = link
        .ancestors()
        .filter_map(ElementRef::wrap)
        .find(|element| element.value().name() == "td")
        .filter(|cell| {
            let selector = Selector::parse("a[href]").ok();
            let mut files: Vec<String> = Vec::new();
            if let Some(selector) = selector {
                for anchor in cell.select(&selector) {
                    if let Some(file) = drive_file(anchor, base)
                        && !files.contains(&file)
                    {
                        files.push(file);
                    }
                }
            }
            files.len() == 1
        });
    let text = jsoup_text(cell.unwrap_or(link));
    Some(text).filter(|text| !text.is_empty())
}

#[async_trait]
impl Source for TimelineComics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Nome de um marcador do blog, como Batman ou 18+".to_owned(),
            },
            Filter::Text {
                name: "Marcador".to_owned(),
                default: String::new(),
            },
        ])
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
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/")).await?;
        let item_sel = selector(".PopularPosts li")?;
        let link_sel = selector(".item-title a")?;
        let image_sel = selector(".item-thumbnail img")?;
        let mut mangas = Vec::new();
        for post in doc.select(&item_sel) {
            let link = post
                .select(&link_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing .item-title a".to_owned()))?;
            let thumbnail_url = post
                .select(&image_sel)
                .next()
                .map(|image| cover_url(&abs_url(&base, image, "src")))
                .filter(|url| !url.is_empty());
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, link, "href")),
                title: Some(jsoup_text(link)),
                thumbnail_url,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_page(page, "", None).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            return self.mangas_by_url(&url, page).await;
        }
        let label = Self::label_of(filters);
        self.search_page(page, query, label.as_deref()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_update(&manga).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("https://{DRIVE_HOST}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, _chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        Err(SourceError::Other(NO_PDF_RENDERER.to_owned()))
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            out
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_get_the_large_size() {
        assert_eq!(
            cover_url("https://blogger.googleusercontent.com/img/a/b/s72-c/cover.jpg"),
            "https://blogger.googleusercontent.com/img/a/b/w600/cover.jpg"
        );
        assert_eq!(
            cover_url("https://blogger.googleusercontent.com/img/a/b/w600/cover.jpg"),
            "https://blogger.googleusercontent.com/img/a/b/w600/cover.jpg"
        );
        assert_eq!(
            cover_url("https://blogger.googleusercontent.com/img/a/b/w600-h400-p-k-no-nu/c.jpg"),
            "https://blogger.googleusercontent.com/img/a/b/w600/c.jpg"
        );
        assert_eq!(cover_url("no-path"), "no-path");
    }

    #[test]
    fn feed_urls_keep_the_blogger_parameters() {
        assert_eq!(
            TimelineComics::feed_url(2, "").unwrap_or_default(),
            "https://timelinecomics.blogspot.com/feeds/posts/summary?alt=json&start-index=21&max-results=20"
        );
        assert_eq!(
            TimelineComics::feed_url(1, "love label:\"18+\"").unwrap_or_default(),
            "https://timelinecomics.blogspot.com/feeds/posts/summary?alt=json&q=love+label%3A%2218%2B%22&start-index=1&max-results=20"
        );
    }

    #[test]
    fn drive_links_become_open_urls() {
        let base = Url::parse(BASE_URL).expect("base url");
        let build = |href: &str| {
            let html = format!("<a href=\"{href}\">x</a>");
            let fragment = Html::parse_fragment(&html);
            let selector = Selector::parse("a").expect("selector");
            fragment
                .select(&selector)
                .next()
                .and_then(|link| drive_file(link, &base))
        };
        assert_eq!(
            build("https://drive.google.com/open?id=abc").as_deref(),
            Some("/open?id=abc")
        );
        assert_eq!(
            build("https://drive.google.com/file/d/xyz/view?resourcekey=rk").as_deref(),
            Some("/open?id=xyz&resourcekey=rk")
        );
        assert_eq!(build("https://example.com/open?id=abc"), None);
    }

    #[test]
    fn feed_posts_keep_the_encoded_path() {
        let feed = r#"{"feed":{"entry":[{"title":{"$t":" Spaced "},
            "link":[{"rel":"alternate","href":"https://timelinecomics.blogspot.com/2015/08/homem-aranha.html"}],
            "media$thumbnail":{"url":"https://blogger.googleusercontent.com/img/a/b/s72-c/c.jpg"}}]}}"#;
        let parsed: FeedResponse = serde_json::from_str(feed).unwrap_or(FeedResponse {
            feed: Feed { entry: Vec::new() },
        });
        let manga = parsed.feed.entry.first().unwrap().to_smanga();
        assert_eq!(manga.url, "/2015/08/homem-aranha.html");
        assert_eq!(manga.title.as_deref(), Some("Spaced"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://blogger.googleusercontent.com/img/a/b/w600/c.jpg")
        );
    }
}
