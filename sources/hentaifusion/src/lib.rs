#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentaifusion.me";
const SOURCE_ID: i64 = 5_510_466_202_623_942_394;

const GENRES: &[(&str, &str)] = &[
    ("", "Todos"),
    ("doujin", "Doujin"),
    ("hentai", "Hentai"),
    ("hq-hentai", "HQ Hentai"),
    ("mangas-hentai", "Mangás Hentai"),
    ("quadrinhos-eroticos", "Quadrinhos Eróticos"),
];

static WHITESPACE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\s+").ok());

pub struct HentaiFusion {
    info: SourceInfo,
    net: Net,
}

impl HentaiFusion {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Hentai Fusion".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Hentai Fusion ({})", lang.to_uppercase()),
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

    fn base() -> Result<Url, SourceError> {
        Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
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

fn listing_url(page: i32) -> Result<String, SourceError> {
    let mut url = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    if page > 1 {
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
            .push("page")
            .push(&page.to_string());
    }
    Ok(url.to_string())
}

fn search_url(page: i32, query: &str, genre: Option<&str>) -> Result<String, SourceError> {
    let mut url = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    if let Some(genre) = genre {
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
            .push("category")
            .push(genre);
        if page > 1 {
            url.path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
                .push("page")
                .push(&page.to_string());
        }
    } else {
        if !query.trim().is_empty() {
            url.query_pairs_mut().append_pair("s", query);
        }
        if page > 1 {
            url.query_pairs_mut()
                .append_pair("paged", &page.to_string());
        }
    }
    Ok(url.to_string())
}

fn parse_listing(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_sel = selector("div.lista > ul > li")?;
    let anchor_sel = selector("div.thumb-conteudo > a")?;
    let title_sel = selector("span.thumb-titulo")?;
    let img_sel = selector("img")?;
    let host = base.host_str().unwrap_or_default();
    let mut mangas = Vec::new();
    for item in doc.select(&item_sel) {
        let Some(anchor) = item.select(&anchor_sel).next() else {
            continue;
        };
        let href = abs_url(base, anchor, "href");
        let Ok(anchor_url) = Url::parse(&href) else {
            continue;
        };
        if anchor_url.host_str() != Some(host) {
            continue;
        }
        let attr_title = anchor.attr("title").unwrap_or_default();
        let title = if attr_title.trim().is_empty() {
            item.select(&title_sel)
                .next()
                .map_or_else(String::new, jsoup_text)
        } else {
            attr_title.to_owned()
        };
        let title = title.trim();
        if title.is_empty() {
            continue;
        }
        mangas.push(SManga {
            url: href,
            title: Some(title.to_owned()),
            thumbnail_url: anchor
                .select(&img_sel)
                .next()
                .map(|img| abs_url(base, img, "src"))
                .filter(|url| !url.is_empty()),
            ..SManga::default()
        });
    }
    let next = doc
        .select(&selector("a")?)
        .any(|anchor| jsoup_text(anchor).to_lowercase().contains("próxima página"));
    Ok(MangasPage {
        mangas,
        has_next_page: next,
    })
}

fn parse_details(doc: &Html, location: &Url) -> Result<SManga, SourceError> {
    let title_sel = selector("h1.post-titulo")?;
    let title = doc
        .select(&title_sel)
        .next()
        .map_or_else(String::new, |element| jsoup_text(element).trim().to_owned());
    if title.is_empty() {
        return Err(SourceError::Other(format!(
            "Manga title was empty: {location}"
        )));
    }

    let cover_sel = selector("div.post-capa img")?;
    let thumbnail_url = doc
        .select(&cover_sel)
        .next()
        .map(|img| abs_url(location, img, "src"))
        .filter(|url| !url.is_empty());

    let synopsis_sel = selector("div.post-texto p")?;
    let synopsis = doc
        .select(&synopsis_sel)
        .next()
        .map_or_else(String::new, |element| jsoup_text(element).trim().to_owned());

    let meta_sel = selector("ul.post-itens li")?;
    let meta: Vec<String> = doc
        .select(&meta_sel)
        .map(|item| jsoup_text(item).trim().to_owned())
        .filter(|item| !item.is_empty())
        .map(|item| match WHITESPACE_RE.as_ref() {
            Some(re) => re.replace_all(&item, " ").into_owned(),
            None => item,
        })
        .collect();

    let mut sections = Vec::new();
    if !synopsis.is_empty() {
        sections.push(synopsis);
    }
    sections.extend(meta);
    let description = (!sections.is_empty()).then(|| sections.join("\n\n"));

    let genre_sel =
        selector("ul.post-itens a[href*='/category/'], ul.post-itens a[href*='/tag/']")?;
    let mut genres: Vec<String> = Vec::new();
    for anchor in doc.select(&genre_sel) {
        let name = jsoup_text(anchor).trim().to_owned();
        if !name.is_empty() && !genres.contains(&name) {
            genres.push(name);
        }
    }
    let genre = (!genres.is_empty()).then(|| genres.join(", "));

    Ok(SManga {
        url: location.to_string(),
        title: Some(title),
        thumbnail_url,
        description,
        genre,
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html, location: &Url) -> Result<Vec<SChapter>, SourceError> {
    let published_sel = selector("meta[property='article:published_time']")?;
    let date_upload = doc
        .select(&published_sel)
        .next()
        .and_then(|meta| meta.attr("content"))
        .map_or(0, parse_instant);
    Ok(vec![SChapter {
        url: location.to_string(),
        name: "Oneshot".to_owned(),
        chapter_number: -1.0,
        scanlator: None,
        date_upload,
        memo: serde_json::Map::new(),
        ..Default::default()
    }])
}

fn parse_instant(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

fn selected_genre(filters: &[FilterChange]) -> Option<&'static str> {
    let state = filters
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    let (slug, _) = GENRES.get(state)?;
    (!slug.is_empty()).then_some(*slug)
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

#[async_trait]
impl Source for HentaiFusion {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Gênero".to_owned(),
            values: GENRES
                .iter()
                .map(|(_, label)| (*label).to_owned())
                .collect(),
            default: 0,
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
        let (doc, base) = self.get_doc(&listing_url(page)?).await?;
        parse_listing(&doc, &base)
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
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let base = Self::base()?;
            let mangas = if url.host_str() == base.host_str() {
                vec![SManga {
                    url: url.to_string(),
                    ..SManga::default()
                }]
            } else {
                Vec::new()
            };
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let (doc, base) = self
            .get_doc(&search_url(page, query, selected_genre(filters))?)
            .await?;
        parse_listing(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, location) = self.get_doc(&manga.url).await?;
        let mut details = parse_details(&doc, &location)?;
        details.initialized = true;
        let chapters = parse_chapters(&doc, &location)?;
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
        let (doc, base) = self.get_doc(&chapter.url).await?;
        let img_sel = selector("ul.post-fotos > li > img")?;
        let mut urls: Vec<String> = Vec::new();
        for img in doc.select(&img_sel) {
            let data_src = img.attr("data-src").unwrap_or_default();
            let url = if data_src.trim().is_empty() {
                abs_url(&base, img, "src")
            } else {
                data_src.trim().to_owned()
            };
            if url.starts_with("http") && !urls.contains(&url) {
                urls.push(url);
            }
        }
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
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
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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

    fn change(position: i32, state: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        }
    }

    #[test]
    fn listing_urls_gain_a_page_path_after_the_first_page() {
        assert_eq!(listing_url(1).unwrap(), "https://hentaifusion.me/");
        assert_eq!(listing_url(2).unwrap(), "https://hentaifusion.me/page/2");
    }

    #[test]
    fn search_urls_use_the_genre_path_or_query_parameters() {
        assert_eq!(
            search_url(1, "love", None).unwrap(),
            "https://hentaifusion.me/?s=love"
        );
        assert_eq!(
            search_url(2, "love", None).unwrap(),
            "https://hentaifusion.me/?s=love&paged=2"
        );
        assert_eq!(
            search_url(1, "", Some("doujin")).unwrap(),
            "https://hentaifusion.me/category/doujin"
        );
        assert_eq!(
            search_url(3, "", Some("hq-hentai")).unwrap(),
            "https://hentaifusion.me/category/hq-hentai/page/3"
        );
    }

    #[test]
    fn the_first_genre_option_means_no_genre() {
        assert_eq!(selected_genre(&[]), None);
        assert_eq!(selected_genre(&[change(0, 0)]), None);
        assert_eq!(selected_genre(&[change(0, 1)]), Some("doujin"));
        assert_eq!(selected_genre(&[change(0, 5)]), Some("quadrinhos-eroticos"));
    }

    #[test]
    fn listing_items_skip_ads_and_need_a_title() {
        let html = Html::parse_document(
            r#"<div class="lista"><ul>
                 <li><div class="thumb-conteudo"><a href="https://t.me/x" title="Ad"><img src="/a.jpg"></a></div></li>
                 <li><div class="thumb-conteudo"><a href="/one/" title="One"><img src="/b.jpg"></a></div></li>
                 <li><div class="thumb-conteudo"><a href="/two/"><span class="thumb-titulo"> Two </span></a></div></li>
                 <li><div class="thumb-conteudo"><a href="/three/"></a></div></li>
               </ul></div><a>Próxima página</a>"#,
        );
        let base = Url::parse("https://hentaifusion.me/").unwrap();
        let page = parse_listing(&html, &base).unwrap();
        assert_eq!(page.mangas.len(), 2);
        assert_eq!(page.mangas.first().unwrap().title.as_deref(), Some("One"));
        assert_eq!(
            page.mangas.first().unwrap().url,
            "https://hentaifusion.me/one/"
        );
        assert_eq!(page.mangas.get(1).unwrap().title.as_deref(), Some("Two"));
        assert!(page.has_next_page);
    }

    #[test]
    fn details_join_the_synopsis_and_items() {
        let html = Html::parse_document(
            r#"<h1 class="post-titulo"> Title </h1>
               <div class="post-capa"><img src="https://hentaifusion.me/cover.webp"></div>
               <div class="post-texto"><p>Synopsis</p></div>
               <ul class="post-itens">
                 <li>Categorias: <a href="/category/doujin">Doujin</a><a href="/tag/hentai">Hentai</a></li>
                 <li> Tipo:  Censurado </li>
                 <li><a href="/category/doujin">Doujin</a></li>
               </ul>
               <meta property="article:published_time" content="2026-12-05T12:34:48+00:00">"#,
        );
        let location = Url::parse("https://hentaifusion.me/title/").unwrap();
        let manga = parse_details(&html, &location).unwrap();
        assert_eq!(manga.title.as_deref(), Some("Title"));
        assert_eq!(manga.url, "https://hentaifusion.me/title/");
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://hentaifusion.me/cover.webp")
        );
        assert_eq!(
            manga.description.as_deref(),
            Some("Synopsis\n\nCategorias: DoujinHentai\n\nTipo: Censurado\n\nDoujin")
        );
        assert_eq!(manga.genre.as_deref(), Some("Doujin, Hentai"));
        let chapters = parse_chapters(&html, &location).unwrap();
        assert_eq!(chapters.first().unwrap().date_upload, 1_796_474_088_000);
        assert_eq!(chapters.first().unwrap().name, "Oneshot");
    }

    #[test]
    fn empty_titles_are_an_error() {
        let html = Html::parse_document("<html><body></body></html>");
        let location = Url::parse("https://hentaifusion.me/").unwrap();
        assert!(parse_details(&html, &location).is_err());
    }
}
