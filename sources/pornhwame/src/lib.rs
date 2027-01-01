mod html;
mod markdown;

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, doc_base_url, jsoup_text, own_text, selector};
use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://pornhwa.me";
const SOURCE_ID: i64 = 4_964_211_766_486_203_362;
const LISTING_POSITION: i32 = 1;
const LISTINGS: &[(&str, &str)] = &[
    ("Popular", "trending"),
    ("Latest update", "latest-update"),
    ("Just added", "new-collections"),
    ("All comics (A-Z)", "lists"),
];
const CHAPTER_KEYS: [&str; 3] = ["id", "chapter", "created_at"];

#[derive(Deserialize)]
struct QwikState {
    objs: Vec<Value>,
}

#[derive(Deserialize)]
struct SeriesLd {
    #[serde(default)]
    description: Option<String>,
}

pub struct PornhwaMe {
    info: SourceInfo,
    net: Net,
}

fn failure(message: &str) -> SourceError {
    SourceError::Other(message.to_owned())
}

fn listing_url(path: &str, page: i32) -> Result<String, SourceError> {
    let mut url = Url::parse(BASE_URL).map_err(|error| failure(&error.to_string()))?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|()| failure("invalid base url"))?;
        segments.push(path);
        if page > 1 {
            segments.push(&page.to_string());
        }
        segments.push("");
    }
    Ok(url.into())
}

fn search_url(query: &str) -> Result<String, SourceError> {
    let mut url = Url::parse(BASE_URL).map_err(|error| failure(&error.to_string()))?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|()| failure("invalid base url"))?;
        segments.push("search");
        segments.push(query.trim());
        segments.push("");
    }
    Ok(url.into())
}

fn strip_domain(url: &str) -> Result<String, SourceError> {
    let parsed = Url::parse(url).map_err(|error| failure(&error.to_string()))?;
    let mut out = parsed.path().to_owned();
    if let Some(query) = parsed.query() {
        out.push('?');
        out.push_str(query);
    }
    Ok(out)
}

fn original_image(url: &str) -> Result<String, SourceError> {
    let parsed = Url::parse(url).map_err(|error| failure(&error.to_string()))?;
    if parsed
        .host_str()
        .is_some_and(|host| host.ends_with(".wp.com"))
    {
        let path = parsed
            .path()
            .strip_prefix('/')
            .unwrap_or_else(|| parsed.path());
        Ok(format!("https://{path}"))
    } else {
        Ok(url.to_owned())
    }
}

fn remove_surrounding(value: &str, prefix: char, suffix: char) -> String {
    let trimmed = value.trim();
    if trimmed.len() > 2 && trimmed.starts_with(prefix) && trimmed.ends_with(suffix) {
        trimmed[1..trimmed.len() - 1].to_owned()
    } else {
        value.to_owned()
    }
}

fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cards = selector("#komikbaru [itemtype$=\"ComicSeries\"]")?;
    let links = selector("a[itemprop=\"url\"][title]")?;
    let names = selector("[itemprop=\"name\"]")?;
    let images = selector("img")?;
    let next_page = selector("link[rel=\"next\"]")?;
    let mut mangas = Vec::new();
    for card in doc.select(&cards) {
        let link = card
            .select(&links)
            .next()
            .ok_or_else(|| failure("missing manga link"))?;
        let url = strip_domain(&abs_url(base, link, "href"))?;
        let Some(title) = link
            .select(&names)
            .next()
            .map(jsoup_text)
            .filter(|title| !title.is_empty())
        else {
            continue;
        };
        let thumbnail = match card.select(&images).next() {
            Some(image) => Some(original_image(&abs_url(base, image, "src"))?),
            None => None,
        };
        mangas.push(SManga {
            url,
            title: Some(title),
            thumbnail_url: thumbnail,
            ..SManga::default()
        });
    }
    let has_next_page = !mangas.is_empty() && doc.select(&next_page).next().is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn info(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let spans = selector("span")?;
    let wanted = label.to_lowercase();
    for span in doc.select(&spans) {
        let marker = span.children().filter_map(ElementRef::wrap).find(|child| {
            child.value().name() == "b" && own_text(*child).to_lowercase().contains(&wanted)
        });
        let Some(marker) = marker else {
            continue;
        };
        let text = jsoup_text(span);
        let prefix = jsoup_text(marker);
        let rest = text.strip_prefix(&prefix).unwrap_or(&text).trim();
        if rest.is_empty() || rest == "-" {
            return Ok(None);
        }
        return Ok(Some(rest.to_owned()));
    }
    Ok(None)
}

fn synopsis(doc: &Html) -> Result<Option<String>, SourceError> {
    let scripts = selector("script[type=\"application/ld+json\"]")?;
    for script in doc.select(&scripts) {
        let data = script.text().collect::<String>();
        let dto: SeriesLd =
            serde_json::from_str(&data).map_err(|error| failure(&error.to_string()))?;
        if dto.description.is_some() {
            return Ok(dto.description);
        }
    }
    Ok(None)
}

fn genre(doc: &Html) -> Result<Option<String>, SourceError> {
    let links = selector("article a[href^=\"/genre/\"]")?;
    let mut values: Vec<String> = doc.select(&links).map(jsoup_text).collect();
    if let Some(kind) = info(doc, "Type")? {
        values.push(kind);
    }
    let mut seen: Vec<String> = Vec::new();
    for value in values {
        if !seen.contains(&value) {
            seen.push(value);
        }
    }
    let joined = seen.join(", ");
    Ok((!joined.is_empty()).then_some(joined))
}

fn parse_details(doc: &Html, base: &Url, url: &str) -> Result<SManga, SourceError> {
    let heading = doc
        .select(&selector("article h1")?)
        .next()
        .ok_or_else(|| failure("null"))?;
    let title = jsoup_text(heading);
    let alt_title = info(doc, "Alternative Title")?
        .map(|value| remove_surrounding(&value, '(', ')'))
        .filter(|value| !value.to_lowercase().contains(&title.to_lowercase()));
    let description = MarkdownDescription::builder()
        .description_text(synopsis(doc)?.as_deref())
        .alt_titles(alt_title.iter().map(String::as_str))
        .build();
    let status = match info(doc, "Status")?.as_deref() {
        Some("on-going") => 1,
        Some("completed") => 2,
        _ => 0,
    };
    Ok(SManga {
        url: url.to_owned(),
        title: (!title.is_empty()).then_some(title),
        thumbnail_url: doc
            .select(&selector("[itemprop=\"image\"] img")?)
            .next()
            .map(|image| abs_url(base, image, "src")),
        author: info(doc, "Author")?,
        artist: info(doc, "Artist")?,
        alt_titles: alt_title.into_iter().collect(),
        genre: genre(doc)?,
        description,
        status,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        ..SManga::default()
    })
}

fn primitive_text(value: &Value) -> Result<String, SourceError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) => Ok(number.to_string()),
        Value::Bool(flag) => Ok(flag.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => {
            Err(failure("expected a JSON primitive"))
        }
    }
}

fn object_string(
    objs: &[Value],
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<String, SourceError> {
    let raw = map
        .get(key)
        .ok_or_else(|| failure("missing chapter field"))?;
    let raw = primitive_text(raw)?;
    let index = i64::from_str_radix(&raw, 36).map_err(|error| failure(&error.to_string()))?;
    let index = usize::try_from(index).map_err(|_error| failure("bad chapter index"))?;
    let value = objs
        .get(index)
        .ok_or_else(|| failure("missing chapter value"))?;
    primitive_text(value)
}

fn is_iso_control(character: char) -> bool {
    character <= '\u{1f}' || ('\u{7f}'..='\u{9f}').contains(&character)
}

fn parse_instant(text: &str) -> i64 {
    let text = text.trim_start_matches(is_iso_control);
    chrono::DateTime::parse_from_rfc3339(text).map_or(0, |date| date.timestamp_millis())
}

fn chapter_dates(doc: &Html) -> Result<HashMap<String, i64>, SourceError> {
    let scripts = selector("script[type=\"qwik/json\"]")?;
    let Some(script) = doc.select(&scripts).next() else {
        return Ok(HashMap::new());
    };
    let data = script.text().collect::<String>();
    let state: QwikState =
        serde_json::from_str(&data).map_err(|error| failure(&error.to_string()))?;
    let mut dates = HashMap::new();
    for object in &state.objs {
        let Value::Object(map) = object else {
            continue;
        };
        if map.len() != CHAPTER_KEYS.len() || !CHAPTER_KEYS.iter().all(|key| map.contains_key(*key))
        {
            continue;
        }
        let chapter = object_string(&state.objs, map, "chapter")?;
        let created = object_string(&state.objs, map, "created_at")?;
        dates.insert(chapter, parse_instant(&created));
    }
    Ok(dates)
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let items = selector("ul#chapter-list > li[data-ch]")?;
    let links = selector("a")?;
    let names = selector("span")?;
    let dates = chapter_dates(doc)?;
    let mut chapters = Vec::new();
    for item in doc.select(&items) {
        let link = item.select(&links).next().ok_or_else(|| failure("null"))?;
        let name = link.select(&names).next().ok_or_else(|| failure("null"))?;
        let date_upload = item
            .attr("data-ch")
            .and_then(|key| dates.get(key))
            .copied()
            .unwrap_or(0);
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href"))?,
            name: jsoup_text(name),
            date_upload,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

impl PornhwaMe {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Pornhwa.me".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Pornhwa.me ({})", lang.to_uppercase()),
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

    async fn get_manga_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        parse_manga_list(&doc, &base)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn listing_path(filters: &[FilterChange]) -> Result<&'static str, SourceError> {
        let state = filters
            .iter()
            .find(|change| change.position == LISTING_POSITION)
            .and_then(|change| change.select_state)
            .unwrap_or(0);
        let index = usize::try_from(state).map_err(|_error| failure("bad listing state"))?;
        LISTINGS
            .get(index)
            .map(|(_, path)| *path)
            .ok_or_else(|| failure("bad listing state"))
    }
}

#[async_trait]
impl Source for PornhwaMe {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Ignored with a text search".to_owned(),
            },
            Filter::Select {
                name: "List".to_owned(),
                values: LISTINGS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_manga_list(&listing_url("trending", page)?).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_manga_list(&listing_url("latest-update", page)?)
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            let path = Self::listing_path(filters)?;
            return self.get_manga_list(&listing_url(path, page)?).await;
        }
        self.get_manga_list(&search_url(query)?).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        let details = parse_details(&doc, &base, &manga.url)?;
        let chapters = parse_chapters(&doc, &base)?;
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
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let images = selector("img.chapter-img")?;
        Ok(doc
            .select(&images)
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
        page.image_url.clone().ok_or_else(|| failure("null"))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match page.image_url.clone() {
            Some(url) => url,
            None => self.image_url(page).await?,
        };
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
    use super::{
        listing_url, original_image, parse_instant, parse_manga_list, search_url, strip_domain,
    };
    use crate::html::selector;
    use scraper::Html;
    use url::Url;

    #[test]
    fn listing_urls_keep_the_trailing_slash() {
        assert_eq!(
            listing_url("trending", 1).unwrap(),
            "https://pornhwa.me/trending/"
        );
        assert_eq!(
            listing_url("trending", 2).unwrap(),
            "https://pornhwa.me/trending/2/"
        );
        assert_eq!(
            search_url(" love ").unwrap(),
            "https://pornhwa.me/search/love/"
        );
    }

    #[test]
    fn wp_com_images_keep_the_original_path() {
        assert_eq!(
            original_image("https://i0.wp.com/s3.example.com/a/b.jpg?w=136").unwrap(),
            "https://s3.example.com/a/b.jpg"
        );
        assert_eq!(
            original_image("https://s3.example.com/a/b.jpg").unwrap(),
            "https://s3.example.com/a/b.jpg"
        );
    }

    #[test]
    fn domains_are_stripped_to_the_path() {
        assert_eq!(
            strip_domain("https://pornhwa.me/read/the-hole-is-open/").unwrap(),
            "/read/the-hole-is-open/"
        );
        assert_eq!(parse_instant("2025-12-07T01:00:12.632Z"), 1_765_069_212_632);
        assert_eq!(
            parse_instant("2025-12-07T01:00:12.631+00:00"),
            1_765_069_212_631
        );
        assert_eq!(parse_instant("not a date"), 0);
    }

    #[test]
    fn listings_skip_empty_cards() {
        let doc = Html::parse_document(
            r#"<section id="komikbaru">
                 <div itemtype="http://schema.org/ComicSeries">
                   <a href="/read/first/" itemprop="url"><img src="https://i0.wp.com/host/a.jpg?w=136"></a>
                   <a href="/read/first/" itemprop="url" title="Comic First"><span itemprop="name"> First </span></a>
                 </div>
                 <div itemtype="http://schema.org/ComicSeries">
                   <a href="/read//" itemprop="url" title="Comic "><span itemprop="name"></span></a>
                 </div>
               </section>
               <link rel="next" href="/2/">"#,
        );
        let base = Url::parse("https://pornhwa.me/trending/").unwrap();
        let page = parse_manga_list(&doc, &base).unwrap();
        assert_eq!(page.mangas.len(), 1);
        assert_eq!(page.mangas.first().unwrap().url, "/read/first/");
        assert_eq!(page.mangas.first().unwrap().title.as_deref(), Some("First"));
        assert_eq!(
            page.mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://host/a.jpg")
        );
        assert!(page.has_next_page);
        assert!(selector("#komikbaru [itemtype$=\"ComicSeries\"]").is_ok());
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
