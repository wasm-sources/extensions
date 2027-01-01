#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentaiyaoi.net";
const SOURCE_ID: i64 = 6_995_004_880_331_021_153;

const CATEGORIES: [(&str, &str); 7] = [
    ("Cartoon Pornô", "cartoon-porno"),
    ("Comics", "comics"),
    ("Doujinshi", "doujinshi"),
    ("Hentai", "hentai"),
    ("Hentai 3D", "hentai-3d"),
    ("Imagens Hentai", "imagens"),
    ("Sem Censura", "sem-censura"),
];

const TAGS: [(&str, &str); 41] = [
    ("Ahegao", "ahegao"),
    ("Anal", "anal"),
    ("Bara", "bara"),
    ("Bêbado", "bebado"),
    ("Beijo Grego", "beijo-grego"),
    ("Bondage", "bondage"),
    ("Boquete", "boquete"),
    ("Brinquedos Sexuais", "brinquedos-sexuais"),
    ("Camisinha", "camisinha"),
    ("Colegial", "colegial"),
    ("Controle da Mente", "controle-da-mente"),
    ("Creampie", "creampie"),
    ("Crossdressing", "crossdressing"),
    ("Cuntboy", "cuntboy"),
    ("Dark Skin", "dark-skin"),
    ("Dedilhada", "dedilhada"),
    ("Dilf", "dilf"),
    ("Dupla Penetração", "dupla-penetracao"),
    ("Estupro", "estupro"),
    ("Exibicionismo", "exibicionismo"),
    ("Femboy", "femboy"),
    ("Footjob", "footjob"),
    ("Furry", "furry"),
    ("Futanari", "futanari"),
    ("Gordinho", "gordinho"),
    ("Grupal", "grupal"),
    ("Incesto", "incesto"),
    ("Maiô", "maio"),
    ("Massagem na Próstata", "massagem-na-prostata"),
    ("Masturbação", "masturbacao"),
    ("Natal", "natal"),
    ("Netorare", "netorare"),
    ("Pau Grande", "pau-grande"),
    ("Policial", "policial"),
    ("Professor", "professor"),
    ("Romance", "romance"),
    ("Shotacon", "shotacon"),
    ("Tentáculos", "tentaculos"),
    ("Tomgirl", "tomgirl"),
    ("Trap", "trap"),
    ("Yaoi", "yaoi"),
];

pub struct HentaiYaoi {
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

fn site_host() -> &'static str {
    let (origin, _) = split_origin(BASE_URL);
    origin.split("://").nth(1).unwrap_or_default()
}

fn option_pairs<'a>(values: &'a [(&'a str, &'a str)]) -> (Vec<String>, Vec<Option<&'a str>>) {
    let mut labels = vec!["Todas".to_owned()];
    let mut urls: Vec<Option<&str>> = vec![None];
    for (label, slug) in values {
        labels.push((*label).to_owned());
        urls.push(Some(slug));
    }
    (labels, urls)
}

fn filter_list() -> Vec<Filter> {
    let (category_labels, _) = option_pairs(&CATEGORIES);
    let (tag_labels, _) = option_pairs(&TAGS);
    vec![
        Filter::Header {
            name: "Os filtros são ignorados na busca por texto".to_owned(),
        },
        Filter::Select {
            name: "Categoria".to_owned(),
            values: category_labels,
            default: 0,
        },
        Filter::Select {
            name: "Tag".to_owned(),
            values: tag_labels,
            default: 0,
        },
    ]
}

fn selected<'a>(
    values: &'a [(&'a str, &'a str)],
    filters: &[FilterChange],
    position: i32,
) -> Option<&'a str> {
    let state = filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    if state == 0 {
        return None;
    }
    values.get(state - 1).map(|(_, slug)| *slug)
}

fn list_url(path: &str, page: i32) -> Result<Url, SourceError> {
    let raw = if page > 1 {
        format!("{BASE_URL}/{path}page/{page}/")
    } else {
        format!("{BASE_URL}/{path}")
    };
    Url::parse(&raw).map_err(|error| SourceError::Other(format!("invalid url {raw}: {error}")))
}

fn post_item(doc: &Html, label: &str) -> Result<Vec<String>, SourceError> {
    let item_sel = selector("ul.post-itens > li")?;
    let strong_sel = selector("strong")?;
    let anchor_sel = selector("a")?;
    let item = doc.select(&item_sel).find(|item| {
        item.select(&strong_sel)
            .next()
            .map(text)
            .is_some_and(|text| text.starts_with(label))
    });
    let Some(item) = item else {
        return Ok(Vec::new());
    };
    Ok(item.select(&anchor_sel).map(text).collect())
}

fn parse_manga(doc: &Html, base: &str) -> Result<SManga, SourceError> {
    let title = doc
        .select(&selector("h1.post-titulo")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing post title".to_owned()))?;
    let mut genre: Vec<String> = post_item(doc, "Categorias")?;
    genre.extend(post_item(doc, "Tags")?);
    let mut description = MarkdownDescription::default();
    description.description_element(doc.select(&selector(".post-texto > p")?).next(), false);
    description.field_values("Paródia", &post_item(doc, "Paródia")?);
    description.field_values("Cor", &post_item(doc, "Cor")?);
    description.field_values("Tradutor", &post_item(doc, "Tradutor")?);
    Ok(SManga {
        title: Some(text(title)),
        thumbnail_url: doc
            .select(&selector(".post-capa img")?)
            .next()
            .map(|img| abs_url(base, img, "src")),
        genre: if genre.is_empty() {
            None
        } else {
            Some(genre.join(", "))
        },
        genres: genre,
        extra_info: [
            ("Paródia", Some(post_item(doc, "Paródia")?.join(", "))),
            ("Cor", Some(post_item(doc, "Cor")?.join(", "))),
            ("Tradutor", Some(post_item(doc, "Tradutor")?.join(", "))),
        ]
        .into_iter()
        .filter_map(|(label, value)| {
            value
                .filter(|s| !s.trim().is_empty())
                .map(|value| ext_common::api::ExtraInfo {
                    label: label.into(),
                    value,
                })
        })
        .collect(),
        description: description.build(),
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: true,
        ..SManga::default()
    })
}

impl HentaiYaoi {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Hentai Yaoi".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Hentai Yaoi ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, String), SourceError> {
        let response = self.net.send(Request::get(url.clone())).await?.success()?;
        let base = if response.url.is_empty() {
            url
        } else {
            response.url.clone()
        };
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn manga_page(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let host = site_host();
        let mut mangas = Vec::new();
        for anchor in doc.select(&selector(".lista .thumb-conteudo > a[href]")?) {
            let Some(href) = anchor
                .attr("href")
                .map(str::trim)
                .filter(|href| !href.is_empty())
            else {
                continue;
            };
            let resolved = resolve_url(&base, href);
            let (origin, _) = split_origin(&resolved);
            if origin.rsplit("://").next() != Some(host) {
                continue;
            }
            let Some(title) = anchor.select(&selector(".thumb-titulo")?).next() else {
                return Err(SourceError::Other("missing thumb title".to_owned()));
            };
            mangas.push(SManga {
                url: without_domain(&base, anchor, "href"),
                title: Some(text(title)),
                thumbnail_url: anchor
                    .select(&selector("img")?)
                    .next()
                    .map(|img| abs_url(&base, img, "src")),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: doc
                .select(&selector("ul.paginacao li.next")?)
                .next()
                .is_some(),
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

fn chapter_date(doc: &Html) -> Result<i64, SourceError> {
    let value = doc
        .select(&selector("meta[property='article:published_time']")?)
        .next()
        .and_then(|meta| meta.attr("content"));
    Ok(value
        .and_then(|value| DateTime::parse_from_rfc3339(value.trim()).ok())
        .map_or(0, |date| date.timestamp_millis()))
}

#[async_trait]
impl Source for HentaiYaoi {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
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
        self.manga_page(list_url("", page)?.into()).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = if query.trim().is_empty() {
            let category = selected(&CATEGORIES, filters, 1);
            let tag = selected(&TAGS, filters, 2);
            let path = category.map_or_else(String::new, |slug| format!("category/{slug}/"));
            let mut url = list_url(&path, page)?;
            if let Some(tag) = tag {
                url.query_pairs_mut().append_pair("tag", tag);
            }
            url
        } else {
            let mut url = list_url("", page)?;
            url.query_pairs_mut().append_pair("s", query);
            url
        };
        self.manga_page(url.into()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(Self::manga_url(&manga)).await?;
        let mut details = parse_manga(&doc, &base)?;
        details.url.clone_from(&manga.url);
        let chapters = if doc.select(&selector("ul.post-fotos")?).next().is_none() {
            Vec::new()
        } else {
            vec![SChapter {
                url: manga.url.clone(),
                name: "Capítulo único".to_owned(),
                chapter_number: -1.0,
                scanlator: None,
                date_upload: chapter_date(&doc)?,
                memo: Map::new(),
                ..Default::default()
            }]
        };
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
        Ok(doc
            .select(&selector("ul.post-fotos img")?)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, img, "src")),
                music_key: None,
            })
            .collect())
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
    fn list_urls_switch_to_the_page_path_above_the_first() {
        assert_eq!(list_url("", 1).unwrap().as_str(), "https://hentaiyaoi.net/");
        assert_eq!(
            list_url("", 2).unwrap().as_str(),
            "https://hentaiyaoi.net/page/2/"
        );
        assert_eq!(
            list_url("category/hentai/", 3).unwrap().as_str(),
            "https://hentaiyaoi.net/category/hentai/page/3/"
        );
    }

    #[test]
    fn search_urls_carry_the_query() {
        let mut url = list_url("", 1).unwrap();
        url.query_pairs_mut().append_pair("s", "love");
        assert_eq!(url.as_str(), "https://hentaiyaoi.net/?s=love");
    }

    #[test]
    fn filters_join_labels_with_their_slugs() {
        let (labels, urls) = option_pairs(&CATEGORIES);
        assert_eq!(labels.len(), 8);
        assert_eq!(*labels.get(1).unwrap(), "Cartoon Pornô");
        assert_eq!(*urls.get(1).unwrap(), Some("cartoon-porno"));
        assert_eq!(*urls.first().unwrap(), None);
        let (tag_labels, tag_urls) = option_pairs(&TAGS);
        assert_eq!(tag_labels.len(), 42);
        assert_eq!(*tag_urls.get(29).unwrap(), Some("massagem-na-prostata"));
        assert_eq!(*tag_urls.get(30).unwrap(), Some("masturbacao"));
    }

    #[test]
    fn selected_reads_the_change_at_its_position() {
        let changes = vec![FilterChange {
            position: 1,
            select_state: Some(4),
            ..FilterChange::default()
        }];
        assert_eq!(selected(&CATEGORIES, &changes, 1), Some("hentai"));
        assert_eq!(selected(&CATEGORIES, &changes, 2), None);
        assert_eq!(selected(&CATEGORIES, &[], 1), None);
    }
}
