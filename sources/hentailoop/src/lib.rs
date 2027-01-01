mod dto;
mod filters;
mod html;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use scraper::Element as _;
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

use crate::dto::{AdvancedSearchResponse, Data, QuerySearchResponse, SchemaGraph};
use crate::filters::FilterState;
use crate::html::{abs_url, base_url, img_attr, jsoup_text, own_text, parse_html, selector};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 3_077_154_580_363_219_152;
const BASE_URL: &str = "https://hentailoop.com";
const AJAX_PATH: &str = "wp-admin/admin-ajax.php";

pub struct HentaiLoop {
    info: SourceInfo,
    net: Net,
}

impl HentaiLoop {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "HentaiLoop".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("HentaiLoop ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn xhr(request: Request) -> Request {
        request.header("X-Requested-With", "XMLHttpRequest")
    }

    fn form_request(pairs: &[(&str, &str)]) -> Request {
        let body: String = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs)
            .finish();
        Self::xhr(Request::post(
            format!("{BASE_URL}/{AJAX_PATH}"),
            body.into_bytes(),
        ))
    }

    async fn get_document(&self, url: Url) -> Result<(Html, Url, Response), SourceError> {
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let document = parse_html(&response);
        let base = base_url(&response)?;
        Ok((document, base, response))
    }

    async fn get_manga_list(
        &self,
        directory: &str,
        slug: Option<&str>,
        sort: &str,
        page: i32,
    ) -> Result<MangasPage, SourceError> {
        let mut url =
            Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?;
            segments.push(directory);
            if let Some(slug) = slug {
                segments.push(slug);
            }
            if page > 1 {
                segments.push("page").push(&page.to_string());
            }
            segments.push("");
        }
        url.query_pairs_mut().append_pair("sortmanga", sort);
        let (document, base, _) = self.get_document(url).await?;
        parse_manga_list(&document, &base)
    }

    async fn quick_search(&self, query: &str) -> Result<MangasPage, SourceError> {
        let request = Self::form_request(&[
            ("action", "nativeSearch"),
            ("subAction", "search"),
            ("query", query.trim()),
        ]);
        let response = self.net.send(request).await?.success()?;
        let data: Data<QuerySearchResponse> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mut mangas = Vec::with_capacity(data.data.posts.len());
        for post in data.data.posts {
            let Some(slug) = link_slug(&post.link) else {
                continue;
            };
            mangas.push(SManga {
                url: slug,
                title: Some(post.title),
                thumbnail_url: Some(post.thumb),
                update_strategy: UpdateStrategy::AlwaysUpdate,
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn advanced_search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let data = filters::load()?;
        let state = FilterState::new(&data, changes);
        let request = state.search_request(query)?;
        let offset = ((page - 1) * 10).to_string();
        let post = Self::form_request(&[
            ("action", "advanced_search"),
            ("subAction", "search_query"),
            ("request", &request),
            ("offset", &offset),
        ]);
        let response = self.net.send(post).await?.success()?;
        let data: Data<AdvancedSearchResponse> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        if !data.success
            && data
                .data
                .message
                .as_deref()
                .is_some_and(|message| message.to_lowercase().contains("captcha"))
        {
            return Err(SourceError::Other(
                "Captcha Required! Open advanced search in WebView and solve the captcha"
                    .to_owned(),
            ));
        }
        let mut mangas = Vec::with_capacity(data.data.posts.len());
        for fragment in &data.data.posts {
            let document = Html::parse_fragment(fragment);
            if let Some(manga) = parse_card(&document.root_element(), BASE_URL)? {
                mangas.push(manga);
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: data.data.more,
        })
    }

    async fn fetch_details(&self, manga: &SManga) -> Result<(SManga, SChapter), SourceError> {
        let url = Self::manga_url(manga)?;
        let (document, base, _) = self.get_document(url).await?;
        let title = document
            .select(&selector(".manga-title")?)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let artist = link_texts(&document, ".manga-term-content a[href*='/artists/']")?;
        let thumbnail_url = document
            .select(&selector(".manga-thumb img")?)
            .next()
            .and_then(|image| img_attr(&base, image));
        let description = details_description(&document)?;
        let genre = genre(&document)?;
        let updated = SManga {
            title: Some(title),
            author: Some(artist.clone()),
            artist: Some(artist),
            status: 2,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            thumbnail_url,
            description: Some(description),
            alt_titles: text_of(&document, ".manga-subtitle")?.into_iter().collect(),
            language: ext_common::metadata::to_manga_language(
                document
                    .select(&selector(".manga-term-content a[href*='/languages/']")?)
                    .filter_map(|el| language_tag(&jsoup_text(el))),
            ),
            stats: ext_common::api::MangaStats {
                views: text_of(&document, ".pre-meta .manga-views")?
                    .as_deref()
                    .and_then(parse_count),
                likes: text_of(&document, ".rating-buttons span#dislikes")?
                    .and_then(|s| s.parse().ok()),
                followers: None,
            },
            extra_info: extra_info(&document)?,
            genres: genre
                .split(", ")
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .collect(),
            genre: Some(genre),
            ..manga.clone()
        };
        let date = published_date(&document)?;
        let chapter = SChapter {
            url: manga.url.clone(),
            name: "Chapter".to_owned(),
            date_upload: date,
            ..SChapter::default()
        };
        Ok((updated, chapter))
    }

    fn manga_url(manga: &SManga) -> Result<Url, SourceError> {
        let mut url =
            Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?;
            segments.push("manga").push(&manga.url).push("");
        }
        Ok(url)
    }

    fn chapter_url(chapter: &SChapter) -> Result<Url, SourceError> {
        let mut url =
            Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?;
            segments
                .push("manga")
                .push(&chapter.url)
                .push("read")
                .push("");
        }
        Ok(url)
    }
}

fn parse_manga_list(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let mut mangas = Vec::new();
    for anchor in document.select(&selector("div.manga-card a")?) {
        let Some(slug) = abs_url(base, anchor, "href").as_deref().and_then(link_slug) else {
            continue;
        };
        let Some(title) = anchor
            .select(&selector(".title")?)
            .next()
            .map(own_text)
            .filter(|title| !title.is_empty())
        else {
            return Err(SourceError::Other("missing manga title".to_owned()));
        };
        let thumbnail_url = anchor
            .select(&selector("img.attachment-manga_thumb")?)
            .next()
            .and_then(|image| img_attr(base, image));
        mangas.push(SManga {
            url: slug,
            title: Some(title),
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        });
    }
    let has_next_page = document
        .select(&selector("nav.navigation a.next")?)
        .next()
        .is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn parse_card(
    root: &scraper::ElementRef<'_>,
    base_url: &str,
) -> Result<Option<SManga>, SourceError> {
    let base = Url::parse(base_url).map_err(|error| SourceError::Other(error.to_string()))?;
    let Some(anchor) = root.select(&selector("a[href*='/manga/']")?).next() else {
        return Ok(None);
    };
    let Some(slug) = abs_url(&base, anchor, "href")
        .as_deref()
        .and_then(link_slug)
    else {
        return Ok(None);
    };
    let Some(title) = root
        .select(&selector(".title")?)
        .next()
        .map(own_text)
        .filter(|title| !title.is_empty())
    else {
        return Ok(None);
    };
    let thumbnail_url = root
        .select(&selector(".thumb img")?)
        .next()
        .and_then(|image| img_attr(&base, image));
    Ok(Some(SManga {
        url: slug,
        title: Some(title),
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        ..SManga::default()
    }))
}

fn link_slug(link: &str) -> Option<String> {
    let url = Url::parse(link).ok()?;
    url.path_segments()
        .and_then(|mut segments| segments.nth(1))
        .map(|segment| {
            percent_encoding::percent_decode_str(segment)
                .decode_utf8_lossy()
                .into_owned()
        })
}

fn link_texts(document: &Html, css: &str) -> Result<String, SourceError> {
    let texts: Vec<String> = document.select(&selector(css)?).map(jsoup_text).collect();
    Ok(texts.join(", "))
}

fn text_of(document: &Html, css: &str) -> Result<Option<String>, SourceError> {
    Ok(document.select(&selector(css)?).next().map(jsoup_text))
}

fn details_description(document: &Html) -> Result<String, SourceError> {
    let mut description = String::new();
    if let Some(subtitle) = text_of(document, ".manga-subtitle")? {
        description.push_str("Alternative Name: ");
        description.push_str(&subtitle);
        description.push('\n');
    }
    for css in [
        ".pre-meta .counter",
        ".pre-meta .manga-views",
        ".pre-meta .manga-updated",
    ] {
        if let Some(text) = text_of(document, css)? {
            description.push_str(&text);
            description.push('\n');
        }
    }
    if let Some(text) = text_of(document, ".rating-buttons span#likes")? {
        description.push_str("Dislikes: ");
        description.push_str(&text);
        description.push('\n');
    }
    if let Some(text) = text_of(document, ".rating-buttons span#dislikes")? {
        description.push_str("Likes: ");
        description.push_str(&text);
        description.push('\n');
    }
    for content in document.select(&selector(".manga-term-content")?) {
        let tagged = content.children().any(|child| match child.value() {
            scraper::Node::Element(element) => {
                element.name() == "a"
                    && element
                        .attr("href")
                        .is_some_and(|href| href.contains("/tag"))
            }
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Text(_)
            | scraper::Node::ProcessingInstruction(_) => false,
        });
        if tagged {
            continue;
        }
        let Some(name) = content
            .prev_sibling_element()
            .filter(|sibling| {
                sibling
                    .value()
                    .classes()
                    .any(|class| class == "manga-term-name")
            })
            .map(jsoup_text)
        else {
            continue;
        };
        let Some(value) = content.select(&selector("a")?).next().map(jsoup_text) else {
            continue;
        };
        description.push_str(&name);
        description.push_str(": ");
        description.push_str(&value);
        description.push('\n');
    }
    Ok(description)
}

fn genre(document: &Html) -> Result<String, SourceError> {
    let mut genres = Vec::new();
    for css in [
        ".manga-term-content a[href*='/genres/']",
        ".manga-term-content a[href*='/languages/']",
        ".manga-term-content a[href*='/tag/']",
    ] {
        for element in document.select(&selector(css)?) {
            genres.push(jsoup_text(element));
        }
    }
    Ok(genres.join(", "))
}

fn published_date(document: &Html) -> Result<i64, SourceError> {
    let Some(script) = document
        .select(&selector(
            ".yoast-schema-graph[type='application/ld+json']",
        )?)
        .next()
    else {
        return Ok(0);
    };
    let data: String = script.text().collect();
    let Ok(schema) = serde_json::from_str::<SchemaGraph>(&data) else {
        return Ok(0);
    };
    let Some(published) = schema
        .graph
        .iter()
        .find_map(|item| item.date_published.as_deref())
    else {
        return Ok(0);
    };
    Ok(DateTime::parse_from_rfc3339(published).map_or(0, |date| date.timestamp_millis()))
}

fn image_pages(document: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    Ok(document
        .select(&selector(".gallery-item > dt > img")?)
        .enumerate()
        .map(|(index, image)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: img_attr(base, image),
            music_key: None,
        })
        .collect())
}

#[async_trait]
impl Source for HentaiLoop {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::load()?.build())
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
        self.get_manga_list("manga", None, "views", page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_manga_list("manga", None, "date", page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let data = filters::load()?;
        let state = FilterState::new(&data, changes);
        let active = state.active_filter()?;
        match active {
            None => self.advanced_search(page, query, changes).await,
            Some((directory, slug)) => {
                if query.trim().is_empty() {
                    self.get_manga_list(&directory, slug.as_deref(), state.sort(), page)
                        .await
                } else if slug.is_none() {
                    self.quick_search(query).await
                } else {
                    self.advanced_search(page, query, changes).await
                }
            }
        }
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (mut updated, chapter) = self.fetch_details(&manga).await?;
        updated.initialized = true;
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
        let manga_url = manga.map(Self::manga_url).transpose()?;
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            chapter_urls.push(Some(Self::chapter_url(chapter)?.to_string()));
        }
        Ok((manga_url.map(|url| url.to_string()), chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base, _) = self.get_document(Self::chapter_url(chapter)?).await?;
        image_pages(&document, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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

fn parse_count(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let raw = &text[start..];
    let end = raw
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, ',' | '.'))
        .unwrap_or(raw.len());
    let (digits, suffix) = raw.split_at(end);
    let suffix = suffix
        .trim_start()
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .next()?;
    let scale = match suffix.to_ascii_uppercase().as_str() {
        "K" => 1000.0,
        "M" => 1_000_000.0,
        "B" => 1_000_000_000.0,
        _ => return digits.replace([',', '.'], "").parse().ok(),
    };
    let value = digits.replace(',', ".").parse::<f64>().ok()? * scale;
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "Round a scaled site count to the nearest integer"
    )]
    Some(value.round() as i64)
}

fn language_tag(name: &str) -> Option<&'static str> {
    include_str!("languages.txt")
        .lines()
        .filter_map(|line| line.split_once('='))
        .find_map(|(label, code)| label.eq_ignore_ascii_case(name.trim()).then_some(code))
}
fn extra_info(doc: &Html) -> Result<Vec<ext_common::api::ExtraInfo>, SourceError> {
    use ext_common::api::ExtraInfo;
    let mut result = Vec::new();
    for el in doc.select(&selector(".pre-meta .counter, .pre-meta .manga-updated")?) {
        let text = jsoup_text(el);
        let (label, value) = text.split_once(':').unwrap_or((&text, &text));
        result.push(ExtraInfo {
            label: label.trim().into(),
            value: value.trim().into(),
        });
    }
    if let Some(value) = text_of(doc, ".rating-buttons span#likes")? {
        result.push(ExtraInfo {
            label: "Dislikes".into(),
            value,
        });
    }
    let link = selector("a")?;
    let exclude = selector(":scope > a[href*='/tag'],:scope > a[href*='/genres/']")?;
    for el in doc.select(&selector(".manga-term-content")?) {
        if el.select(&exclude).next().is_some() {
            continue;
        }
        let Some(label) = el
            .prev_sibling_element()
            .filter(|v| v.value().classes().any(|c| c == "manga-term-name"))
        else {
            continue;
        };
        if let Some(a) = el
            .select(&link)
            .next()
            .filter(|a| !a.attr("href").unwrap_or_default().contains("/languages/"))
        {
            result.push(ExtraInfo {
                label: jsoup_text(label),
                value: jsoup_text(a),
            });
        }
    }
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::link_slug;

    #[test]
    fn manga_links_take_the_second_path_segment() {
        assert_eq!(
            link_slug("https://hentailoop.com/manga/knock-up-game/").as_deref(),
            Some("knock-up-game")
        );
        assert_eq!(link_slug("not a url"), None);
    }
}
