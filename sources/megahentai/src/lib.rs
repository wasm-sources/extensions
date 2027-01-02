#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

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

use crate::markdown::MarkdownBuilder;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://megahentai.biz";
const LIST_PATH: &str = "novos-capitulos-de-hentai-online-adicionados";
const SOURCE_ID: i64 = 6_293_316_436_960_053_544;

const TYPES: &[(&str, &str)] = &[
    ("Todos", ""),
    ("Manhwa", "Manhwa"),
    ("H-Manga", "H-Manga"),
    ("Doujinshi", "Doujinshi"),
    ("HQs", "HQ"),
];
const STATUSES: &[(&str, &str)] = &[("Todos", ""), ("Ativo", "Ativo"), ("Completo", "Completo")];
const ORDERS: &[(&str, &str)] = &[
    ("Views", "views"),
    ("Mais Recente", "new"),
    ("Mais Antigo", "old"),
];

pub struct MegaHentai {
    info: SourceInfo,
    net: Net,
}

impl MegaHentai {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MegaHentai".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MegaHentai ({})", lang.to_uppercase()),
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

    async fn manga_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let card_sel = selector(".items_grid article, .result-item article")?;
        let next_sel = selector(".pagination #nextpagination")?;
        let mut mangas = Vec::new();
        for card in doc.select(&card_sel) {
            mangas.push(manga_from_card(card, &base)?);
        }
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_sel).next().is_some(),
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
impl Source for MegaHentai {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Os filtros não se aplicam à busca por texto".to_owned(),
            },
            Filter::Select {
                name: "Tipo".to_owned(),
                values: TYPES.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Ordenar".to_owned(),
                values: ORDERS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Toque em 'Redefinir' para carregar os filtros".to_owned(),
            },
        ])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = list_url(Some("popular"), page)?;
        self.manga_list(url.as_str()).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = list_url(Some(LIST_PATH), page)?;
        self.manga_list(url.as_str()).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = list_url(None, page)?;
        if query.trim().is_empty() {
            let mut path_url = list_url(Some(LIST_PATH), page)?;
            {
                let mut pairs = path_url.query_pairs_mut();
                for (param, values, position) in [("t", TYPES, 1), ("status", STATUSES, 2)] {
                    pairs.append_pair(param, select_value(filters, position, values));
                }
                pairs.append_pair("genero", "");
                pairs.append_pair("order", select_value(filters, 3, ORDERS));
            }
            url = path_url;
        } else {
            url.query_pairs_mut()
                .append_pair("s", query)
                .append_pair("post_type", "colecoes");
        }
        self.manga_list(url.as_str()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self
            .get_doc(&format!("{BASE_URL}/ler-online/{}/", manga.url))
            .await?;
        let mut details = parse_details(&doc, &base, &manga)?;
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: parse_chapters(&doc, &base)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/ler-online/{}/", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/ler/{}/", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = format!("{BASE_URL}/ler/{}/", chapter.url);
        let token = {
            let (doc, base) = self.get_doc(&chapter_url).await?;
            let Some(link) = doc
                .select(&selector("#content.cap > a[href*=token]")?)
                .next()
            else {
                return chapter_images(&doc, &base);
            };
            let url = Url::parse(&abs_url(&base, link, "href"))
                .map_err(|err| SourceError::Other(err.to_string()))?;
            url.query_pairs()
                .find(|(key, _)| key == "a")
                .and_then(|(_, target)| base.join(&target).ok())
                .and_then(|target| {
                    target
                        .query_pairs()
                        .find(|(key, _)| key == "token")
                        .map(|(_, token)| token.into_owned())
                })
                .ok_or_else(|| SourceError::Other("missing chapter token".into()))?
        };
        let mut url =
            Url::parse(&chapter_url).map_err(|err| SourceError::Other(err.to_string()))?;
        url.query_pairs_mut().append_pair("token", &token);
        let (doc, base) = self.get_doc(url.as_str()).await?;
        chapter_images(&doc, &base)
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
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))?;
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

fn text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            scraper::Node::Text(t) => Some(t.text.as_ref()),
            scraper::Node::Element(e) if e.name() == "br" => Some(" "),
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Element(_)
            | scraper::Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if value.starts_with("http://") || value.starts_with("https://") => {
            value.to_owned()
        }
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn list_url(path: Option<&str>, page: i32) -> Result<Url, SourceError> {
    let mut url = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("base url cannot have a path".to_owned()))?;
        if let Some(path) = path {
            segments.push(path);
        }
        if page > 1 {
            segments.push("page");
            segments.push(&page.to_string());
        }
        segments.push("");
    }
    Ok(url)
}

fn select_value<'a>(
    filters: &[FilterChange],
    position: i32,
    values: &[(&'a str, &'a str)],
) -> &'a str {
    let state = filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    values
        .get(state)
        .or_else(|| values.first())
        .map_or("", |(_, value)| *value)
}

fn slug_from_href(href: &str) -> String {
    let path = href.split_once("://").map_or(href, |(_, rest)| {
        rest.find('/').map_or(rest, |index| &rest[index..])
    });
    let raw = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .nth(1)
        .unwrap_or_default();
    percent_encoding::percent_decode_str(raw)
        .decode_utf8_lossy()
        .into_owned()
}

fn image_url(base: &Url, img: ElementRef<'_>) -> Option<String> {
    let raw = match img
        .attr("data-src")
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        Some(_) => abs_url(base, img, "data-src"),
        None => abs_url(base, img, "src"),
    };
    (!raw.is_empty()).then(|| strip_thumbnail_size(&raw))
}

fn strip_thumbnail_size(url: &str) -> String {
    let Some(dot) = url.rfind('.') else {
        return url.to_owned();
    };
    let (stem, extension) = url.split_at(dot);
    let Some(dash) = stem.rfind('-') else {
        return url.to_owned();
    };
    let suffix = &stem[dash + 1..];
    let Some((width, height)) = suffix.split_once('x') else {
        return url.to_owned();
    };
    if !width.is_empty()
        && width.bytes().all(|b| b.is_ascii_digit())
        && !height.is_empty()
        && height.bytes().all(|b| b.is_ascii_digit())
    {
        format!("{}{extension}", &stem[..dash])
    } else {
        url.to_owned()
    }
}

fn manga_from_card(card: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link_sel = selector("h3 a, .title a")?;
    let img_sel = selector("img")?;
    let link = card
        .select(&link_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing card link".to_owned()))?;
    Ok(SManga {
        url: slug_from_href(&abs_url(base, link, "href")),
        title: Some(text(link)),
        thumbnail_url: card
            .select(&img_sel)
            .next()
            .and_then(|img| image_url(base, img)),
        ..SManga::default()
    })
}

fn parse_details(doc: &Html, base: &Url, old: &SManga) -> Result<SManga, SourceError> {
    let header_sel = selector(".sheader_content")?;
    let header = doc
        .select(&header_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing series header".to_owned()))?;
    let h1_sel = selector("h1")?;
    let h1 = header
        .select(&h1_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing series title".to_owned()))?;
    let poster_sel = selector(".poster .thumb img")?;
    let genre_sel = selector(r#".gen_flex a[href*="/genero/"]"#)?;
    let sinopse_sel = selector(".sinopse .texto")?;
    let alt_sel = selector(".alt_title li")?;
    let title = text(h1);
    let title = title
        .strip_prefix("Todos os Capítulos de ")
        .unwrap_or(&title)
        .to_owned();
    let author = data_info_links(header, "Autor")?;
    let artist = data_info_links(header, "Artista")?;
    let genres = header.select(&genre_sel).map(text).collect();
    let status = status_of(header)?;
    let mut description = MarkdownBuilder::new();
    description.description_html(header.select(&sinopse_sel).next(), base, false);

    Ok(SManga {
        url: old.url.clone(),
        title: Some(title),
        thumbnail_url: header
            .select(&poster_sel)
            .next()
            .and_then(|img| image_url(base, img)),
        author,
        artist,
        genres,
        status,
        alt_titles: header.select(&alt_sel).map(text).collect(),
        description: description.build(),
        ..SManga::default()
    })
}

fn join_texts<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> Option<String> {
    let joined = elements.map(text).collect::<Vec<_>>().join(", ");
    (!joined.is_empty()).then_some(joined)
}

fn data_info_links(header: ElementRef<'_>, keyword: &str) -> Result<Option<String>, SourceError> {
    let info_sel = selector(".data_info")?;
    let div_sel = selector("div")?;
    let link_sel = selector("a")?;
    for info in header.select(&info_sel) {
        let matches_keyword = info
            .select(&div_sel)
            .any(|div| own_text(div).contains(keyword));
        if matches_keyword {
            return Ok(join_texts(info.select(&link_sel)));
        }
    }
    Ok(None)
}

fn status_of(header: ElementRef<'_>) -> Result<i32, SourceError> {
    let info_sel = selector(".data_info")?;
    let div_sel = selector("div")?;
    let span_sel = selector("span")?;
    for info in header.select(&info_sel) {
        let matches_keyword = info
            .select(&div_sel)
            .any(|div| own_text(div).contains("Status"));
        if matches_keyword {
            let status = info.select(&span_sel).next().map_or_default(text);
            return Ok(match status.to_lowercase().as_str() {
                "ativo" => 1,
                "completo" => 2,
                _ => 0,
            });
        }
    }
    Ok(0)
}

#[derive(Deserialize)]
struct SchemaGraph {
    #[serde(rename = "@graph")]
    graph: Vec<SchemaNode>,
}

#[derive(Deserialize)]
struct SchemaNode {
    #[serde(rename = "dateModified", default)]
    date_modified: Option<String>,
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let updated = script_data(doc)?;
    let date_upload = updated.map_or(0, |date| {
        DateTime::parse_from_rfc3339(&date).map_or(0, |date| date.timestamp_millis())
    });
    let link_sel = selector("ul#capitulos li.bookc > a")?;
    let name_sel = selector("span:not(.pt1)")?;
    Ok(doc
        .select(&link_sel)
        .enumerate()
        .map(|(index, link)| SChapter {
            url: slug_from_href(&abs_url(base, link, "href")),
            name: link.select(&name_sel).next().map_or_default(text),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: if index == 0 { date_upload } else { 0 },
            memo: serde_json::Map::new(),
            ..Default::default()
        })
        .collect())
}

fn script_data(doc: &Html) -> Result<Option<String>, SourceError> {
    let script_sel = selector("script.yoast-schema-graph")?;
    let Some(script) = doc.select(&script_sel).next() else {
        return Ok(None);
    };
    let data: String = script.text().collect();
    let Ok(graph) = serde_json::from_str::<SchemaGraph>(&data) else {
        return Ok(None);
    };
    Ok(graph.graph.into_iter().find_map(|node| node.date_modified))
}

fn chapter_images(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let img_sel = selector("#content.cap > img")?;
    Ok(doc
        .select(&img_sel)
        .enumerate()
        .map(|(index, img)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_url(base, img, "src")),
            music_key: None,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_sizes_are_stripped() {
        assert_eq!(
            strip_thumbnail_size("https://megahentai.biz/a/1365797863-185x278.webp"),
            "https://megahentai.biz/a/1365797863.webp"
        );
        assert_eq!(
            strip_thumbnail_size("https://megahentai.biz/a/1365797863.webp"),
            "https://megahentai.biz/a/1365797863.webp"
        );
        assert_eq!(
            strip_thumbnail_size("https://megahentai.biz/a/x-12x34-not-an-ext"),
            "https://megahentai.biz/a/x-12x34-not-an-ext"
        );
    }

    #[test]
    fn list_urls_use_the_trailing_slash_and_page_segment() {
        assert_eq!(
            list_url(Some("popular"), 1).unwrap().as_str(),
            "https://megahentai.biz/popular/"
        );
        assert_eq!(
            list_url(Some("popular"), 2).unwrap().as_str(),
            "https://megahentai.biz/popular/page/2/"
        );
        assert_eq!(
            list_url(None, 2).unwrap().as_str(),
            "https://megahentai.biz/page/2/"
        );
        assert_eq!(
            list_url(None, 1).unwrap().as_str(),
            "https://megahentai.biz/"
        );
    }

    #[test]
    fn card_hrefs_yield_the_slug() {
        assert_eq!(
            slug_from_href("https://megahentai.biz/ler-online/alternative-account-trap/"),
            "alternative-account-trap"
        );
        assert_eq!(slug_from_href("nonsense"), "");
    }

    #[test]
    fn select_values_use_the_configured_option() {
        let filters = [FilterChange {
            position: 1,
            select_state: Some(3),
            ..FilterChange::default()
        }];
        assert_eq!(select_value(&filters, 1, TYPES), "Doujinshi");
        assert_eq!(select_value(&filters, 2, STATUSES), "");
        assert_eq!(select_value(&filters, 3, ORDERS), "views");
    }
}
