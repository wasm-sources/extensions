#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use percent_encoding::percent_decode_str;
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://yespornpics.com";
const HOST: &str = "yespornpics.com";
const NAME: &str = "YesPornPics";
const SOURCE_ID: i64 = 7_565_626_369_772_015_997;
const PHOTO_SELECTOR: &str = "div.azmobile > a[href*=\"/pics/\"]";

pub struct YesPornPics {
    info: SourceInfo,
    net: Net,
}

impl YesPornPics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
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

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((document, base))
    }

    async fn gallery_list(&self, slug: Option<&str>, page: i32) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_doc(&list_url(slug, page)).await?;
        to_mangas_page(&document, &base)
    }

    async fn mangas_by_url(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        let segments: Vec<&str> = url
            .path_segments()
            .map_or_default(|segments| segments.filter(|segment| !segment.is_empty()).collect());
        let host = url
            .host_str()
            .map_or("", |host| host.strip_prefix("www.").unwrap_or(host));
        if host != HOST || segments.first().copied().unwrap_or("sex") != "sex" {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let slug = segments
            .get(1)
            .copied()
            .filter(|segment| !segment.chars().all(char::is_numeric));
        let first_page = segments
            .last()
            .and_then(|segment| segment.parse::<i32>().ok())
            .unwrap_or(1);
        let (document, base) = self.get_doc(&list_url(slug, first_page + page - 1)).await?;
        let photo_selector = selector(PHOTO_SELECTOR)?;
        if slug.is_none() || document.select(&photo_selector).next().is_none() {
            return to_mangas_page(&document, &base);
        }
        let Some(slug) = slug else {
            return to_mangas_page(&document, &base);
        };
        let mut manga = to_smanga(&document, &base, format!("/sex/{slug}"), None)?;
        manga.initialized = true;
        Ok(MangasPage {
            mangas: vec![manga],
            has_next_page: false,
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

fn npe() -> SourceError {
    SourceError::Other("java.lang.NullPointerException: null".to_owned())
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn slugify(query: &str) -> Option<String> {
    let mut slug = String::new();
    let mut pending_separator = false;
    for ch in query.to_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            if pending_separator && !slug.is_empty() {
                slug.push('-');
            }
            pending_separator = false;
            slug.push(ch);
        } else {
            pending_separator = true;
        }
    }
    (!slug.is_empty()).then_some(slug)
}

fn list_url(slug: Option<&str>, page: i32) -> String {
    let mut url = BASE_URL.to_owned();
    if slug.is_some() || page > 1 {
        url.push_str("/sex");
    }
    if let Some(slug) = slug {
        url.push('/');
        url.push_str(slug);
    }
    if page > 1 {
        url.push('/');
        url.push_str(&page.to_string());
    } else if slug.is_none() {
        url.push('/');
    }
    url
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn raw_text(element: ElementRef<'_>) -> String {
    element.text().collect::<String>().trim().to_owned()
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(tag) if tag.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn percent_decode(value: &str) -> String {
    percent_decode_str(value).decode_utf8_lossy().into_owned()
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = percent_decode(parsed.path());
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(&percent_decode(query));
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(&percent_decode(fragment));
            }
            out
        },
    )
}

fn to_mangas_page(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let gallery_selector = selector("div.gallery > a")?;
    let image_selector = selector("img")?;
    let pagination_selector = selector("div.pag a")?;
    let mut mangas = Vec::new();
    for link in document.select(&gallery_selector) {
        let image = link.select(&image_selector).next().ok_or_else(npe)?;
        let alt = image
            .attr("alt")
            .map(str::trim)
            .filter(|alt| !alt.is_empty())
            .ok_or_else(npe)?;
        let title = alt.strip_prefix("yes! ").unwrap_or(alt);
        let title = title.strip_suffix(" porn pics").unwrap_or(title);
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(title.to_owned()),
            thumbnail_url: Some(abs_url(base, image, "src")),
            ..SManga::default()
        });
    }
    let has_next_page = document
        .select(&pagination_selector)
        .any(|link| own_text(link) == "Next");
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn tag_list(tags: ElementRef<'_>, css: &str) -> Result<Option<String>, SourceError> {
    let tag_selector = selector(css)?;
    let values: Vec<String> = tags.select(&tag_selector).map(jsoup_text).collect();
    Ok((!values.is_empty()).then(|| values.join(", ")))
}

fn to_smanga(
    document: &Html,
    base: &Url,
    url: String,
    thumbnail_url: Option<String>,
) -> Result<SManga, SourceError> {
    let photos: Vec<ElementRef<'_>> = document.select(&selector(PHOTO_SELECTOR)?).collect();
    let tags = document.select(&selector("div.gallerytags")?).next();
    let title = document
        .select(&selector("title")?)
        .next()
        .ok_or_else(npe)
        .map(raw_text)?;
    let author = match tags {
        Some(tags) => tag_list(tags, "h5 a")?,
        None => None,
    };
    let artist = tags.and_then(|tags| tags.select(&selector("h4 a").ok()?).next().map(jsoup_text));
    let artist = artist.map(|text| {
        text.strip_suffix(" porn pics")
            .map_or_else(|| text.clone(), str::to_owned)
    });
    let genre = match tags {
        Some(tags) => tag_list(tags, "h6 a")?,
        None => None,
    };
    let thumbnail_url = thumbnail_url.or_else(|| {
        photos
            .first()
            .and_then(|photo| photo.select(&selector("img").ok()?).next())
            .map(|image| abs_url(base, image, "src"))
    });
    Ok(SManga {
        url,
        title: Some(
            title
                .strip_suffix(" yes porn pics xxx")
                .map_or_else(|| title.clone(), str::to_owned),
        ),
        thumbnail_url,
        author,
        artist,
        genre,
        description: Some(format!("{} photos", photos.len())),
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        ..SManga::default()
    })
}

fn parse_http_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for YesPornPics {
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.gallery_list(None, page).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = parse_http_url(query) {
            return self.mangas_by_url(&url, page).await;
        }
        let slug = slugify(query);
        self.gallery_list(slug.as_deref(), page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        let chapter = SChapter {
            url: manga.url.clone(),
            name: "Gallery".to_owned(),
            ..SChapter::default()
        };
        let mut details = to_smanga(
            &document,
            &base,
            manga.url.clone(),
            manga.thumbnail_url.clone(),
        )?;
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self.get_doc(&Self::chapter_url(chapter)).await?;
        let photo_selector = selector(PHOTO_SELECTOR)?;
        Ok(document
            .select(&photo_selector)
            .enumerate()
            .map(|(index, link)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, link, "href")),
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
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
    use super::*;

    #[test]
    fn builds_list_urls() {
        assert_eq!(list_url(None, 1), "https://yespornpics.com/");
        assert_eq!(list_url(None, 2), "https://yespornpics.com/sex/2");
        assert_eq!(
            list_url(Some("love"), 1),
            "https://yespornpics.com/sex/love"
        );
        assert_eq!(
            list_url(Some("love"), 2),
            "https://yespornpics.com/sex/love/2"
        );
    }

    #[test]
    fn turns_queries_into_slugs() {
        assert_eq!(slugify("Love"), Some("love".to_owned()));
        assert_eq!(slugify("a  b!c"), Some("a-b-c".to_owned()));
        assert_eq!(slugify("--"), None);
    }

    #[test]
    fn strips_the_title_affixes() {
        let document = Html::parse_document(
            "<div class=gallery><a href=\"/sex/x\"><img alt=\"yes! Some Girl porn pics\"></a></div>",
        );
        let base = Url::parse("https://yespornpics.com/").expect("base");
        let page = to_mangas_page(&document, &base).expect("page");
        assert_eq!(
            page.mangas.first().unwrap().title.as_deref(),
            Some("Some Girl")
        );
        assert_eq!(page.mangas.first().unwrap().url, "/sex/x");
    }
}
