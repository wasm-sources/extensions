#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde::de::{MapAccess, Visitor};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::escape_markdown_syntax;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://tinyview.com";
const SOURCE_ID: i64 = 2_631_104_441_524_479_327;
const SUBSCRIBERS_ONLY: &str = "subscribers-only";
const SERIES_DIRECTORY: &str = "/tinyview/comic-series-directory";

pub const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "center",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dd",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "frame",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hgroup",
    "hr",
    "html",
    "legend",
    "li",
    "main",
    "menu",
    "menuitem",
    "nav",
    "ol",
    "optgroup",
    "option",
    "p",
    "param",
    "pre",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "title",
    "tr",
    "ul",
];

pub struct Tinyview {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl Tinyview {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Tinyview".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Tinyview ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn get_comic(&self, path: &str) -> Result<Comic, SourceError> {
        let url = format!("{}{path}/index.json", cdn_url());
        let response = self.net.send(Request::get(url)).await?.success()?;
        let comic: ComicResponse = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(comic.comics)
    }

    async fn get_directory(&self) -> Result<Vec<Panel>, SourceError> {
        let comic = self.get_comic(SERIES_DIRECTORY).await?;
        Ok(comic
            .panels
            .into_iter()
            .filter(|panel| panel.action.is_some())
            .collect())
    }

    async fn manga_by_url(&self, query: &str) -> Result<Option<SManga>, SourceError> {
        let Ok(url) = Url::parse(query) else {
            return Ok(None);
        };
        if url.host_str().map(|host| host.trim_start_matches("www."))
            != Some(host(BASE_URL).as_str())
        {
            return Ok(None);
        }
        let Some(series) = url.path_segments().and_then(|mut segments| {
            segments
                .by_ref()
                .find(|segment| !segment.is_empty())
                .map(str::to_owned)
        }) else {
            return Ok(None);
        };
        let wanted = format!("/{series}");
        let directory = self.get_directory().await?;
        let found = directory
            .iter()
            .find(|panel| panel.path().as_deref() == Some(wanted.as_str()));
        match found {
            Some(panel) => Ok(Some(panel.to_smanga(&cdn_url())?)),
            None => Ok(None),
        }
    }
}

fn panel_image_url(path: &str, image: &str) -> Result<String, SourceError> {
    let base = Url::parse(&format!("{}{path}/", cdn_url()))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    base.join(image)
        .map(|url| url.to_string())
        .map_err(|error| SourceError::Other(error.to_string()))
}

fn cdn_url() -> String {
    format!("https://cdn.{}", host(BASE_URL))
}

fn host(url: &str) -> String {
    Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(str::to_owned))
        .unwrap_or_default()
}

#[derive(Deserialize)]
struct ComicResponse {
    comics: Comic,
}

#[derive(Default)]
struct Links(Vec<(String, String)>);

impl<'de> Deserialize<'de> for Links {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct LinksVisitor;

        impl<'de> Visitor<'de> for LinksVisitor {
            type Value = Links;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a map of link names to URLs")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut links = Vec::new();
                while let Some((name, url)) = map.next_entry::<String, String>()? {
                    links.push((name, url));
                }
                Ok(Links(links))
            }
        }

        deserializer.deserialize_map(LinksVisitor)
    }
}

#[derive(Deserialize)]
struct Comic {
    title: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    links: Links,
    panels: Vec<Panel>,
    #[serde(rename = "show-to", default)]
    show_to: Option<String>,
}

#[derive(Deserialize)]
struct Panel {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    image: Option<String>,
    #[serde(default)]
    action: Option<String>,
    #[serde(rename = "actionType", default)]
    action_type: Option<String>,
    #[serde(default)]
    template: Option<String>,
    #[serde(default)]
    datetime: Option<String>,
    #[serde(rename = "show-to", default)]
    show_to: Option<String>,
    #[serde(rename = "inAppProducts", default)]
    in_app_products: Option<serde_json::Value>,
}

impl Panel {
    fn path(&self) -> Option<String> {
        self.action
            .as_deref()
            .map(|action| action.trim_end_matches("/index.json").to_owned())
    }

    fn matches(&self, query: &str) -> bool {
        let needle = query.to_lowercase();
        self.title
            .as_deref()
            .is_some_and(|title| title.to_lowercase().contains(&needle))
            || self
                .description
                .as_deref()
                .is_some_and(|description| description.to_lowercase().contains(&needle))
    }

    fn to_smanga(&self, cdn_url: &str) -> Result<SManga, SourceError> {
        let url = self
            .path()
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?;
        let title = self
            .title
            .clone()
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?;
        let thumbnail_url = self
            .image
            .as_deref()
            .map(|image| Url::parse(&format!("{cdn_url}/")).and_then(|base| base.join(image)))
            .transpose()
            .map_err(|error| SourceError::Other(error.to_string()))?
            .map(Into::into);
        Ok(SManga {
            url,
            title: Some(title),
            description: self.description.clone(),
            thumbnail_url,
            ..SManga::default()
        })
    }

    fn is_comic_of(&self, series: &str) -> bool {
        self.action.as_deref().is_some_and(|action| {
            action.starts_with(&format!("/{series}/"))
                && action.ends_with("/index.json")
                && self.action_type.as_deref().is_none_or(str::is_empty)
                && self.in_app_products.is_none()
        })
    }

    fn to_schapter(&self, number: usize) -> Result<SChapter, SourceError> {
        let url = self
            .path()
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?;
        let title = self
            .title
            .clone()
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?;
        let name = if self.show_to.as_deref() == Some(SUBSCRIBERS_ONLY) {
            format!("🔒 {}", title.trim())
        } else {
            title.trim().to_owned()
        };
        Ok(SChapter {
            url,
            name,
            #[expect(
                clippy::as_conversions,
                clippy::cast_precision_loss,
                reason = "SChapter.chapter_number is f32"
            )]
            chapter_number: number as f32,
            content_access: if self.show_to.as_deref() == Some(SUBSCRIBERS_ONLY) {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            date_upload: self.date(),
            ..SChapter::default()
        })
    }

    fn date(&self) -> i64 {
        let iso = instant(self.datetime.as_deref());
        if iso != 0 {
            iso
        } else {
            rfc1123(self.datetime.as_deref())
        }
    }
}

fn instant(raw: Option<&str>) -> i64 {
    raw.and_then(|text| chrono::DateTime::parse_from_rfc3339(text.trim()).ok())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn rfc1123(raw: Option<&str>) -> i64 {
    raw.and_then(|text| chrono::DateTime::parse_from_rfc2822(text.trim()).ok())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn capitalize(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn build_description(comic: &Comic, base: &Url) -> Option<String> {
    let mut sections = Vec::new();
    if let Some(description) = &comic.description
        && let Some(rendered) = markdown::render(description, base)
    {
        let trimmed = rendered.trim();
        if !trimmed.is_empty() {
            sections.push(trimmed.to_owned());
        }
    }
    let items: Vec<(String, String)> = comic
        .links
        .0
        .iter()
        .map(|(site, link)| (capitalize(site), link.clone()))
        .filter(|(_, link)| !link.is_empty())
        .collect();
    if !items.is_empty() {
        let lines: Vec<String> = items
            .iter()
            .map(|(text, url)| {
                format!(
                    "- [{}]({})",
                    escape_markdown_syntax(text),
                    markdown::encode_url(url)
                )
            })
            .collect();
        sections.push(format!(
            "**{}:**\n{}",
            escape_markdown_syntax("Links"),
            lines.join("\n")
        ));
    }
    if sections.is_empty() {
        None
    } else {
        Some(sections.join("\n\n"))
    }
}

#[async_trait]
impl Source for Tinyview {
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
        let cdn = cdn_url();
        let directory = self.get_directory().await?;
        let mangas = directory
            .iter()
            .map(|panel| panel.to_smanga(&cdn))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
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
        if let Some(manga) = self.manga_by_url(query).await? {
            return Ok(MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            });
        }
        let cdn = cdn_url();
        let trimmed = query.trim();
        let directory = self.get_directory().await?;
        let mangas = directory
            .iter()
            .filter(|panel| panel.matches(trimmed))
            .map(|panel| panel.to_smanga(&cdn))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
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
        let comic = self.get_comic(&manga.url).await?;
        let series = manga.url.trim_start_matches('/').to_owned();
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        let thumbnail_url = match comic
            .panels
            .iter()
            .find(|panel| panel.image.is_some() && panel.action.is_none())
            .and_then(|panel| panel.image.as_deref())
        {
            Some(image) => Some(panel_image_url(&manga.url, image)?),
            None => manga.thumbnail_url.clone(),
        };
        let details = SManga {
            url: manga.url.clone(),
            title: Some(comic.title.clone()),
            external_links: comic
                .links
                .0
                .iter()
                .filter(|(_, url)| !url.is_empty())
                .map(|(site, url)| ext_common::api::ExternalLink {
                    label: capitalize(site),
                    url: url.clone(),
                    language: None,
                })
                .collect(),
            description: build_description(&comic, &base),
            thumbnail_url,
            initialized: true,
            ..SManga::default()
        };

        let now = (self.now)();
        let mut comics: Vec<&Panel> = comic
            .panels
            .iter()
            .filter(|panel| panel.is_comic_of(&series))
            .filter(|panel| panel.date() <= now)
            .collect();
        let mut seen = Vec::new();
        comics.retain(|panel| {
            let path = panel.path();
            let keep = !seen.contains(&path);
            if keep {
                seen.push(path);
            }
            keep
        });
        comics.sort_by_key(|panel| std::cmp::Reverse(panel.date()));
        let chapters = comics
            .iter()
            .enumerate()
            .map(|(index, panel)| panel.to_schapter(comics.len() - index))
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
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let comic = self.get_comic(&chapter.url).await?;
        if comic.show_to.as_deref() == Some(SUBSCRIBERS_ONLY) {
            return Ok(Vec::new());
        }
        let mut pages = Vec::new();
        for panel in &comic.panels {
            let Some(image) = panel.image.as_deref() else {
                continue;
            };
            if panel.action.is_some() || panel.template.as_deref() == Some("bonus") {
                continue;
            }
            pages.push(Page {
                index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(panel_image_url(&chapter.url, image)?),
                music_key: None,
            });
        }
        Ok(pages)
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
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_and_rfc_dates_are_read() {
        assert_eq!(instant(Some("2026-12-04T21:33:00.000Z")), 1_796_419_980_000);
        assert_eq!(instant(Some("Fri, 4 Dec 2026 21:33:00 GMT")), 0);
        assert_eq!(
            rfc1123(Some("Fri, 4 Dec 2026 21:33:00 GMT")),
            1_796_419_980_000
        );
    }

    #[test]
    fn paths_drop_the_index_suffix() {
        let panel = Panel {
            title: Some("Episode 1".to_owned()),
            description: None,
            image: None,
            action: Some("/boids/2026/08/27/episode-1/index.json".to_owned()),
            action_type: None,
            template: None,
            datetime: None,
            show_to: None,
            in_app_products: None,
        };
        assert_eq!(panel.path().as_deref(), Some("/boids/2026/08/27/episode-1"));
        assert!(panel.is_comic_of("boids"));
        assert!(!panel.is_comic_of("kowal-comics"));
    }

    #[test]
    fn link_names_keep_their_first_letter_capitalised() {
        assert_eq!(capitalize("website"), "Website");
        assert_eq!(capitalize(""), "");
    }
}
