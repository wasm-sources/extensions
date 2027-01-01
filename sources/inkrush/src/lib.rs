#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::Value;
mod filters;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use std::sync::Arc;
use tokio::sync::mpsc::Sender;
use url::Url;

const BASE: &str = "https://inkwelt.xyz";
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
pub struct Inkwell {
    info: SourceInfo,
    net: Net,
}

fn css(s: &str) -> Result<Selector, SourceError> {
    Selector::parse(s).map_err(|e| SourceError::Other(e.to_string()))
}

fn text(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs(base: &Url, el: ElementRef<'_>, key: &str) -> String {
    el.attr(key)
        .filter(|s| !s.is_empty())
        .and_then(|s| base.join(s).ok())
        .map_or_default(Into::into)
}

fn missing() -> SourceError {
    SourceError::Other("Missing Inkwell data".into())
}

fn base_url() -> Result<Url, SourceError> {
    Url::parse(BASE).map_err(|e| SourceError::Other(e.to_string()))
}

fn page_url(kind: &str, id: &str) -> Result<String, SourceError> {
    let mut url = base_url()?;
    url.path_segments_mut()
        .map_err(|()| missing())?
        .extend([kind, id]);
    Ok(url.into())
}

fn payload<'a>(node: &'a Value, keys: [&str; 2]) -> Option<&'a Value> {
    match node {
        Value::Object(map) if keys.iter().all(|key| map.contains_key(*key)) => Some(node),
        Value::Object(map) => map.values().find_map(|v| payload(v, keys)),
        Value::Array(list) => list.iter().find_map(|v| payload(v, keys)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

fn extract<T: serde::de::DeserializeOwned>(doc: &Html, keys: [&str; 2]) -> Result<T, SourceError> {
    let mut stream = String::new();
    for script in doc.select(&css("script")?) {
        let data = script.inner_html();
        if let Some((_, args)) = data.split_once("self.__next_f.push(")
            && let Some(Ok((1, chunk))) = serde_json::Deserializer::from_str(args)
                .into_iter::<(u8, String)>()
                .next()
        {
            stream.push_str(&chunk);
        }
    }
    for row in stream.lines() {
        if let Some((_, json)) = row.split_once(':')
            && let Ok(value) = serde_json::from_str::<Value>(json)
            && let Some(found) = payload(&value, keys)
        {
            return T::deserialize(found).map_err(|e| SourceError::Other(e.to_string()));
        }
    }
    Err(missing())
}

#[derive(Deserialize)]
struct Chapters {
    chapters: Vec<Chapter>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Chapter {
    id: String,
    name: String,
    number: f64,
    scanlator: Option<String>,
    uploaded_at: Option<i64>,
}

#[derive(Deserialize)]
struct Reader {
    pages: Vec<String>,
    title: ReaderTitle,
}

#[derive(Deserialize)]
struct ReaderTitle {
    #[serde(rename = "mangaId")]
    manga_id: String,
}

impl Inkwell {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            net,
            info: SourceInfo {
                id: if lang == "id" {
                    8_936_175_544_393_623_128
                } else {
                    5_752_324_338_174_300_074
                },
                name: "Inkwell".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Inkwell ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }
    async fn doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let r = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(
            &r.text()
                .replace("<noscript>", "<div>")
                .replace("</noscript>", "</div>"),
        );
        let mut base = Url::parse(&r.url).map_err(|e| SourceError::Other(e.to_string()))?;
        if let Some(href) = doc
            .select(&css("base[href]")?)
            .next()
            .and_then(|el| el.attr("href"))
            && let Ok(u) = base.join(href)
        {
            base = u;
        }
        Ok((doc, base))
    }

    async fn list(&self, url: Url, page: Option<i32>) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .doc(url.to_string().replace('+', "%20").replace('*', "%2A"))
            .await?;
        let link = css("h3 a")?;
        let img = css("img")?;
        let mangas = doc
            .select(&css("article.comic-card")?)
            .map(|card| {
                let a = card.select(&link).next().ok_or_else(missing)?;
                let href = base
                    .join(a.attr("href").ok_or_else(missing)?)
                    .map_err(|_error| missing())?;
                Ok(SManga {
                    url: href
                        .path_segments()
                        .and_then(|mut parts| parts.nth(1))
                        .ok_or_else(missing)?
                        .into(),
                    title: Some(text(a)),
                    thumbnail_url: card.select(&img).next().map(|el| abs(&base, el, "src")),
                    ..SManga::default()
                })
            })
            .collect::<Result<_, SourceError>>()?;
        let next = page.map(|p| p.wrapping_add(1).to_string());
        let has_next_page = doc.select(&css("a[href*='page=']")?).any(|a| {
            a.attr("href")
                .and_then(|href| base.join(href).ok())
                .is_some_and(|url| {
                    url.query_pairs()
                        .find(|(key, _)| key == "page")
                        .is_some_and(|(_, value)| Some(value.as_ref()) == next.as_deref())
                })
        });
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn catalog(
        &self,
        page: i32,
        params: &[(&str, String)],
    ) -> Result<MangasPage, SourceError> {
        let mut url = base_url()?;
        url.set_path("search");
        url.query_pairs_mut()
            .append_pair("lang", &self.info.lang)
            .extend_pairs(params.iter().map(|(k, v)| (*k, v)))
            .append_pair("page", &page.to_string());
        self.list(url, Some(page)).await
    }

    async fn author(&self, name: &str) -> Result<MangasPage, SourceError> {
        let mut url = base_url()?;
        url.set_path("author");
        url.query_pairs_mut().append_pair("name", name);
        self.list(url, None).await
    }

    async fn reader(&self, id: &str) -> Result<Reader, SourceError> {
        let (doc, _) = self.doc(page_url("read", id)?).await?;
        extract(&doc, ["pages", "chapter"])
    }

    async fn lookup(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let empty = MangasPage {
            mangas: vec![],
            has_next_page: false,
        };
        if url.host_str() != base_url()?.host_str() {
            return Ok(empty);
        }
        let mut parts = url.path_segments().ok_or_else(missing)?;
        let kind = parts.next();
        if kind == Some("author")
            && let Some((_, name)) = url.query_pairs().find(|(k, _)| k == "name")
        {
            return self.author(&name).await;
        }
        let id = match (kind, parts.next()) {
            (Some("title"), Some(id)) => id.to_owned(),
            (Some("read"), Some(id)) => self.reader(id).await?.title.manga_id,
            _ => return Ok(empty),
        };
        let (doc, base) = self.doc(page_url("title", &id)?).await?;
        Ok(MangasPage {
            mangas: vec![details(&doc, &base, id)?],
            has_next_page: false,
        })
    }

    pub async fn related_manga(&self, manga: &SManga) -> Result<Vec<SManga>, SourceError> {
        #[derive(Deserialize)]
        struct Related {
            items: Vec<Item>,
        }
        #[derive(Deserialize)]
        struct Item {
            id: String,
            title: String,
            #[serde(rename = "coverUrl")]
            cover: Option<String>,
        }
        let base = base_url()?;
        let mut url = base.clone();
        url.path_segments_mut()
            .map_err(|()| missing())?
            .extend(["api", "manga", &manga.url, "related"]);
        let response = self
            .net
            .send(Request::get(url.to_string()).header("Referer", page_url("title", &manga.url)?))
            .await?
            .success()?;
        let related: Related = serde_json::from_slice(&response.body)
            .map_err(|e| SourceError::Other(e.to_string()))?;
        related
            .items
            .into_iter()
            .map(|item| {
                Ok(SManga {
                    url: item.id,
                    title: Some(item.title),
                    thumbnail_url: item
                        .cover
                        .map(|path| base.join(&path).map(Into::into).map_err(|_error| missing()))
                        .transpose()?,
                    ..SManga::default()
                })
            })
            .collect()
    }
}

fn details(doc: &Html, base: &Url, url: String) -> Result<SManga, SourceError> {
    let identity = doc
        .select(&css(".title-identity")?)
        .next()
        .ok_or_else(missing)?;
    let mut author = None;
    let mut artist = None;
    let links = css("a")?;
    for credit in doc.select(&css(".title-details dl > div")?) {
        let label = text(credit.select(&css("dt")?).next().ok_or_else(missing)?);
        let dd = credit.select(&css("dd")?).next().ok_or_else(missing)?;
        let names = dd.select(&links).map(text).collect::<Vec<_>>();
        let value = if names.is_empty() {
            text(dd)
        } else {
            names.join(", ")
        };
        if label.starts_with("Author") {
            author.get_or_insert(value);
        } else if label.starts_with("Art") {
            artist.get_or_insert(value);
        }
    }
    let mut status = None;
    let mut badges = vec![];
    for span in identity.select(&css("span")?) {
        let own = span
            .children()
            .filter_map(|n| n.value().as_text())
            .map(|s| &**s)
            .collect::<String>();
        if own.contains('●') {
            status.get_or_insert_with(|| {
                match own
                    .trim()
                    .split_once("● ")
                    .map(|(_, s)| s.to_ascii_lowercase())
                    .as_deref()
                {
                    Some("ongoing") => 1,
                    Some("completed") => 2,
                    Some("on hiatus") => 6,
                    Some("cancelled") => 5,
                    _ => 0,
                }
            });
        } else {
            badges.push(text(span));
        }
    }
    let genres = badges
        .into_iter()
        .nth(1)
        .into_iter()
        .chain(
            doc.select(&css(".title-details ul[aria-label=Genres] li")?)
                .map(text),
        )
        .collect::<Vec<_>>();
    let mut md = MarkdownDescription::default();
    if let Some(p) = doc.select(&css(".title-details details p")?).next() {
        md.description_html(&p.inner_html(), base.as_str(), true);
    }
    Ok(SManga {
        url,
        title: Some(text(
            identity.select(&css("h1")?).next().ok_or_else(missing)?,
        )),
        thumbnail_url: doc
            .select(&css(".title-overview img")?)
            .next()
            .map(|el| abs(base, el, "src")),
        author,
        artist,
        status: status.unwrap_or_default(),
        description: md.build(),
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        genres,
        initialized: true,
        ..SManga::default()
    })
}
#[async_trait]
impl Source for Inkwell {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::list())
    }
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.catalog(page, &[]).await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.catalog(page, &[("sort", "latest".into())]).await
    }
    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let query = query.trim();
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return self.lookup(&url).await;
        }
        if let Some(name) = filters::input(filters, 5).filter(|s| !s.is_empty()) {
            return self.author(name).await;
        }
        self.catalog(page, &filters::params(query, filters)).await
    }
    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.doc(page_url("title", &manga.url)?).await?;
        let list: Chapters = extract(&doc, ["chapters", "title"])?;
        let chapters = list
            .chapters
            .into_iter()
            .map(|c| SChapter {
                url: c.id,
                name: c.name,
                number: Some(ext_common::metadata::chapter_number_string(c.number)),
                scanlators: c.scanlator.iter().cloned().collect(),
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_possible_truncation,
                    reason = "The legacy chapter number is f32"
                )]
                chapter_number: c.number as f32,
                scanlator: c.scanlator,
                date_upload: c.uploaded_at.unwrap_or_default(),
                ..SChapter::default()
            })
            .collect();
        Ok(MangaUpdate {
            manga: details(&doc, &base, manga.url)?,
            chapters,
            related: None,
        })
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let base = base_url()?;
        (0..)
            .zip(self.reader(&chapter.url).await?.pages)
            .map(|(index, path)| {
                Ok(Page {
                    index,
                    url: String::new(),
                    image_url: Some(base.join(&path).map_err(|_error| missing())?.into()),
                    music_key: None,
                })
            })
            .collect()
    }
    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|m| page_url("title", &m.url)).transpose()?,
            chapters
                .iter()
                .map(|c| page_url("read", &c.url).map(Some))
                .collect::<Result<_, _>>()?,
        ))
    }
    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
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
