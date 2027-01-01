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
use url::form_urlencoded;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://cutiecomics.com";
const SEARCH_URL: &str = "https://cutiecomics.com/index.php?do=search";

pub struct CutieComics {
    info: SourceInfo,
    net: Net,
}

impl CutieComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 7_821_715_230_468_497_947,
                name: "Cutie Comics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Cutie Comics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((document, base))
    }

    async fn search_page(&self, page: i32, query: &str) -> Result<Html, SourceError> {
        let search_start = page.to_string();
        let result_from = ((page - 1) * 20 + 1).to_string();
        let body: String = form_urlencoded::Serializer::new(String::new())
            .extend_pairs([
                ("do", "search"),
                ("subaction", "search"),
                ("full_search", "0"),
                ("search_start", search_start.as_str()),
                ("result_from", result_from.as_str()),
                ("story", query),
            ])
            .finish();
        let request = Request::post(SEARCH_URL.to_owned(), body.into_bytes())
            .header("Content-Type", "application/x-www-form-urlencoded");
        let response = self.net.send(request).await?.success()?;
        Ok(Html::parse_document(&response.text()))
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

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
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

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    let value = element.attr(attr).unwrap_or_default().trim();
    if value.is_empty() {
        return String::new();
    }
    if value.starts_with("http://") || value.starts_with("https://") {
        return value.to_owned();
    }
    base.join(value).map_or_else(|_| String::new(), Into::into)
}

fn strip_base(url: &str) -> String {
    url.strip_prefix(BASE_URL).unwrap_or(url).to_owned()
}

fn parse_manga_list(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let selector = parse_selector("#dle-content > div.w25")?;
    let link_selector = parse_selector("strong.field-content > a")?;
    let image_selector = parse_selector("a > img")?;
    let mut mangas = Vec::new();
    for element in document.select(&selector) {
        let link = element
            .select(&link_selector)
            .next()
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException".to_owned()))?;
        let thumbnail = element
            .select(&image_selector)
            .next()
            .map(|image| abs_url(base, image, "src"));
        mangas.push(SManga {
            title: Some(own_text(link)),
            url: strip_base(link.attr("href").unwrap_or_default()),
            thumbnail_url: thumbnail,
            ..SManga::default()
        });
    }
    let next_selector = parse_selector(".navigation > a > i.fa-angle-right")?;
    Ok(MangasPage {
        mangas,
        has_next_page: document.select(&next_selector).next().is_some(),
    })
}

fn parse_details(document: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title_selector = parse_selector("h1#page-title")?;
    let title = document
        .select(&title_selector)
        .next()
        .map(text)
        .ok_or_else(|| SourceError::Other("java.lang.NullPointerException".to_owned()))?;
    let thumbnail_selector = parse_selector("div.galery > img")?;
    let thumbnail = document
        .select(&thumbnail_selector)
        .next()
        .map(|image| abs_url(base, image, "src"));
    let genre_selector = parse_selector("h3.field-label ~ span")?;
    let genre: Vec<String> = document.select(&genre_selector).map(text).collect();
    Ok(SManga {
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        title: Some(title),
        thumbnail_url: thumbnail,
        genre: Some(genre.join(", ")),
        ..SManga::default()
    })
}

#[async_trait]
impl Source for CutieComics {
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
        let (document, base) = self.get_document(format!("{BASE_URL}/page/{page}")).await?;
        parse_manga_list(&document, &base)
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() || query.chars().count() < 4 {
            return Err(SourceError::Other(
                "Invalid search! It should have at least 4 non-blank characters.".to_owned(),
            ));
        }
        let document = self.search_page(page, query).await?;
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        parse_manga_list(&document, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let chapter_url = manga.url.clone();
        let mut updated = if fetch_details {
            let (document, base) = self
                .get_document(format!("{BASE_URL}{}", manga.url))
                .await?;
            let mut details = parse_details(&document, &base)?;
            manga.url.clone_into(&mut details.url);
            details
        } else {
            manga
        };
        updated.initialized = true;
        let chapter = SChapter {
            url: chapter_url,
            chapter_number: 1.0,
            name: "Chapter".to_owned(),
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
        let (document, base) = self
            .get_document(format!("{BASE_URL}{}", chapter.url))
            .await?;
        let selector = parse_selector("div.galery > img")?;
        Ok(document
            .select(&selector)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "src")),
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

#[cfg(target_arch = "wasm32")]
mod wasm;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_text_reads_only_direct_text_children() {
        let document = Html::parse_document(
            r#"<strong class="field-content"><a href="/x">The <span>nested</span> Title</a></strong>"#,
        );
        let selector = parse_selector("strong.field-content > a").unwrap();
        let link = document.select(&selector).next().unwrap();
        assert_eq!(own_text(link), "The Title");
    }

    #[test]
    fn strip_base_turns_absolute_entry_urls_into_paths() {
        assert_eq!(
            strip_base("https://cutiecomics.com/3097-title.html"),
            "/3097-title.html"
        );
        assert_eq!(strip_base("/3097-title.html"), "/3097-title.html");
    }

    #[test]
    fn details_join_every_label_sibling_span_into_the_genre() {
        let html = r#"
            <h1 id="page-title">MORE THAN A SEX FRIEND</h1>
            <div class="galery"><img src="/uploads/2022-01/thumbs/1.png"></div>
            <h3 class="field-label">Categories: </h3>
            <span><a href="/milf/">MILF</a></span>
            <h3 class="field-label">Tags: </h3>
            <span><a href="/tags/A/">Alpha</a></span> <span><a href="/tags/B/">Beta</a></span>
        "#;
        let document = Html::parse_document(html);
        let base = Url::parse(BASE_URL).unwrap();
        let details = parse_details(&document, &base).unwrap();
        assert_eq!(details.title.as_deref(), Some("MORE THAN A SEX FRIEND"));
        assert_eq!(details.genre.as_deref(), Some("MILF, Alpha, Beta"));
        assert_eq!(details.status, 2);
        assert_eq!(
            details.thumbnail_url.as_deref(),
            Some("https://cutiecomics.com/uploads/2022-01/thumbs/1.png")
        );
    }
}
