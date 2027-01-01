mod dto;
mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

use crate::dto::SchemaGraphDto;
use crate::html::{
    abs_url, doc_base_url, image_url, joined_text, jsoup_text, selector, slug, text_or_null,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://instahentai.com";
const SOURCE_ID: i64 = 7_005_133_773_025_256_564;

const CATEGORIES: &[(&str, &str)] = &[
    ("Todas", ""),
    ("Pornhwa", "pornhwa"),
    ("Doujinshi", "doujinshi"),
    ("H-Manga", "h-manga"),
    ("HQ", "hq"),
    ("Manhua", "manhua"),
];
const STATUSES: &[(&str, &str)] = &[("Todos", ""), ("Ativo", "ativo"), ("Completo", "completo")];
const COLORS: &[(&str, &str)] = &[
    ("Todas", ""),
    ("Colorido", "colorido"),
    ("Preto e branco", "preto-e-branco"),
];

pub struct Instahentai {
    info: SourceInfo,
    net: Net,
    reader_token: Mutex<Option<String>>,
}

fn select_filter(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

#[must_use]
pub fn filter_list() -> Vec<Filter> {
    vec![
        select_filter("Categoria", CATEGORIES),
        select_filter("Status", STATUSES),
        select_filter("Cor", COLORS),
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Toque em 'Redefinir' para carregar os filtros".to_owned(),
        },
    ]
}

fn selected<'a>(options: &'a [(&str, &'a str)], state: Option<i32>) -> Option<&'a str> {
    let state = usize::try_from(state?).ok()?;
    options
        .get(state)
        .map(|(_, value)| *value)
        .filter(|value| !value.is_empty())
}

fn search_url(page: i32, query: &str, changes: &[FilterChange]) -> String {
    let mut category = None;
    let mut status = None;
    let mut color = None;
    for change in changes {
        match change.position {
            0 => category = selected(CATEGORIES, change.select_state),
            1 => status = selected(STATUSES, change.select_state),
            2 => color = selected(COLORS, change.select_state),
            _ => {}
        }
    }
    let mut pairs = vec![("s".to_owned(), query.to_owned())];
    if let Some(category) = category {
        pairs.push(("category_name".to_owned(), category.to_owned()));
    }
    if let Some(status) = status {
        pairs.push(("status".to_owned(), status.to_owned()));
    }
    if let Some(color) = color {
        pairs.push(("cor".to_owned(), color.to_owned()));
    }
    let query = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(
            pairs
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_str())),
        )
        .finish();
    if page > 1 {
        format!("{BASE_URL}/page/{page}/?{query}")
    } else {
        format!("{BASE_URL}/?{query}")
    }
}

fn listing_url(path: &str, page: i32) -> String {
    if page > 1 {
        format!("{BASE_URL}/{path}/page/{page}/")
    } else {
        format!("{BASE_URL}/{path}/")
    }
}

fn has_series_link(card: ElementRef<'_>, series: &scraper::Selector) -> bool {
    card.select(series).next().is_some()
}

fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cards = selector("article.card_item")?;
    let series = selector("a[href*='/serie/']")?;
    let titles = selector(".serie_title a")?;
    let pictures = selector(".picture img")?;
    let next = selector(".pagination > a:last-child:not([href='#'])")?;
    let mut mangas = Vec::new();
    for card in doc
        .select(&cards)
        .filter(|card| has_series_link(*card, &series))
    {
        let link = card
            .select(&titles)
            .next()
            .ok_or_else(|| SourceError::Other("missing series link".to_owned()))?;
        mangas.push(SManga {
            url: slug(base, link),
            title: Some(jsoup_text(link)),
            thumbnail_url: card
                .select(&pictures)
                .next()
                .and_then(|picture| image_url(base, picture)),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next).next().is_some(),
    })
}

fn parse_details(doc: &Html, base: &Url, manga_slug: String) -> Result<SManga, SourceError> {
    let info = doc
        .select(&selector(".data_main")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing details".to_owned()))?;
    let title = info
        .select(&selector("h1.titulo_serie")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let author = joined_text(info.select(&selector("a[href*='/autor/']")?));
    let artist = joined_text(info.select(&selector("a[href*='/arte/']")?));
    let genre =
        joined_text(info.select(&selector("a[href*='/categoria/'], a[href*='/generos/']")?));
    Ok(SManga {
        url: manga_slug,
        title: Some(jsoup_text(title)),
        author: if author.is_empty() {
            None
        } else {
            Some(author)
        },
        artist: if artist.is_empty() {
            None
        } else {
            Some(artist)
        },
        genre: if genre.is_empty() { None } else { Some(genre) },
        description: info
            .select(&selector("#textDiv")?)
            .next()
            .and_then(text_or_null),
        thumbnail_url: doc
            .select(&selector(".sheader_content .poster img")?)
            .next()
            .and_then(|poster| image_url(base, poster)),
        ..SManga::default()
    })
}

fn parse_instant(text: Option<&str>) -> i64 {
    text.and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
        .map_or(0, |date| date.timestamp_millis())
}

fn updated_at(doc: &Html) -> Result<Option<String>, SourceError> {
    let Some(script) = doc.select(&selector("script.yoast-schema-graph")?).next() else {
        return Ok(None);
    };
    let data: String = script.text().collect();
    let Ok(graph) = serde_json::from_str::<SchemaGraphDto>(&data) else {
        return Ok(None);
    };
    Ok(graph
        .graph
        .into_iter()
        .find(|node| node.node_type == "WebPage")
        .and_then(|node| node.date_modified))
}

fn chapter_list(
    doc: &Html,
    base: &Url,
    title: &str,
    updated: Option<&str>,
) -> Result<Vec<SChapter>, SourceError> {
    let links = selector("#section_cap a")?;
    let prefix = format!("{title} - ");
    let mut chapters: Vec<SChapter> = doc
        .select(&links)
        .map(|link| SChapter {
            url: slug(base, link),
            name: jsoup_text(link)
                .strip_prefix(&prefix)
                .map_or_else(|| jsoup_text(link), str::to_owned),
            ..SChapter::default()
        })
        .collect();
    chapters.reverse();
    if let Some(first) = chapters.first_mut() {
        first.date_upload = parse_instant(updated);
    }
    Ok(chapters)
}

impl Instahentai {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Instahentai".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Instahentai ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            reader_token: Mutex::new(None),
        }
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url, Response), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base, response))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/serie/{}/", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/ler/{}/", chapter.url)
    }

    fn token(&self) -> Option<String> {
        self.reader_token
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
    }

    fn store_token(&self, token: Option<String>) {
        if let Ok(mut guard) = self.reader_token.lock() {
            *guard = token;
        }
    }

    async fn reader_page(
        &self,
        chapter: &SChapter,
        token: Option<&str>,
    ) -> Result<Html, SourceError> {
        let url = match token {
            Some(token) => format!("{}?token={token}", Self::chapter_url(chapter)),
            None => Self::chapter_url(chapter),
        };
        let (doc, _, _) = self.get_document(url).await?;
        Ok(doc)
    }
}

#[async_trait]
impl Source for Instahentai {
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
        let (doc, base, _) = self.get_document(listing_url("melhores", page)).await?;
        parse_manga_list(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base, _) = self.get_document(listing_url("novos-hentai", page)).await?;
        parse_manga_list(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let (doc, base, _) = self.get_document(search_url(page, query, filters)).await?;
        parse_manga_list(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base, _) = self.get_document(Self::manga_url(&manga)).await?;
        let updated = updated_at(&doc)?;
        let mut details = parse_details(&doc, &base, manga.url.clone())?;
        details.initialized = true;
        let chapters = chapter_list(
            &doc,
            &base,
            &details.title.clone().unwrap_or_default(),
            updated.as_deref(),
        )?;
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
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        enum Reader {
            Pages(Vec<Page>),
            Token(String),
        }
        let state = {
            let first = self.reader_page(chapter, self.token().as_deref()).await?;
            if first.select(&selector("#Imagens")?).next().is_some() {
                Reader::Pages(pages_from(&first)?)
            } else {
                let base =
                    Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
                let ad = first
                    .select(&selector("a[href*='?a='][href*=token]")?)
                    .next()
                    .map_or_default(|link| abs_url(&base, link, "href"));
                let token = reader_token_from(&ad)
                    .ok_or_else(|| SourceError::Other("Reader token not found".to_owned()))?;
                Reader::Token(token)
            }
        };
        match state {
            Reader::Pages(pages) => Ok(pages),
            Reader::Token(token) => {
                self.store_token(Some(token.clone()));
                let document = self.reader_page(chapter, Some(&token)).await?;
                pages_from(&document)
            }
        }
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
            .send(Request::get(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }
}

fn pages_from(document: &Html) -> Result<Vec<Page>, SourceError> {
    let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(document
        .select(&selector("#Imagens img[data-src]")?)
        .enumerate()
        .map(|(index, image)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_url(&base, image, "data-src")),
            music_key: None,
        })
        .collect())
}

fn reader_token_from(ad_url: &str) -> Option<String> {
    let ad = Url::parse(ad_url).ok()?;
    let a = ad
        .query_pairs()
        .find(|(key, _)| key == "a")
        .map(|(_, value)| value.into_owned())?;
    let base = Url::parse(BASE_URL).ok()?;
    let resolved = base.join(&a).ok()?;
    resolved
        .query_pairs()
        .find(|(key, _)| key == "token")
        .map(|(_, value)| value.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_urls_follow_the_page_layout() {
        assert_eq!(
            search_url(1, "love", &[]),
            "https://instahentai.com/?s=love"
        );
        assert_eq!(
            search_url(2, "love", &[]),
            "https://instahentai.com/page/2/?s=love"
        );
        assert_eq!(
            search_url(
                1,
                "",
                &[FilterChange {
                    position: 0,
                    select_state: Some(4),
                    ..FilterChange::default()
                }]
            ),
            "https://instahentai.com/?s=&category_name=hq"
        );
    }

    #[test]
    fn listing_urls_keep_the_trailing_slash() {
        assert_eq!(
            listing_url("melhores", 1),
            "https://instahentai.com/melhores/"
        );
        assert_eq!(
            listing_url("melhores", 2),
            "https://instahentai.com/melhores/page/2/"
        );
    }

    #[test]
    fn reader_token_comes_from_the_ad_link() {
        assert_eq!(
            reader_token_from(
                "https://colchoesmarta.com/jump/x?a=ler-secret-class-capitulo-325-5/%3Ftoken%3D471557&u=x"
            ),
            Some("471557".to_owned())
        );
        assert_eq!(reader_token_from("https://example.org/"), None);
    }
}
