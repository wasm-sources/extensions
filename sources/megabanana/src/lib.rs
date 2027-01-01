#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::element_to_markdown;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://megabanana.mx";
const API_URL: &str = "https://megabanana.mx/wp-json";
const HOST: &str = "megabanana.mx";
const SOURCE_ID: i64 = 8_432_185_452_115_232_481;
const NAME: &str = "MegaBanana";
const FILTER_HINT: &str = "Pulse 'Restablecer' para cargar los filtros";
const EMBED: &str = "wp:featuredmedia,wp:term";
const POST_FIELDS: &str = "id,title,content,_links,_embedded";
const PER_PAGE: i32 = 48;

static NEXT_CATALOG_PAGE: LazyLock<Mutex<Option<(String, i32)>>> =
    LazyLock::new(|| Mutex::new(None));

#[derive(Deserialize)]
struct CatalogDto {
    items: Vec<CatalogItemDto>,
    pages: i32,
}

#[derive(Deserialize)]
struct CatalogItemDto {
    id: i64,
    title: String,
    #[serde(default)]
    thumbnail: Option<String>,
    #[serde(rename = "readerReady")]
    reader_ready: bool,
}

impl CatalogItemDto {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.title.clone()),
            thumbnail_url: self.thumbnail.clone(),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct PostDto {
    id: i64,
    title: RenderedDto,
    content: RenderedDto,
    #[serde(rename = "_embedded")]
    embedded: EmbeddedDto,
}

#[derive(Deserialize)]
struct RenderedDto {
    rendered: String,
}

#[derive(Deserialize)]
struct EmbeddedDto {
    #[serde(rename = "wp:featuredmedia", default)]
    featured_media: Option<Vec<MediaDto>>,
    #[serde(rename = "wp:term", default)]
    terms: Vec<Vec<TermDto>>,
}

#[derive(Deserialize)]
struct MediaDto {
    #[serde(rename = "source_url", default)]
    source_url: Option<String>,
}

#[derive(Deserialize)]
struct TermDto {
    name: String,
}

#[derive(Deserialize)]
struct ReaderDto {
    #[serde(rename = "currentChapter")]
    current_chapter: i32,
    chapters: Vec<ReaderChapterDto>,
    pages: Vec<String>,
}

#[derive(Deserialize)]
struct ReaderChapterDto {
    number: String,
    title: String,
}

impl ReaderChapterDto {
    fn to_schapter(&self, post_id: &str) -> SChapter {
        SChapter {
            url: format!("{post_id}/{}", self.number),
            name: self.title.clone(),
            ..SChapter::default()
        }
    }
}

pub struct MegaBanana {
    info: SourceInfo,
    net: Net,
}

impl MegaBanana {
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

    fn api(path: &str) -> Result<Url, SourceError> {
        Url::parse(&format!("{API_URL}{path}"))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))
    }

    async fn read<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    fn next_catalog_page() -> Option<(String, i32)> {
        NEXT_CATALOG_PAGE
            .lock()
            .ok()
            .and_then(|state| state.clone())
    }

    fn set_next_catalog_page(state: Option<(String, i32)>) {
        if let Ok(mut slot) = NEXT_CATALOG_PAGE.lock() {
            *slot = state;
        }
    }

    fn catalog_url(query: &str) -> Result<String, SourceError> {
        let mut url = Self::api("/megabanana/v1/catalog")?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("per_page", &PER_PAGE.to_string());
            if !query.trim().is_empty() {
                pairs.append_pair("search", query.trim());
            }
        }
        Ok(url.to_string())
    }

    fn catalog_page_url(url: &str, page: i32) -> Result<String, SourceError> {
        let mut url =
            Url::parse(url).map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        url.query_pairs_mut().append_pair("page", &page.to_string());
        Ok(url.to_string())
    }

    fn reader_url(post_id: &str, number: Option<&str>) -> Result<String, SourceError> {
        let mut url = Self::api("/megabanana/v1/reader")?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid api url".to_owned()))?
            .push(post_id);
        if let Some(number) = number {
            url.query_pairs_mut().append_pair("chapter", number);
        }
        Ok(url.to_string())
    }

    fn post_url(post_id: &str) -> Result<String, SourceError> {
        let mut url = Self::api(&format!("/wp/v2/posts/{post_id}"))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("_embed", EMBED);
            pairs.append_pair("_fields", POST_FIELDS);
        }
        Ok(url.to_string())
    }

    fn posts_lookup_url(segment: &str, page_param: Option<&str>) -> Result<String, SourceError> {
        let mut url = Self::api("/wp/v2/posts")?;
        {
            let mut pairs = url.query_pairs_mut();
            match page_param {
                Some(id) => pairs.append_pair("include", id),
                None => pairs.append_pair("slug", segment),
            };
            pairs.append_pair("_embed", EMBED);
            pairs.append_pair("_fields", POST_FIELDS);
        }
        Ok(url.to_string())
    }

    fn manga_page_url(manga: &SManga) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/index.php"))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        url.query_pairs_mut().append_pair("p", &manga.url);
        Ok(url.to_string())
    }

    fn chapter_page_url(chapter: &SChapter) -> Result<String, SourceError> {
        let (post_id, number) = chapter
            .url
            .split_once('/')
            .ok_or_else(|| SourceError::Other("missing chapter number".to_owned()))?;
        let mut url = Url::parse(&format!("{BASE_URL}/index.php"))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("p", post_id);
            pairs.append_pair("capitulo", number);
        }
        Ok(url.to_string())
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some(HOST) {
            return Ok(None);
        }
        let segments: Vec<&str> = url
            .path_segments()
            .into_iter()
            .flatten()
            .filter(|segment| !segment.is_empty())
            .collect();
        let [segment] = segments.as_slice() else {
            return Ok(None);
        };
        let post_url = if *segment == "index.php" {
            let Some(id) = url
                .query_pairs()
                .find(|(key, _)| key == "p")
                .and_then(|(_, value)| value.parse::<i64>().ok())
            else {
                return Ok(None);
            };
            Self::posts_lookup_url(segment, Some(&id.to_string()))?
        } else {
            Self::posts_lookup_url(segment, None)?
        };
        let posts: Vec<PostDto> = self.read(&post_url).await?;
        let [post] = posts.as_slice() else {
            return Ok(None);
        };
        let reader_url = Self::reader_url(&post.id.to_string(), None)?;
        let response = self.net.send(Request::get(reader_url)).await?;
        if response.code == 404 {
            return Ok(None);
        }
        let response = response.success()?;
        let reader: ReaderDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let mut manga = post.to_smanga(BASE_URL, &reader)?;
        manga.initialized = true;
        Ok(Some(manga))
    }

    async fn get_search_manga_list(
        &self,
        page: i32,
        query: &str,
    ) -> Result<MangasPage, SourceError> {
        let url = Self::catalog_url(query)?;
        let mut catalog_page = if page == 1 {
            1
        } else {
            match Self::next_catalog_page() {
                Some((next_url, next_page)) if next_url == url => next_page,
                _ => {
                    return Ok(MangasPage {
                        mangas: Vec::new(),
                        has_next_page: false,
                    });
                }
            }
        };
        let (mangas, last_page) = loop {
            let page_url = Self::catalog_page_url(&url, catalog_page)?;
            let catalog: CatalogDto = self.read(&page_url).await?;
            let mangas: Vec<SManga> = catalog
                .items
                .iter()
                .filter(|item| item.reader_ready)
                .map(CatalogItemDto::to_smanga)
                .collect();
            catalog_page += 1;
            if !mangas.is_empty() || catalog_page > catalog.pages {
                break (mangas, catalog.pages);
            }
        };
        Self::set_next_catalog_page(Some((url, catalog_page)));
        Ok(MangasPage {
            mangas,
            has_next_page: catalog_page <= last_page,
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

impl PostDto {
    fn to_smanga(&self, base_url: &str, reader: &ReaderDto) -> Result<SManga, SourceError> {
        let base = Url::parse(base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let description = content_markdown(&self.content.rendered, &base)?;
        let mut genres: Vec<String> = Vec::new();
        for term in self.embedded.terms.iter().flatten() {
            let name = html_unescape(&term.name);
            if !genres.contains(&name) {
                genres.push(name);
            }
        }
        let genre = genres.join(", ");
        let thumbnail_url = self
            .embedded
            .featured_media
            .as_ref()
            .and_then(|media| media.first())
            .and_then(|media| media.source_url.clone());
        let finished = reader
            .chapters
            .last()
            .is_some_and(|chapter| chapter.title.to_lowercase().contains("(fin)"));
        Ok(SManga {
            url: self.id.to_string(),
            title: Some(html_unescape(&self.title.rendered)),
            thumbnail_url,
            description,
            genre: (!genre.is_empty()).then_some(genre),
            status: if finished { 2 } else { 0 },
            ..SManga::default()
        })
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn content_markdown(html: &str, base: &Url) -> Result<Option<String>, SourceError> {
    let fragment = Html::parse_fragment(html);
    let mut sections = Vec::new();
    for element in fragment.select(&selector("p, .wp-block-embed blockquote")?) {
        let markdown = element_to_markdown(element, base);
        if !markdown.trim().is_empty() {
            sections.push(markdown);
        }
    }
    let joined = sections.join("\n\n");
    Ok((!joined.is_empty()).then_some(joined))
}

fn html_unescape(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let sentinel = '\u{E000}';
    let escaped = input.replace('<', &sentinel.to_string());
    let fragment = Html::parse_fragment(&escaped);
    let decoded: String = fragment.root_element().text().collect();
    decoded.replace(sentinel, "<")
}

#[async_trait]
impl Source for MegaBanana {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: FILTER_HINT.to_owned(),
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
        self.get_search_manga_list(page, "").await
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
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = self.get_manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        self.get_search_manga_list(page, query).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let reader_url = Self::reader_url(&manga.url, None)?;
        let reader: ReaderDto = self.read(&reader_url).await?;
        let manga_url = manga.url.clone();
        let mut details = if fetch_details {
            let post: PostDto = self.read(&Self::post_url(&manga_url)?).await?;
            post.to_smanga(BASE_URL, &reader)?
        } else {
            manga
        };
        details.initialized = true;
        let mut chapters: Vec<SChapter> = reader
            .chapters
            .iter()
            .map(|chapter| chapter.to_schapter(&manga_url))
            .collect();
        chapters.reverse();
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
        let manga_url = manga.map(Self::manga_page_url).transpose()?;
        let chapter_urls = chapters
            .iter()
            .map(Self::chapter_page_url)
            .map(|url| url.map(Some))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (post_id, number) = chapter
            .url
            .split_once('/')
            .ok_or_else(|| SourceError::Other("missing chapter number".to_owned()))?;
        let reader: ReaderDto = self.read(&Self::reader_url(post_id, Some(number))?).await?;
        if reader.current_chapter.to_string() != number {
            return Err(SourceError::Other(
                "Chapter not found, refresh the chapter list".to_owned(),
            ));
        }
        Ok(reader
            .pages
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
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
    fn catalog_urls_carry_the_search_and_page_like_okhttp() -> Result<(), SourceError> {
        let url = MegaBanana::catalog_url("love")?;
        assert_eq!(
            url,
            "https://megabanana.mx/wp-json/megabanana/v1/catalog?per_page=48&search=love"
        );
        assert_eq!(
            MegaBanana::catalog_page_url(&url, 2)?,
            "https://megabanana.mx/wp-json/megabanana/v1/catalog?per_page=48&search=love&page=2"
        );
        assert_eq!(
            MegaBanana::catalog_url("  ")?,
            "https://megabanana.mx/wp-json/megabanana/v1/catalog?per_page=48"
        );
        Ok(())
    }

    #[test]
    fn post_and_reader_urls_match_the_site_encoding() -> Result<(), SourceError> {
        assert_eq!(
            MegaBanana::post_url("6893")?,
            "https://megabanana.mx/wp-json/wp/v2/posts/6893?_embed=wp%3Afeaturedmedia%2Cwp%3Aterm&_fields=id%2Ctitle%2Ccontent%2C_links%2C_embedded"
        );
        assert_eq!(
            MegaBanana::reader_url("6893", Some("1"))?,
            "https://megabanana.mx/wp-json/megabanana/v1/reader/6893?chapter=1"
        );
        assert_eq!(
            MegaBanana::reader_url("/zzzz-missing", None)?,
            "https://megabanana.mx/wp-json/megabanana/v1/reader/%2Fzzzz-missing"
        );
        Ok(())
    }

    #[test]
    fn chapter_urls_split_the_post_and_number() -> Result<(), SourceError> {
        let chapter = SChapter {
            url: "6893/1".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            MegaBanana::chapter_page_url(&chapter)?,
            "https://megabanana.mx/index.php?p=6893&capitulo=1"
        );
        let manga = SManga {
            url: "6893".to_owned(),
            ..SManga::default()
        };
        assert_eq!(
            MegaBanana::manga_page_url(&manga)?,
            "https://megabanana.mx/index.php?p=6893"
        );
        Ok(())
    }

    #[test]
    fn entities_are_unescaped_and_marked_up_tags_kept() {
        assert_eq!(html_unescape("Don&#039;t &amp; &lt;b&gt;"), "Don't & <b>");
        assert_eq!(html_unescape("plain"), "plain");
    }
}
