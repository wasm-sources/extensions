#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;
mod nextjs;
mod query;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::Description;
use crate::nextjs::extract;
use crate::query::query_encode;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentaipaw.com";
const SOURCE_ID: i64 = 1_884_039_837_211_773_334;
const SORT_LABELS: [&str; 2] = ["Popular", "Recent"];
const SORT_TYPES: [Option<&str>; 2] = [Some("popular"), None];
const STATUS_COMPLETED: i32 = 2;

#[derive(Deserialize)]
struct Viewer {
    slides: Vec<Slide>,
}

#[derive(Deserialize)]
struct Slide {
    src: String,
}

pub struct HentaiPaw {
    info: SourceInfo,
    net: Net,
}

impl HentaiPaw {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "HentaiPaw".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("HentaiPaw ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn fetch_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid response url: {error}")))?;
        Ok((doc, base))
    }

    async fn get_listing(&self, url: &str, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.fetch_doc(&with_page(url, page)).await?;
        let cards = selector("h1 ~ div.grid > a[href^=\"/articles/\"]")?;
        let mut mangas = Vec::new();
        for card in doc.select(&cards) {
            mangas.push(gallery_card(&base, card)?);
        }
        let next = selector("nav[aria-label=pagination] a[aria-label=\"next page\"]")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next).next().is_some(),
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

fn with_page(url: &str, page: i32) -> String {
    if url.contains('?') {
        format!("{url}&page={page}")
    } else {
        format!("{url}?page={page}")
    }
}

fn search_url(keyword: &str, sort: usize) -> String {
    let mut url = format!(
        "{BASE_URL}/articles/search?keyword={}",
        query_encode(keyword)
    );
    if let Some(kind) = SORT_TYPES.get(sort).copied().flatten() {
        url.push_str("&type=");
        url.push_str(kind);
    }
    url
}

fn gallery_card(base: &Url, card: ElementRef<'_>) -> Result<SManga, SourceError> {
    let title = card
        .select(&selector("div[title]")?)
        .next()
        .ok_or_else(|| SourceError::Other("card without a title".to_owned()))?
        .attr("title")
        .unwrap_or_default()
        .to_owned();
    let thumbnail = card
        .select(&selector("img")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    Ok(SManga {
        url: strip_domain(&abs_url(base, card, "href")),
        title: Some(title),
        thumbnail_url: thumbnail,
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

fn strip_domain(url: &str) -> String {
    url.strip_prefix(BASE_URL).unwrap_or(url).to_owned()
}

fn parse_tags(details: ElementRef<'_>) -> Result<Vec<(String, Vec<String>)>, SourceError> {
    let rows = selector("#article-tag-information div")?;
    let heading = selector("h3")?;
    let link = selector("a")?;
    let mut tags = Vec::new();
    for row in details.select(&rows) {
        let has_heading = row
            .children()
            .filter_map(ElementRef::wrap)
            .any(|child| child.value().name() == "h3");
        if !has_heading {
            continue;
        }
        let Some(heading) = row.select(&heading).next() else {
            continue;
        };
        let name = jsoup_text(heading);
        let name = name.strip_suffix(':').unwrap_or(&name).to_owned();
        let values = row.select(&link).map(jsoup_text).collect();
        tags.push((name, values));
    }
    Ok(tags)
}

fn tag<'a>(tags: &'a [(String, Vec<String>)], name: &str) -> &'a [String] {
    tags.iter()
        .find(|(key, _)| key == name)
        .map_or(&[], |(_, values)| values.as_slice())
}

fn joined(tags: &[(String, Vec<String>)], name: &str) -> Option<String> {
    let value = tag(tags, name).join(", ");
    if value.is_empty() { None } else { Some(value) }
}

fn details_description(tags: &[(String, Vec<String>)]) -> Option<String> {
    let mut description = Description::default();
    description.field("Parodies", tag(tags, "Parodies"));
    description.field("Characters", tag(tags, "Characters"));
    description.field("Groups", tag(tags, "Groups"));
    description.field("Language", tag(tags, "Language"));
    description.field("Category", tag(tags, "Category"));
    description.build()
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    match element.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

#[async_trait]
impl Source for HentaiPaw {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Sort".to_owned(),
            values: SORT_LABELS
                .iter()
                .map(|label| (*label).to_owned())
                .collect(),
            default: 0,
        }])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_listing(&search_url("", 0), page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_listing(&format!("{BASE_URL}/"), page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .unwrap_or(0);
        self.get_listing(&search_url(query.trim(), sort), page)
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.fetch_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        let details = doc
            .select(&selector("#article-details")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing article details".to_owned()))?;
        let tags = parse_tags(details)?;
        let title = details
            .select(&selector("h1")?)
            .next()
            .map_or_default(jsoup_text);
        let thumbnail = details
            .select(&selector("img")?)
            .next()
            .map(|image| abs_url(&base, image, "src"));
        let author = joined(&tags, "Artists");
        let id = manga.url.rsplit('/').next().unwrap_or_default().to_owned();
        Ok(MangaUpdate {
            manga: SManga {
                url: manga.url,
                title: Some(title),
                thumbnail_url: thumbnail,
                artist: author.clone(),
                author,
                language: ext_common::metadata::to_manga_language(
                    tag(&tags, "Language")
                        .iter()
                        .filter_map(|v| match v.as_str() {
                            "日本語" => Some("ja"),
                            "English" => Some("en"),
                            "中文" => Some("zh"),
                            "한국어" => Some("ko"),
                            "Español" => Some("es"),
                            "Русский" => Some("ru"),
                            "Português" => Some("pt"),
                            "Français" => Some("fr"),
                            "ไทย" => Some("th"),
                            "Tiếng Việt" => Some("vi"),
                            "Italiano" => Some("it"),
                            "Deutsch" => Some("de"),
                            _ => None,
                        }),
                ),
                extra_info: [
                    ("Parodies", joined(&tags, "Parodies")),
                    ("Characters", joined(&tags, "Characters")),
                    ("Groups", joined(&tags, "Groups")),
                    ("Language", joined(&tags, "Language")),
                    ("Category", joined(&tags, "Category")),
                ]
                .into_iter()
                .filter_map(|(label, value)| {
                    Some(ext_common::api::ExtraInfo {
                        label: label.into(),
                        value: value.filter(|v| !v.trim().is_empty())?,
                    })
                })
                .collect(),
                description: details_description(&tags),
                genre: joined(&tags, "Tags"),
                status: STATUS_COMPLETED,
                update_strategy: UpdateStrategy::OnlyFetchOnce,
                initialized: true,
                memo: Map::new(),
                ..Default::default()
            },
            chapters: vec![SChapter {
                url: format!("/viewer?articleId={id}&page=1"),
                name: "Chapter".to_owned(),
                ..SChapter::default()
            }],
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
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", chapter.url)))
            .await?
            .success()?;
        let content_type = response
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
            .map_or("", |(_, value)| value.as_str());
        let viewer: Viewer = extract(content_type, &response.body, |payload| {
            payload.contains_key("slides")
        })?;
        Ok(viewer
            .slides
            .iter()
            .enumerate()
            .map(|(index, slide)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(slide.src.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page.image_url.clone().ok_or(SourceError::Unsupported)?;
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
    fn pages_replace_or_append_the_page_parameter() {
        assert_eq!(
            with_page(
                "https://hentaipaw.com/articles/search?keyword=&type=popular",
                2
            ),
            "https://hentaipaw.com/articles/search?keyword=&type=popular&page=2"
        );
        assert_eq!(
            with_page("https://hentaipaw.com/", 1),
            "https://hentaipaw.com/?page=1"
        );
    }

    #[test]
    fn the_recent_sort_drops_the_type_parameter() {
        assert_eq!(
            search_url("", 0),
            "https://hentaipaw.com/articles/search?keyword=&type=popular"
        );
        assert_eq!(
            search_url("", 1),
            "https://hentaipaw.com/articles/search?keyword="
        );
        assert_eq!(
            search_url("a b", 0),
            "https://hentaipaw.com/articles/search?keyword=a%20b&type=popular"
        );
    }

    #[test]
    fn tag_rows_keep_their_heading_and_links() {
        let doc = Html::parse_fragment(
            r#"<div id="article-tag-information">
                <div><div class="row"><h3>Artists<!-- -->:</h3><p>N/A</p></div></div>
                <div class="row"><h3>Parodies<!-- -->:</h3><a href="/parodies/1"><div>original</div></a></div>
            </div>"#,
        );
        let details = doc
            .select(&selector("#article-tag-information").unwrap())
            .next()
            .unwrap();
        let tags = parse_tags(details).unwrap();
        assert_eq!(
            tags,
            vec![
                ("Artists".to_owned(), Vec::new()),
                ("Parodies".to_owned(), vec!["original".to_owned()]),
            ]
        );
    }

    #[test]
    fn description_skips_tags_the_site_does_not_send() {
        let tags = vec![
            ("Parodies".to_owned(), vec!["original".to_owned()]),
            ("Language".to_owned(), vec!["日本語".to_owned()]),
        ];
        assert_eq!(
            details_description(&tags),
            Some("**Parodies:** original · **Language:** 日本語".to_owned())
        );
    }

    #[test]
    fn domains_are_stripped_from_card_urls() {
        assert_eq!(
            strip_domain("https://hentaipaw.com/articles/2718963"),
            "/articles/2718963"
        );
    }
}
