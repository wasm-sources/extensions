#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, TriState, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://lapkzone.com";
const SOURCE_ID: i64 = 2_486_730_738_614_814_870;
const FILTER_HINT: &str = "Toque em 'Redefinir' para carregar os filtros";
const FIELDS: &str = "slug,title,yoast_head_json.og_image";

static TITLE_LABEL: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\s+\p{Pd}\s+[\p{Lu}\s]+\+18$").ok());

#[derive(Deserialize)]
struct Post {
    slug: String,
    title: Rendered,
    #[serde(default)]
    yoast_head_json: Option<Yoast>,
}

#[derive(Deserialize)]
struct Rendered {
    rendered: String,
}

#[derive(Deserialize)]
struct Yoast {
    og_image: Option<Vec<Image>>,
}

#[derive(Deserialize)]
struct Image {
    url: String,
}

#[derive(Clone, Deserialize)]
struct Category {
    id: i64,
    name: String,
    count: i64,
}

impl Post {
    fn to_manga(&self) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(clean_title(&unescape_entities(&self.title.rendered))),
            thumbnail_url: self
                .yoast_head_json
                .as_ref()
                .and_then(|yoast| yoast.og_image.as_ref())
                .and_then(|images| images.first())
                .map(|image| image.url.clone()),
            ..SManga::default()
        }
    }
}

pub struct Lapkzone {
    info: SourceInfo,
    net: Net,
    host: String,
    categories: Mutex<Option<Vec<Category>>>,
}

impl Lapkzone {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let host = Url::parse(BASE_URL)
            .map_or_default(|url| url.host_str().unwrap_or_default().to_owned());
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Lapkzone".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Lapkzone ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            host,
            categories: Mutex::new(None),
        }
    }

    fn posts_url(page: i32, sticky: bool, extra: &[(&str, &str)]) -> String {
        let mut params = vec![
            ("page".to_owned(), page.to_string()),
            ("per_page".to_owned(), "40".to_owned()),
            ("sticky".to_owned(), sticky.to_string()),
            ("_fields".to_owned(), FIELDS.to_owned()),
        ];
        params.extend(
            extra
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned())),
        );
        let query = params
            .iter()
            .map(|(name, value)| format!("{}={}", query_encode(name), query_encode(value)))
            .collect::<Vec<_>>()
            .join("&");
        format!("{BASE_URL}/wp-json/wp/v2/posts?{query}")
    }

    fn cached_categories(&self) -> Option<Vec<Category>> {
        self.categories.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_categories(&self) -> Result<Vec<Category>, SourceError> {
        if let Some(categories) = self.cached_categories() {
            return Ok(categories);
        }
        let response = self
            .net
            .send(Request::get(format!(
                "{BASE_URL}/wp-json/wp/v2/categories?per_page=100&_fields=id,name,count"
            )))
            .await?
            .success()?;
        let categories: Vec<Category> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let categories: Vec<Category> = categories
            .into_iter()
            .filter(|category| category.count > 0)
            .collect();
        if let Ok(mut guard) = self.categories.lock() {
            *guard = Some(categories.clone());
        }
        Ok(categories)
    }

    async fn fetch_posts(
        &self,
        page: i32,
        extra: &[(&str, &str)],
    ) -> Result<MangasPage, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::posts_url(page, false, extra)))
            .await?
            .success()?;
        let total_pages = response
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("x-wp-totalpages"))
            .and_then(|(_, value)| value.trim().parse::<i32>().ok())
            .unwrap_or(0);
        let posts: Vec<Post> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        Ok(MangasPage {
            mangas: posts.iter().map(Post::to_manga).collect(),
            has_next_page: page < total_pages,
        })
    }

    async fn category_terms(
        &self,
        filters: &[FilterChange],
    ) -> Result<(Vec<String>, Vec<String>), SourceError> {
        let mut included = Vec::new();
        let mut excluded = Vec::new();
        let Some(change) = filters.iter().find(|change| change.position == 0) else {
            return Ok((included, excluded));
        };
        let Some(group) = change.group_change.as_deref() else {
            return Ok((included, excluded));
        };
        let Some(state) = group.tri_state else {
            return Ok((included, excluded));
        };
        if state == TriState::Ignore {
            return Ok((included, excluded));
        }
        let categories = self.load_categories().await?;
        let Ok(position) = usize::try_from(group.position) else {
            return Ok((included, excluded));
        };
        if let Some(category) = categories.get(position) {
            if state == TriState::Include {
                included.push(category.id.to_string());
            } else {
                excluded.push(category.id.to_string());
            }
        }
        Ok((included, excluded))
    }
}

fn query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn clean_title(title: &str) -> String {
    TITLE_LABEL.as_ref().map_or_else(
        || title.to_owned(),
        |pattern| pattern.replace_all(title, "").into_owned(),
    )
}

fn unescape_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    Html::parse_fragment(text).root_element().text().collect()
}

fn parse_instant(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    match element.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn response_base(response: &Response) -> Result<Url, SourceError> {
    Url::parse(&response.url)
        .map_err(|error| SourceError::Other(format!("invalid response url: {error}")))
}

fn path_slug(base: &Url, link: ElementRef<'_>) -> String {
    Url::parse(&abs_url(base, link, "href")).map_or_else(
        |_| String::new(),
        |url| {
            url.path_segments()
                .and_then(|mut segments| segments.next())
                .unwrap_or_default()
                .to_owned()
        },
    )
}

fn links_elsewhere(element: ElementRef<'_>, base: &Url, host: &str) -> bool {
    let mut current = Some(element);
    let mut link = None;
    while let Some(element) = current {
        if element.value().name() == "a" {
            link = Some(element);
            break;
        }
        current = element.parent().and_then(ElementRef::wrap);
    }
    let Some(link) = link else {
        return false;
    };
    Url::parse(&abs_url(base, link, "href"))
        .is_ok_and(|url| url.host_str().is_some_and(|other| other != host))
}

fn largest_image_url(element: ElementRef<'_>, base: &Url) -> String {
    let srcset = element.attr("srcset").unwrap_or_default();
    let largest = srcset
        .split(',')
        .map(str::trim)
        .map(|entry| entry.split(' ').collect::<Vec<_>>())
        .filter(|parts| parts.len() == 2)
        .max_by_key(|parts| {
            parts
                .get(1)
                .copied()
                .unwrap_or_default()
                .trim_end_matches('w')
                .parse::<i64>()
                .unwrap_or(0)
        });
    match largest {
        Some(parts) => base
            .join(parts.first().copied().unwrap_or_default())
            .map_or_else(|_| abs_url(base, element, "src"), Into::into),
        None => abs_url(base, element, "src"),
    }
}

fn parse_details(doc: &Html, slug: &str) -> Result<SManga, SourceError> {
    let title = doc
        .select(&selector("#lapk-post-title")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing post title".to_owned()))?;
    let paragraphs: Vec<String> = doc
        .select(&selector(".lapk-post-intro p")?)
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect();
    let mut seen: Vec<String> = Vec::new();
    let mut genres = Vec::new();
    for genre in doc.select(&selector(".lapk-post-terms a")?).map(jsoup_text) {
        let key = genre.to_lowercase();
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        genres.push(genre);
    }
    Ok(SManga {
        url: slug.to_owned(),
        title: Some(clean_title(&jsoup_text(title))),
        description: (!paragraphs.is_empty()).then(|| paragraphs.join("\n\n")),
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        thumbnail_url: doc
            .select(&selector(r#"meta[property="og:image"]"#)?)
            .next()
            .and_then(|meta| meta.attr("content").map(str::trim))
            .filter(|content| !content.is_empty())
            .map(ToOwned::to_owned),
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        ..SManga::default()
    })
}

#[async_trait]
impl Source for Lapkzone {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let Some(categories) = self.cached_categories() else {
            let _preload = self.load_categories().await;
            return Ok(vec![Filter::Header {
                name: FILTER_HINT.to_owned(),
            }]);
        };
        if categories.is_empty() {
            return Ok(Vec::new());
        }
        Ok(vec![Filter::Group {
            name: "Categorias".to_owned(),
            filters: categories
                .iter()
                .map(|category| Filter::TriState {
                    name: unescape_entities(&category.name),
                    default: TriState::Ignore,
                })
                .collect(),
        }])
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
        let list_url = if page == 1 {
            format!("{BASE_URL}/mais-vistos/")
        } else {
            format!("{BASE_URL}/mais-vistos/page/{page}/")
        };
        let response = self.net.send(Request::get(list_url)).await?.success()?;
        let (mut mangas, has_next_page) = {
            let base = response_base(&response)?;
            let doc = Html::parse_document(&response.text());
            let links = selector(".lista .thumb-conteudo > a")?;
            let titles = selector(".thumb-titulo")?;
            let images = selector("img")?;
            let mut mangas = Vec::new();
            for link in doc.select(&links) {
                let title = link
                    .select(&titles)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
                mangas.push(SManga {
                    url: path_slug(&base, link),
                    title: Some(clean_title(&jsoup_text(title))),
                    thumbnail_url: link
                        .select(&images)
                        .next()
                        .map(|image| abs_url(&base, image, "src")),
                    ..SManga::default()
                });
            }
            let has_next_page = doc
                .select(&selector(".paginacao .next a")?)
                .next()
                .is_some();
            (mangas, has_next_page)
        };
        let pinned: Vec<String> = if page == 1 {
            let response = self
                .net
                .send(Request::get(Self::posts_url(1, true, &[])))
                .await?
                .success()?;
            let posts: Vec<Post> = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(format!("json: {error}")))?;
            posts.iter().map(|post| post.slug.clone()).collect()
        } else {
            Vec::new()
        };
        mangas.retain(|manga| !pinned.contains(&manga.url));
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_posts(page, &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut extra: Vec<(String, String)> = Vec::new();
        if !query.trim().is_empty() {
            extra.push(("search".to_owned(), query.trim().to_owned()));
            extra.push(("orderby".to_owned(), "relevance".to_owned()));
        }
        let (included, excluded) = self.category_terms(filters).await?;
        if !included.is_empty() {
            extra.push(("categories[terms]".to_owned(), included.join(",")));
            extra.push(("categories[operator]".to_owned(), "AND".to_owned()));
        }
        if !excluded.is_empty() {
            extra.push(("categories_exclude".to_owned(), excluded.join(",")));
        }
        let borrowed: Vec<(&str, &str)> = extra
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        self.fetch_posts(page, &borrowed).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/{}/", manga.url)))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let is_preview = doc
            .select(&selector(".lapk-post-terms a[href*=\"/tag/tufos/\"]")?)
            .next()
            .is_some();
        let date_upload = doc
            .select(&selector(".lapk-post-published time")?)
            .next()
            .and_then(|time| time.attr("datetime").map(str::trim))
            .filter(|datetime| !datetime.is_empty())
            .map_or(0, parse_instant);
        let chapter = SChapter {
            url: manga.url.clone(),
            name: if is_preview {
                "Prévia".to_owned()
            } else {
                "Capítulo Único".to_owned()
            },
            date_upload,
            ..SChapter::default()
        };
        let mut details = parse_details(&doc, &manga.url)?;
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/{}/", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/{}/", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/{}/", chapter.url)))
            .await?
            .success()?;
        let base = response_base(&response)?;
        let doc = Html::parse_document(&response.text());
        let images = doc
            .select(&selector(".post-texto img")?)
            .filter(|image| !links_elsewhere(*image, &base, &self.host))
            .collect::<Vec<_>>();
        Ok(images
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(largest_image_url(*image, &base)),
                music_key: None,
            })
            .collect())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_the_site_title_label() {
        assert_eq!(clean_title("Lanche da Aula"), "Lanche da Aula");
        assert_eq!(clean_title("Titulo – HQ HENTAI +18"), "Titulo");
        assert_eq!(clean_title("Titulo — HQ DE SEXO TRANS +18"), "Titulo");
    }

    #[test]
    fn builds_the_posts_url_like_okhttp() {
        assert_eq!(
            Lapkzone::posts_url(2, false, &[("search", "love"), ("orderby", "relevance")]),
            "https://lapkzone.com/wp-json/wp/v2/posts?page=2&per_page=40&sticky=false&_fields=slug%2Ctitle%2Cyoast_head_json.og_image&search=love&orderby=relevance"
        );
        assert_eq!(
            Lapkzone::posts_url(1, true, &[]),
            "https://lapkzone.com/wp-json/wp/v2/posts?page=1&per_page=40&sticky=true&_fields=slug%2Ctitle%2Cyoast_head_json.og_image"
        );
    }

    #[test]
    fn picks_the_widest_srcset_entry() {
        let base = Url::parse("https://lapkzone.com/lanche/").unwrap();
        let fragment = Html::parse_fragment(
            r#"<div class="post-texto"><img src="/a.jpg" srcset="/a.jpg 678w, /a-254x300.jpg 254w"></div>"#,
        );
        let image = fragment
            .select(&Selector::parse(".post-texto img").unwrap())
            .next()
            .unwrap();
        assert_eq!(
            largest_image_url(image, &base),
            "https://lapkzone.com/a.jpg"
        );
        let fragment = Html::parse_fragment(r#"<img src="/b.jpg">"#);
        let image = fragment
            .select(&Selector::parse("img").unwrap())
            .next()
            .unwrap();
        assert_eq!(
            largest_image_url(image, &base),
            "https://lapkzone.com/b.jpg"
        );
    }

    #[test]
    fn detects_images_linking_to_another_host() {
        let fragment = Html::parse_fragment(
            r#"<div class="post-texto"><a href="https://tufos.com.br/x"><img src="/a.jpg"></a><a href="/b/"><img src="/b.jpg"></a></div>"#,
        );
        let base = Url::parse("https://lapkzone.com/x/").unwrap();
        let images: Vec<_> = fragment.select(&Selector::parse("img").unwrap()).collect();
        assert!(links_elsewhere(
            *images.first().unwrap(),
            &base,
            "lapkzone.com"
        ));
        assert!(!links_elsewhere(
            *images.get(1).unwrap(),
            &base,
            "lapkzone.com"
        ));
    }

    #[test]
    fn parses_instants() {
        assert_eq!(
            parse_instant("2023-02-05T23:00:00+00:00"),
            1_675_638_000_000
        );
        assert_eq!(parse_instant("nope"), 0);
    }
}
