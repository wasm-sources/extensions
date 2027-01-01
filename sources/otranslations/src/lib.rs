mod dto;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use percent_encoding::percent_decode_str;
use scraper::{ElementRef, Html, Node, Selector};
use serde::de::DeserializeOwned;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ReaderProps, SeriesEntry, Trending, search_words, unwrap_astro};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://otl.moe";
const SOURCE_ID: i64 = 8_863_679_261_776_988_936;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

pub struct OTranslations {
    info: SourceInfo,
    net: Net,
}

impl OTranslations {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "O Translations".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("O Translations ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get(&self, url: String) -> Result<Response, SourceError> {
        self.net.send(Request::get(url)).await?.success()
    }

    async fn fetch_catalogue(&self) -> Result<Vec<SeriesEntry>, SourceError> {
        let response = self.get(format!("{BASE_URL}/search-index.json")).await?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid catalogue JSON: {error}")))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/series/{}/", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/read/{}/", chapter.url)
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments = path_segments(url);
        if !matches!(
            segments.first().map(String::as_str),
            Some("series" | "read")
        ) {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: slug.clone(),
            ..SManga::default()
        };
        let response = self.get(Self::manga_url(&manga)).await?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        let doc = Html::parse_document(&response.text());
        Ok(Some(parse_details(&manga, &doc, &base)?))
    }
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn select<'a>(doc: &'a Html, css: &str) -> Result<Vec<ElementRef<'a>>, SourceError> {
    Ok(doc.select(&parse_selector(css)?).collect())
}

fn first<'a>(doc: &'a Html, css: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    Ok(doc.select(&parse_selector(css)?).next())
}

fn normalize(text: &str) -> String {
    text.split(|character: char| character.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    normalize(&el.text().collect::<String>())
}

fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    normalize(&raw)
}

fn text_or_null(el: Option<ElementRef<'_>>) -> Option<String> {
    el.map(jsoup_text).filter(|text| !text.is_empty())
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base
            .join(value)
            .map_or_else(|_| String::new(), String::from),
        _ => String::new(),
    }
}

fn info<'a>(doc: &'a Html, label: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    let needle = label.to_lowercase();
    for block in select(doc, "dl div")? {
        let labelled = block.children().filter_map(ElementRef::wrap).any(|child| {
            child.value().name() == "dt" && own_text(child).to_lowercase().contains(&needle)
        });
        if labelled {
            return Ok(block
                .children()
                .filter_map(ElementRef::wrap)
                .find(|child| child.value().name() == "dd"));
        }
    }
    Ok(None)
}

fn status_code(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => STATUS_ONGOING,
        Some("completed") => STATUS_COMPLETED,
        Some("hiatus") => STATUS_ON_HIATUS,
        Some("cancelled") => STATUS_CANCELLED,
        Some("dropped") => 7,
        _ => STATUS_UNKNOWN,
    }
}

fn escape_link_text(text: &str) -> String {
    text.replace('[', "\\[").replace(']', "\\]")
}

fn parse_details(manga: &SManga, doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let heading = first(doc, "main h1")?
        .ok_or_else(|| SourceError::Other(format!("missing title for {}", manga.url)))?;
    let genres = {
        let mut genres: Vec<String> = Vec::new();
        if let Some(value) = text_or_null(info(doc, "Type")?) {
            genres.push(value);
        }
        for item in select(doc, "main h1 ~ ul > li")? {
            genres.push(jsoup_text(item));
        }
        if let Some(tags) = info(doc, "Tags")? {
            for tag in tags.select(&parse_selector("span")?) {
                genres.push(jsoup_text(tag));
            }
        }
        let mut unique: Vec<String> = Vec::new();
        for genre in genres {
            if !unique.contains(&genre) {
                unique.push(genre);
            }
        }
        if unique.is_empty() {
            None
        } else {
            Some(unique.join(", "))
        }
    };
    let mut description: Vec<String> = Vec::new();
    let meta: Vec<String> = ["Year", "Content Rating"]
        .iter()
        .filter_map(|label| {
            info(doc, label)
                .ok()
                .flatten()
                .and_then(|el| text_or_null(Some(el)))
        })
        .collect();
    if !meta.is_empty() {
        description.push(meta.join(" · "));
    }
    if let Some(synopsis) = first(doc, "[data-synopsis]")?
        .map(|element| element.text().collect::<String>().trim().to_owned())
        .filter(|text| !text.is_empty())
    {
        description.push(synopsis);
    }
    if let Some(alternative) =
        text_or_null(heading.prev_siblings().next().and_then(ElementRef::wrap))
    {
        description.push(format!("**Alternative title:**\n- {alternative}"));
    }
    let external_links = details_links(doc, base, &mut description)?;
    Ok(SManga {
        url: manga.url.clone(),
        title: Some(jsoup_text(heading)),
        thumbnail_url: first(doc, "[data-cover-open] img")?.map(|img| abs_url(base, img, "src")),
        author: text_or_null(info(doc, "Authors")?),
        artist: text_or_null(info(doc, "Artists")?),
        alt_titles: text_or_null(heading.prev_siblings().next().and_then(ElementRef::wrap))
            .into_iter()
            .collect(),
        extra_info: [
            ("Year", text_or_null(info(doc, "Year")?)),
            ("Content Rating", text_or_null(info(doc, "Content Rating")?)),
        ]
        .into_iter()
        .filter_map(|(label, value)| {
            Some(ext_common::api::ExtraInfo {
                label: label.into(),
                value: value.filter(|v| !v.trim().is_empty())?,
            })
        })
        .collect(),
        trackers: ext_common::metadata::parse_trackers(
            external_links.iter().map(|l| l.url.as_str()),
        ),
        external_links,
        genre: genres,
        status: status_code(
            info(doc, "Status")?
                .as_ref()
                .map(|el| jsoup_text(*el))
                .as_deref(),
        ),
        description: if description.is_empty() {
            None
        } else {
            Some(description.join("\n\n"))
        },
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn path_segments(url: &Url) -> Vec<String> {
    url.path_segments().map_or_default(|segments| {
        segments
            .filter(|segment| !segment.is_empty())
            .map(|segment| percent_decode_str(segment).decode_utf8_lossy().into_owned())
            .collect()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters = Vec::new();
    for element in select(doc, "li[data-chapter-number]")? {
        let number = element.attr("data-chapter-number").unwrap_or_default();
        let title = element.attr("data-chapter-title").unwrap_or_default();
        let href = element
            .select(&parse_selector("a[href]")?)
            .next()
            .map(|anchor| abs_url(base, anchor, "href"))
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        let url = Url::parse(&href)
            .map_err(|error| SourceError::Other(format!("invalid chapter url {href}: {error}")))?;
        let url = path_segments(&url)
            .into_iter()
            .skip(1)
            .collect::<Vec<_>>()
            .join("/");
        let name = if title.is_empty() {
            format!("Chapter {number}")
        } else if title.starts_with("Chapter ") {
            title.to_owned()
        } else {
            format!("Chapter {number}: {title}")
        };
        chapters.push(SChapter {
            url,
            name,
            chapter_number: number.parse::<f32>().unwrap_or(-1.0),
            scanlator: None,
            date_upload: 0,
            memo: Map::new(),
            ..Default::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

fn ranking(entries: &[SeriesEntry], words: &[String]) -> Result<Vec<SManga>, SourceError> {
    let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    let mut scored: Vec<(&SeriesEntry, i32)> = entries
        .iter()
        .filter_map(|entry| {
            let scores: Vec<i32> = words.iter().map(|word| entry.score(word)).collect();
            if scores.contains(&0) {
                None
            } else {
                Some((entry, scores.iter().sum()))
            }
        })
        .collect();
    scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.title.cmp(&b.0.title)));
    Ok(scored
        .into_iter()
        .map(|(entry, _)| entry.to_smanga(&base))
        .collect())
}

fn web_url(query: &str) -> Option<Url> {
    Url::parse(query)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

fn to_mangas_page(entries: &[SeriesEntry], order: &[String]) -> Result<MangasPage, SourceError> {
    let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    let mut ranked: Vec<&SeriesEntry> = entries.iter().collect();
    let fallback = order.len();
    ranked.sort_by_key(|entry| {
        order
            .iter()
            .position(|slug| slug == &entry.slug)
            .unwrap_or(fallback)
    });
    Ok(MangasPage {
        mangas: ranked.iter().map(|entry| entry.to_smanga(&base)).collect(),
        has_next_page: false,
    })
}

fn read_json<T: DeserializeOwned>(response: &Response) -> Result<T, SourceError> {
    serde_json::from_slice(&response.body)
        .map_err(|error| SourceError::Other(format!("invalid JSON: {error}")))
}

fn latest_slugs(response: &Response) -> Result<Vec<String>, SourceError> {
    let base = Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
    let doc = Html::parse_document(&response.text());
    let mut order: Vec<String> = Vec::new();
    for anchor in select(&doc, "[data-latest-item] a[href*='/series/']")? {
        let href = abs_url(&base, anchor, "href");
        let Ok(url) = Url::parse(&href) else {
            continue;
        };
        if let Some(slug) = path_segments(&url).get(1)
            && !order.contains(slug)
        {
            order.push(slug.clone());
        }
    }
    Ok(order)
}

#[async_trait]
impl Source for OTranslations {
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
        let trending: Trending = read_json(
            &self
                .get(format!("{BASE_URL}/api/trending?window=today"))
                .await?,
        )?;
        let catalogue = self.fetch_catalogue().await?;
        let order: Vec<String> = trending
            .series
            .into_iter()
            .map(|entry| entry.series)
            .collect();
        to_mangas_page(&catalogue, &order)
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let order = latest_slugs(&self.get(format!("{BASE_URL}/")).await?)?;
        let catalogue = self.fetch_catalogue().await?;
        to_mangas_page(&catalogue, &order)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = web_url(query) {
            let mangas = self.get_manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let words = search_words(query);
        let catalogue = self.fetch_catalogue().await?;
        if words.is_empty() {
            return to_mangas_page(&catalogue, &[]);
        }
        Ok(MangasPage {
            mangas: ranking(&catalogue, &words)?,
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
        let response = self.get(Self::manga_url(&manga)).await?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        let doc = Html::parse_document(&response.text());
        Ok(MangaUpdate {
            manga: parse_details(&manga, &doc, &base)?,
            chapters: parse_chapters(&doc, &base)?,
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
        let response = self.get(Self::chapter_url(chapter)).await?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        let doc = Html::parse_document(&response.text());
        let island = first(&doc, "astro-island[component-url*='/Reader']")?
            .ok_or_else(|| SourceError::Other("missing reader props".to_owned()))?;
        let props = island
            .attr("props")
            .ok_or_else(|| SourceError::Other("missing reader props".to_owned()))?;
        let value: serde_json::Value = serde_json::from_str(props)
            .map_err(|error| SourceError::Other(format!("invalid reader props: {error}")))?;
        let reader: ReaderProps = serde_json::from_value(unwrap_astro(&value))
            .map_err(|error| SourceError::Other(format!("invalid reader props: {error}")))?;
        reader
            .chapter
            .pages
            .iter()
            .enumerate()
            .map(|(index, path)| {
                let image_url = base.join(path).map_err(|error| {
                    SourceError::Other(format!("invalid image url {path}: {error}"))
                })?;
                Ok(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url.to_string()),
                    music_key: None,
                })
            })
            .collect()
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
        let fetched = self.get(url).await?.into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url.to_owned()).await?.into_fetched())
    }
}

fn details_links(
    doc: &Html,
    base: &Url,
    description: &mut Vec<String>,
) -> Result<Vec<ext_common::api::ExternalLink>, SourceError> {
    let mut external_links = Vec::new();
    if let Some(links) = info(doc, "Links")? {
        let anchors: Vec<ElementRef<'_>> = links.select(&parse_selector("a[href]")?).collect();
        if !anchors.is_empty() {
            external_links = anchors
                .iter()
                .map(|a| ext_common::api::ExternalLink {
                    label: jsoup_text(*a),
                    url: abs_url(base, *a, "href"),
                    language: None,
                })
                .collect();
            let rendered: Vec<String> = anchors
                .into_iter()
                .map(|anchor| {
                    format!(
                        "- [{}]({})",
                        escape_link_text(&jsoup_text(anchor)),
                        abs_url(base, anchor, "href")
                    )
                })
                .collect();
            description.push(format!("**Links:**\n{}", rendered.join("\n")));
        }
    }

    Ok(external_links)
}
