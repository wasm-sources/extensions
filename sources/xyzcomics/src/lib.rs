#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://xyzcomics.com";
const SOURCE_ID: i64 = 923_206_914_242_009_120;
const ARTIST_TAG_FILTER: usize = 2;

static POSTS: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("article.post").ok());
static POST_LINK: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("figure.post-image a").ok());
static POST_TITLE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("h2.post-title a").ok());
static POST_IMAGE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("figure.post-image img.wp-post-image").ok());
static NEXT_LINK: LazyLock<Option<Selector>> = LazyLock::new(|| {
    Selector::parse("a.nextp, .pagenav a.next, a.page-numbers.next, a[rel=next]").ok()
});
static DETAIL_TITLE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("h1.post-title a, h1.post-title").ok());
static HTML_TITLE: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("title").ok());
static DETAIL_COVER: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".pswp-gallery .pswp-gallery__item a[href]").ok());
static TAG_BUTTONS: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("a.post-tag-button").ok());

pub struct XyzComics {
    info: SourceInfo,
    net: Net,
}

impl XyzComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "XYZ Comics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("XYZ Comics ({})", lang.to_uppercase()),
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

    async fn parse_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_document(url).await?;
        let post_sel = selector(&POSTS, "article.post")?;
        let mangas = doc
            .select(post_sel)
            .filter_map(|post| pop_manga(post, &base))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: doc
                .select(selector(&NEXT_LINK, "a.nextp")?)
                .next()
                .is_some(),
        })
    }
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

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if value.starts_with("http://") || value.starts_with("https://") => {
            value.to_owned()
        }
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            out
        },
    )
}

fn pop_manga(post: ElementRef<'_>, base: &Url) -> Option<SManga> {
    let link_sel = POST_LINK.as_ref()?;
    let title_sel = POST_TITLE.as_ref()?;
    let link = post.select(link_sel).next()?;
    let title = post.select(title_sel).next()?;
    let thumbnail_url = POST_IMAGE
        .as_ref()
        .and_then(|image_sel| post.select(image_sel).next())
        .map(|image| {
            let lazy = abs_url(base, image, "data-src");
            if lazy.is_empty() {
                abs_url(base, image, "src")
            } else {
                lazy
            }
        });
    Some(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(jsoup_text(title).trim().to_owned()),
        thumbnail_url,
        ..SManga::default()
    })
}

fn is_java_space(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r')
}

fn tag_slug(raw: &str) -> String {
    let lower = raw.to_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut in_space = false;
    for character in lower.chars() {
        if is_java_space(character) {
            if !in_space {
                out.push('-');
                in_space = true;
            }
        } else if character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-' {
            out.push(character);
            in_space = false;
        }
    }
    out.trim_matches('-').to_owned()
}

fn artist_tag(filters: &[FilterChange]) -> Option<String> {
    filters
        .iter()
        .find(|change| {
            usize::try_from(change.position).is_ok_and(|position| position == ARTIST_TAG_FILTER)
        })
        .and_then(|change| change.text_state.as_deref())
        .map(|state| state.trim().to_owned())
}

#[async_trait]
impl Source for XyzComics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: format!("See all artists & tags: {BASE_URL}/all-the-artists-and-tags/"),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Text {
                name: "Artist or Tag".to_owned(),
                default: String::new(),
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
        let url = if page == 1 {
            format!("{BASE_URL}/allsexkomix/")
        } else {
            format!("{BASE_URL}/allsexkomix/page/{page}/")
        };
        self.parse_list(url).await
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
        let url = match artist_tag(filters).filter(|tag| !tag.is_empty()) {
            Some(tag) => {
                let slug = tag_slug(&tag);
                if page == 1 {
                    format!("{BASE_URL}/tag/{slug}/")
                } else {
                    format!("{BASE_URL}/tag/{slug}/page/{page}/")
                }
            }
            None => {
                if page == 1 {
                    format!("{BASE_URL}/?s={query}")
                } else {
                    format!("{BASE_URL}/page/{page}/?s={query}")
                }
            }
        };
        self.parse_list(url).await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if fetch_details {
            let (doc, base) = self
                .get_document(format!("{BASE_URL}{}", manga.url))
                .await?;
            let title = doc
                .select(selector(&DETAIL_TITLE, "h1.post-title a")?)
                .next()
                .map(jsoup_text)
                .or_else(|| {
                    doc.select(selector(&HTML_TITLE, "title").ok()?)
                        .next()
                        .map(jsoup_text)
                })
                .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
            manga.title = Some(title);
            manga.thumbnail_url = doc
                .select(selector(
                    &DETAIL_COVER,
                    ".pswp-gallery .pswp-gallery__item a[href]",
                )?)
                .next()
                .map(|link| abs_url(&base, link, "href"));
            let tags: Vec<String> = doc
                .select(selector(&TAG_BUTTONS, "a.post-tag-button")?)
                .map(|tag| jsoup_text(tag).trim().to_owned())
                .collect();
            manga.genre = Some(tags.join(", "));
            manga.status = 0;
        }

        let chapter = SChapter {
            name: "Chapter 1".to_owned(),
            chapter_number: 1.0,
            url: manga.url.clone(),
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
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self
            .get_document(format!("{BASE_URL}{}", chapter.url))
            .await?;
        let link_sel = selector(&DETAIL_COVER, ".pswp-gallery .pswp-gallery__item a[href]")?;
        Ok(doc
            .select(link_sel)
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
    fn tag_slugs_lowercase_and_hyphenate() {
        assert_eq!(tag_slug("Pegasus Smith"), "pegasus-smith");
        assert_eq!(tag_slug("  AmyComics!!  "), "amycomics");
        assert_eq!(tag_slug("a  b\tc"), "a-b-c");
        assert_eq!(tag_slug("-Already-Hyphenated-"), "already-hyphenated");
        assert_eq!(tag_slug("Ünïcode"), "ncode");
        assert_eq!(tag_slug("!!!"), "");
    }

    #[test]
    fn list_pages_build_the_expected_urls() {
        let tag = artist_tag(&[FilterChange {
            position: 2,
            select_state: None,
            text_state: Some("  Pegasus Smith ".to_owned()),
            ..FilterChange::default()
        }]);
        assert_eq!(tag.as_deref(), Some("Pegasus Smith"));
        assert_eq!(
            artist_tag(&[FilterChange {
                position: 0,
                select_state: None,
                text_state: Some("x".to_owned()),
                ..FilterChange::default()
            }]),
            None
        );
    }

    #[test]
    fn posts_without_a_link_or_title_are_skipped() {
        let base = Url::parse("https://xyzcomics.com/allsexkomix/").expect("url");
        let doc = Html::parse_document(
            r#"<article class="post">
                 <figure class="post-image"><a href="/one/"><img class="wp-post-image" src="https://x.test/one.webp"></a></figure>
                 <h2 class="post-title"><a href="/one/"> One </a></h2>
               </article>
               <article class="post"><h2 class="post-title"><a href="/two/">Two</a></h2></article>"#,
        );
        let mangas: Vec<SManga> = doc
            .select(POSTS.as_ref().expect("selector"))
            .filter_map(|post| pop_manga(post, &base))
            .collect();
        assert_eq!(mangas.len(), 1);
        assert_eq!(mangas.first().unwrap().url, "/one/");
        assert_eq!(mangas.first().unwrap().title.as_deref(), Some("One"));
        assert_eq!(
            mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://x.test/one.webp")
        );
    }
}
