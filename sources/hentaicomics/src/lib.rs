#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentaicomics.biz";
const SOURCE_ID: i64 = 5_674_532_035_279_095_345;
const POPULAR_PATH: &str = "/top-hentais/";

static POSTS: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("div.post").ok());
static POST_LINK: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("a[href]").ok());
static POST_TITLE: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("h2.link").ok());
static POST_IMAGE: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("img").ok());
static SEARCH_DESC: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("div.pesquisadesc").ok());
static DETAIL_TITLE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("h1.post-title").ok());
static PAGE_IMAGES: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("div.single-post img[src*=\"/wp-content/uploads/\"]").ok());
static CATEGORIES: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("div.video-category a[rel~=tag]").ok());

pub struct HentaiComics {
    info: SourceInfo,
    net: Net,
}

impl HentaiComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Hentai Comics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Hentai Comics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn listing(&self, url: String, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_document(url).await?;
        parse_listing(&doc, &base, page)
    }
}

fn parse_listing(doc: &Html, base: &Url, page: i32) -> Result<MangasPage, SourceError> {
    let post_sel = selector(&POSTS, "div.post")?;
    let mangas = doc
        .select(post_sel)
        .map(|post| post_to_manga(post, base))
        .collect::<Result<Vec<_>, _>>()?;
    let next_href = format!("/page/{}/", page + 1);
    let has_next_page = doc.select(selector(&POST_LINK, "a[href]")?).any(|link| {
        link.attr("href")
            .is_some_and(|href| href.contains(&next_href))
    });
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn selector(
    selector: &'static LazyLock<Option<Selector>>,
    css: &str,
) -> Result<&'static Selector, SourceError> {
    selector
        .as_ref()
        .ok_or_else(|| SourceError::Other(format!("invalid selector {css}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> Option<String> {
    element
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| base.join(value).ok())
        .map(Into::into)
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(|_| raw_url.to_owned(), |parsed| parsed.path().to_owned())
}

fn post_to_manga(post: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link = post
        .select(selector(&POST_LINK, "a[href]")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing post link".to_owned()))?;
    let url = abs_url(base, link, "href")
        .map(|href| strip_domain(&href).trim_start_matches('/').to_owned())
        .ok_or_else(|| SourceError::Other("missing post url".to_owned()))?;
    let raw_title = link
        .attr("title")
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            post.select(selector(&POST_TITLE, "h2.link").ok()?)
                .next()
                .map(jsoup_text)
        })
        .unwrap_or_default();
    if raw_title.is_empty() {
        return Err(SourceError::Other(format!("Empty title for entry: {url}")));
    }
    Ok(SManga {
        url,
        title: Some(raw_title),
        thumbnail_url: post
            .select(selector(&POST_IMAGE, "img")?)
            .next()
            .and_then(|image| abs_url(base, image, "src")),
        ..SManga::default()
    })
}

#[async_trait]
impl Source for HentaiComics {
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_document(format!("{BASE_URL}{POPULAR_PATH}"))
            .await?;
        let post_sel = selector(&POSTS, "div.post")?;
        let mangas = doc
            .select(post_sel)
            .map(|post| post_to_manga(post, &base))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = if page == 1 {
            format!("{BASE_URL}/")
        } else {
            format!("{BASE_URL}/page/{page}/")
        };
        self.listing(url, page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let mut url =
            Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?;
            segments.push("search").push(query);
            if page > 1 {
                segments.push("page").push(&page.to_string());
            }
            segments.push("");
        }
        let (doc, base) = self.get_document(url.to_string()).await?;
        if doc
            .select(selector(&SEARCH_DESC, "div.pesquisadesc")?)
            .next()
            .is_some()
        {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        parse_listing(&doc, &base, page)
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self
            .get_document(format!("{BASE_URL}/{}", manga.url))
            .await?;

        let raw_title = doc
            .select(selector(&DETAIL_TITLE, "h1.post-title")?)
            .next()
            .map_or_else(String::new, jsoup_text);
        if raw_title.is_empty() {
            return Err(SourceError::Other(format!("Empty title for {}", manga.url)));
        }
        manga.title = Some(raw_title);
        manga.thumbnail_url = doc
            .select(selector(
                &PAGE_IMAGES,
                "div.single-post img[src*=\"/wp-content/uploads/\"]",
            )?)
            .next()
            .and_then(|image| abs_url(&base, image, "src"));
        let categories: Vec<String> = doc
            .select(selector(&CATEGORIES, "div.video-category a[rel~=tag]")?)
            .map(jsoup_text)
            .collect();
        manga.genre = (!categories.is_empty()).then(|| categories.join(", "));
        manga.update_strategy = UpdateStrategy::OnlyFetchOnce;

        let chapter = SChapter {
            url: manga.url.clone(),
            name: "Oneshot".to_owned(),
            ..SChapter::default()
        };
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters: vec![chapter],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}/{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self
            .get_document(format!("{BASE_URL}/{}", chapter.url))
            .await?;
        let image_sel = selector(
            &PAGE_IMAGES,
            "div.single-post img[src*=\"/wp-content/uploads/\"]",
        )?;
        Ok(doc
            .select(image_sel)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: abs_url(&base, image, "src"),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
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
    fn posts_read_the_title_url_and_thumbnail() {
        let base = Url::parse("https://hentaicomics.biz/top-hentais/").expect("url");
        let doc = Html::parse_document(
            r#"<div class="post"> <a href="https://hentaicomics.biz/boruto/x/" title=" Boruto X ">
                 <img src="https://hentaicomics.biz/wp-content/uploads/2020/07/01-4-300x300.jpg"></a>
                 <h2 class="link"><a href="/boruto/x/">Fallback</a></h2></div>"#,
        );
        let post = doc
            .select(POSTS.as_ref().expect("selector"))
            .next()
            .expect("post");
        let manga = post_to_manga(post, &base).expect("manga");
        assert_eq!(manga.url, "boruto/x/");
        assert_eq!(manga.title.as_deref(), Some("Boruto X"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://hentaicomics.biz/wp-content/uploads/2020/07/01-4-300x300.jpg")
        );
    }

    #[test]
    fn posts_fall_back_to_the_link_text_and_reject_blank_titles() {
        let base = Url::parse("https://hentaicomics.biz/").expect("url");
        let doc = Html::parse_document(
            r#"<div class="post"><a href="/a/b/"><img src="/t.jpg"></a>
                 <h2 class="link"><a href="/a/b/">  Fallback  Title </a></h2></div>
               <div class="post"><a href="/c/d/" title="   "></a></div>"#,
        );
        let posts: Vec<_> = doc.select(POSTS.as_ref().expect("selector")).collect();
        let manga = post_to_manga(*posts.first().unwrap(), &base).expect("manga");
        assert_eq!(manga.title.as_deref(), Some("Fallback Title"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://hentaicomics.biz/t.jpg")
        );
        assert!(post_to_manga(*posts.get(1).unwrap(), &base).is_err());
    }

    #[test]
    fn paths_are_stripped_of_the_domain() {
        assert_eq!(strip_domain("https://hentaicomics.biz/a/b/?c=1"), "/a/b/");
        assert_eq!(strip_domain("http://x.test/a%20b/"), "/a%20b/");
        assert_eq!(strip_domain("not a url"), "not a url");
    }
}
